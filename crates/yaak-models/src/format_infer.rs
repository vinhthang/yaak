use crate::models::{
    HttpRequest, HttpRequestHeader, HttpUrlParameter, RequestFormat, WebsocketRequest,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Normalizes a request URL into a reusable `url_template` while extracting path parameters
/// into a JSON-Schema-like object.
pub fn normalize_url_template(
    raw_url: &str,
) -> (String, BTreeMap<String, Value>, Vec<(String, String)>) {
    let trimmed = raw_url.trim();
    let (base_and_path, query_part) = match trimmed.split_once('?') {
        Some((b, q)) => (b, Some(q.split('#').next().unwrap_or(q))),
        None => (trimmed.split('#').next().unwrap_or(trimmed), None),
    };

    let (prefix, path_str) = if let Some((scheme, rest)) = base_and_path.split_once("://") {
        match rest.split_once('/') {
            Some((authority, path)) => (format!("{scheme}://{authority}"), format!("/{path}")),
            None => (format!("{scheme}://{rest}"), "/".to_string()),
        }
    } else if let Some((authority, path)) = base_and_path.split_once('/') {
        (authority.to_string(), format!("/{path}"))
    } else {
        (base_and_path.to_string(), "/".to_string())
    };

    let mut path_props = Map::new();
    let mut required_params = Vec::new();
    let mut used_names = BTreeSet::new();
    let mut normalized_segments = Vec::new();
    let mut prev_literal: Option<String> = None;

    for raw_seg in path_str.split('/').filter(|s| !s.is_empty()) {
        if let Some(inner) = raw_seg.strip_prefix("${[").and_then(|s| s.strip_suffix("]}")) {
            let param = dedupe_param_name(inner.trim(), &mut used_names);
            normalized_segments.push(format!("{{{param}}}"));
            path_props
                .insert(param.clone(), json!({ "type": "string", "source": "template_variable" }));
            required_params.push(param);
        } else if let Some(name) = raw_seg.strip_prefix(':') {
            let param = dedupe_param_name(name, &mut used_names);
            normalized_segments.push(format!("{{{param}}}"));
            path_props.insert(param.clone(), json!({ "type": "string" }));
            required_params.push(param);
        } else if let Some(name) = raw_seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            let param = dedupe_param_name(name, &mut used_names);
            normalized_segments.push(format!("{{{param}}}"));
            path_props.insert(param.clone(), json!({ "type": "string" }));
            required_params.push(param);
        } else if is_dynamic_id_segment(raw_seg) {
            let base = infer_param_name(prev_literal.as_deref());
            let param = dedupe_param_name(&base, &mut used_names);
            normalized_segments.push(format!("{{{param}}}"));
            path_props.insert(
                param.clone(),
                json!({ "type": "string", "examplePattern": raw_seg.len() }),
            );
            required_params.push(param);
        } else {
            normalized_segments.push(raw_seg.to_string());
            prev_literal = Some(raw_seg.to_string());
        }
    }

    let url_template = if normalized_segments.is_empty() {
        prefix
    } else {
        format!("{prefix}/{}", normalized_segments.join("/"))
    };

    let mut path_schema = BTreeMap::new();
    if !path_props.is_empty() {
        path_schema.insert("type".to_string(), json!("object"));
        path_schema.insert("properties".to_string(), Value::Object(path_props));
        path_schema.insert(
            "required".to_string(),
            Value::Array(required_params.into_iter().map(Value::String).collect()),
        );
    }

    let mut query_pairs = Vec::new();
    if let Some(q) = query_part {
        for pair in q.split('&').filter(|p| !p.is_empty()) {
            if let Some((k, v)) = pair.split_once('=') {
                query_pairs.push((k.to_string(), v.to_string()));
            } else {
                query_pairs.push((pair.to_string(), String::new()));
            }
        }
    }

    (url_template, path_schema, query_pairs)
}

pub fn infer_format_from_http_request(req: &HttpRequest) -> RequestFormat {
    let (url_template, path_params_schema, url_query_pairs) = normalize_url_template(&req.url);
    let query_params_schema = build_query_schema(&req.url_parameters, &url_query_pairs);
    let headers_schema = build_headers_schema(&req.headers);

    let (body_schema, example_body) = infer_http_body_schema(req.body_type.as_deref(), &req.body);
    let content_type = req
        .headers
        .iter()
        .find(|h| h.enabled && h.name.eq_ignore_ascii_case("content-type"))
        .map(|h| h.value.clone())
        .or_else(|| req.body_type.clone());

    RequestFormat {
        workspace_id: req.workspace_id.clone(),
        request_id: Some(req.id.clone()),
        method: if req.method.trim().is_empty() {
            "GET".to_string()
        } else {
            req.method.trim().to_uppercase()
        },
        url_template,
        summary: req.name.clone(),
        content_type,
        path_params_schema,
        query_params_schema,
        headers_schema,
        body_schema,
        example_body,
        response_schema: BTreeMap::new(),
        notes: req.description.clone(),
        ..Default::default()
    }
}

pub fn infer_format_from_websocket_request(req: &WebsocketRequest) -> RequestFormat {
    let (url_template, path_params_schema, url_query_pairs) = normalize_url_template(&req.url);
    let query_params_schema = build_query_schema(&req.url_parameters, &url_query_pairs);
    let headers_schema = build_headers_schema(&req.headers);

    let (body_schema, example_body) = if req.message.trim().is_empty() {
        (BTreeMap::new(), None)
    } else {
        infer_text_payload_schema(&req.message)
    };

    RequestFormat {
        workspace_id: req.workspace_id.clone(),
        request_id: Some(req.id.clone()),
        method: "WS".to_string(),
        url_template,
        summary: req.name.clone(),
        content_type: Some("application/json".to_string()),
        path_params_schema,
        query_params_schema,
        headers_schema,
        body_schema,
        example_body,
        response_schema: BTreeMap::new(),
        notes: req.description.clone(),
        ..Default::default()
    }
}

fn infer_http_body_schema(
    body_type: Option<&str>,
    body: &BTreeMap<String, Value>,
) -> (BTreeMap<String, Value>, Option<String>) {
    if let Some(text) = body.get("text").and_then(Value::as_str)
        && !text.trim().is_empty()
    {
        return infer_text_payload_schema(text);
    }

    if let Some(form) = body.get("form").and_then(Value::as_array) {
        let mut props = Map::new();
        let mut required = Vec::new();
        for item in form {
            let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let name = item.get("name").and_then(Value::as_str).unwrap_or_default().trim();
            if !enabled || name.is_empty() {
                continue;
            }
            props.insert(name.to_string(), json!({ "type": "string" }));
            required.push(Value::String(name.to_string()));
        }
        let mut schema = BTreeMap::new();
        if !props.is_empty() {
            schema.insert("type".to_string(), json!("object"));
            schema.insert("properties".to_string(), Value::Object(props));
            schema.insert("required".to_string(), Value::Array(required));
        }
        return (schema, None);
    }

    if let Some(bt) = body_type
        && !bt.is_empty()
        && bt != "none"
    {
        let mut schema = BTreeMap::new();
        schema.insert("type".to_string(), json!("string"));
        schema.insert("contentType".to_string(), json!(bt));
        return (schema, None);
    }

    (BTreeMap::new(), None)
}

fn infer_text_payload_schema(raw: &str) -> (BTreeMap<String, Value>, Option<String>) {
    let trimmed = raw.trim();
    if let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
        && let Value::Object(map) = infer_json_value_schema(&parsed)
    {
        let schema: BTreeMap<String, Value> = map.into_iter().collect();
        let example = serde_json::to_string_pretty(&parsed).unwrap_or_else(|_| trimmed.to_string());
        return (schema, Some(example));
    }

    let mut schema = BTreeMap::new();
    schema.insert("type".to_string(), json!("string"));
    (schema, Some(trimmed.to_string()))
}

pub fn infer_json_value_schema(val: &Value) -> Value {
    match val {
        Value::Null => json!({ "type": "null" }),
        Value::Bool(_) => json!({ "type": "boolean" }),
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                json!({ "type": "integer" })
            } else {
                json!({ "type": "number" })
            }
        }
        Value::String(s) => {
            if looks_like_iso_datetime(s) {
                json!({ "type": "string", "format": "date-time" })
            } else {
                json!({ "type": "string" })
            }
        }
        Value::Array(items) => {
            let item_schema =
                items.first().map(infer_json_value_schema).unwrap_or_else(|| json!({}));
            json!({ "type": "array", "items": item_schema })
        }
        Value::Object(obj) => {
            let mut props = Map::new();
            let mut required = Vec::new();
            let sorted_keys: BTreeSet<&String> = obj.keys().collect();
            for key in sorted_keys {
                if let Some(v) = obj.get(key) {
                    props.insert(key.clone(), infer_json_value_schema(v));
                    required.push(Value::String(key.clone()));
                }
            }
            json!({
                "type": "object",
                "properties": Value::Object(props),
                "required": required,
            })
        }
    }
}

fn build_query_schema(
    params: &[HttpUrlParameter],
    inline_pairs: &[(String, String)],
) -> BTreeMap<String, Value> {
    let mut props = Map::new();
    for p in params {
        if !p.enabled || p.name.trim().is_empty() {
            continue;
        }
        props.insert(p.name.clone(), json!({ "type": "string", "example": p.value }));
    }
    for (k, v) in inline_pairs {
        if !k.trim().is_empty() {
            props.entry(k.clone()).or_insert_with(|| json!({ "type": "string", "example": v }));
        }
    }
    let mut schema = BTreeMap::new();
    if !props.is_empty() {
        schema.insert("type".to_string(), json!("object"));
        schema.insert("properties".to_string(), Value::Object(props));
    }
    schema
}

fn build_headers_schema(headers: &[HttpRequestHeader]) -> BTreeMap<String, Value> {
    let mut props = Map::new();
    for h in headers {
        let name = h.name.trim();
        if !h.enabled || name.is_empty() {
            continue;
        }
        let lower = name.to_lowercase();
        let is_sensitive = [
            "authorization",
            "x-api-key",
            "api-key",
            "cookie",
            "token",
            "secret",
        ]
        .iter()
        .any(|k| lower.contains(k));
        let example = if is_sensitive { "<redacted>" } else { h.value.as_str() };
        props.insert(name.to_string(), json!({ "type": "string", "example": example }));
    }
    let mut schema = BTreeMap::new();
    if !props.is_empty() {
        schema.insert("type".to_string(), json!("object"));
        schema.insert("properties".to_string(), Value::Object(props));
    }
    schema
}

fn is_dynamic_id_segment(seg: &str) -> bool {
    if seg.is_empty() || matches!(seg, "v1" | "v2" | "v3" | "v4") {
        return false;
    }
    if seg.len() >= 6 && seg.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    // UUID-like segments (e.g. 550e8400-e29b-41d4-a716-446655440000)
    let hex_only_len = seg.bytes().filter(|b| b.is_ascii_hexdigit()).count();
    if seg.len() == 36 && seg.matches('-').count() == 4 && hex_only_len == 32 {
        return true;
    }
    // Long mixed alphanumeric IDs containing digits (avoid collapsing plain kebab-case slugs)
    seg.len() >= 16
        && seg.bytes().any(|b| b.is_ascii_digit())
        && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn infer_param_name(prev_literal: Option<&str>) -> String {
    let Some(prev) = prev_literal else {
        return "id".to_string();
    };
    let lower = prev.to_lowercase();
    if matches!(lower.as_str(), "v1" | "v2" | "v3" | "api") {
        return "id".to_string();
    }
    let singular = lower.strip_suffix('s').unwrap_or(&lower);
    if singular.is_empty() || singular.contains('-') {
        "id".to_string()
    } else {
        format!("{singular}Id")
    }
}

fn dedupe_param_name(base: &str, used: &mut BTreeSet<String>) -> String {
    let clean = if base.is_empty() { "id" } else { base };
    if used.insert(clean.to_string()) {
        return clean.to_string();
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{clean}_{idx}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        idx += 1;
    }
}

fn looks_like_iso_datetime(s: &str) -> bool {
    s.len() >= 19
        && s.as_bytes().get(4) == Some(&b'-')
        && s.as_bytes().get(7) == Some(&b'-')
        && matches!(s.as_bytes().get(10), Some(b'T' | b' '))
        && s.as_bytes().get(13) == Some(&b':')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_numeric_ids_and_templates_in_urls() {
        let (tpl, path_schema, query) = normalize_url_template(
            "https://api.example.com/v1/profiles/89034011022300000000000000343771/status?include=all",
        );
        assert_eq!(tpl, "https://api.example.com/v1/profiles/{profileId}/status");
        assert_eq!(query, vec![("include".to_string(), "all".to_string())]);
        let props = path_schema.get("properties").and_then(Value::as_object).unwrap();
        assert!(props.contains_key("profileId"));
    }

    #[test]
    fn infers_json_body_schema_and_redacts_auth_header_example() {
        let mut body = BTreeMap::new();
        body.insert(
            "text".to_string(),
            json!(r#"{"ids": ["a1"], "active": true, "count": 5, "ts": "2026-11-29T10:00:00Z"}"#),
        );
        let req = HttpRequest {
            id: "rq_demo".to_string(),
            workspace_id: "wk_demo".to_string(),
            name: "Query usage".to_string(),
            method: "post".to_string(),
            url: "https://api.example.com/v1/usages".to_string(),
            body_type: Some("application/json".to_string()),
            body,
            headers: vec![
                HttpRequestHeader {
                    enabled: true,
                    name: "Authorization".to_string(),
                    value: "Bearer super-secret-value".to_string(),
                    id: None,
                },
                HttpRequestHeader {
                    enabled: true,
                    name: "Content-Type".to_string(),
                    value: "application/json".to_string(),
                    id: None,
                },
            ],
            ..Default::default()
        };

        let fmt = infer_format_from_http_request(&req);
        assert_eq!(fmt.method, "POST");
        assert_eq!(fmt.content_type.as_deref(), Some("application/json"));
        let hdr_props = fmt.headers_schema.get("properties").and_then(Value::as_object).unwrap();
        assert_eq!(hdr_props["Authorization"]["example"], "<redacted>");
        assert_eq!(hdr_props["Content-Type"]["example"], "application/json");
        let body_props = fmt.body_schema.get("properties").and_then(Value::as_object).unwrap();
        assert_eq!(body_props["ids"]["type"], "array");
        assert_eq!(body_props["ids"]["items"]["type"], "string");
        assert_eq!(body_props["active"]["type"], "boolean");
        assert_eq!(body_props["count"]["type"], "integer");
        assert_eq!(body_props["ts"]["format"], "date-time");
    }
}
