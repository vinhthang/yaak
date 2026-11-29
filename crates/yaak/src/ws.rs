use futures_util::{SinkExt, StreamExt};
use log::{debug, warn};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use url::Url;
use yaak_crypto::manager::EncryptionManager;
use yaak_http::cookies::CookieStore;
use yaak_http::path_placeholders::apply_path_placeholders;
use yaak_models::models::{
    HttpResponseHeader, WebsocketConnection, WebsocketConnectionState, WebsocketEvent,
    WebsocketEventType, WebsocketRequest,
};
use yaak_models::query_manager::QueryManager;
use yaak_models::render::make_vars_hashmap;
use yaak_models::util::UpdateSource;
use yaak_plugins::events::{
    CallHttpAuthenticationRequest, HttpHeader, PluginContext, RenderPurpose,
};
use yaak_plugins::manager::PluginManager;
use yaak_plugins::template_callback::PluginTemplateCallback;
use yaak_templates::strip_json_comments::maybe_strip_json_comments;
use yaak_templates::{RenderErrorBehavior, RenderOptions, parse_and_render};
use yaak_tls::find_client_certificate;
use yaak_ws::{HeaderMap, HeaderValue, render_websocket_request, ws_connect};

const DEFAULT_RECEIVE_TIMEOUT_MS: u64 = 3000;
const MIN_RECEIVE_TIMEOUT_MS: u64 = 1;
const MAX_RECEIVE_TIMEOUT_MS: u64 = 60_000;
const DEFAULT_PASSIVE_MAX_MESSAGES: usize = 10;

pub struct SendWebsocketRequestWithPluginsParams<'a> {
    pub query_manager: &'a QueryManager,
    pub request: WebsocketRequest,
    pub environment_id: Option<&'a str>,
    pub update_source: UpdateSource,
    pub cookie_jar_id: Option<String>,
    pub plugin_manager: Arc<PluginManager>,
    pub encryption_manager: Arc<EncryptionManager>,
    pub plugin_context: &'a PluginContext,
    pub messages: Option<Vec<String>>,
    pub max_messages: Option<usize>,
    pub receive_timeout_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct WebsocketSessionResult {
    pub connection: WebsocketConnection,
    pub events: Vec<WebsocketEvent>,
}

pub async fn send_websocket_request_with_plugins(
    params: SendWebsocketRequestWithPluginsParams<'_>,
) -> std::result::Result<WebsocketSessionResult, String> {
    let started = Instant::now();
    let (environment_chain, settings, mut cookie_jar) = {
        let db = params.query_manager.connect();
        let environment_chain = db
            .resolve_environments(
                &params.request.workspace_id,
                params.request.folder_id.as_deref(),
                params.environment_id,
            )
            .map_err(|e| format!("Failed to resolve environments: {e}"))?;
        let settings = db.get_settings();
        let provisional_settings = db
            .resolve_settings_for_websocket_request(&params.request)
            .map_err(|e| format!("Failed to resolve request settings: {e}"))?;
        let cookie_jar = match (
            provisional_settings.send_cookies.value || provisional_settings.store_cookies.value,
            params.cookie_jar_id.as_deref(),
        ) {
            (true, Some(id)) => {
                Some(db.get_cookie_jar(id).map_err(|e| format!("Failed to load cookie jar: {e}"))?)
            }
            _ => None,
        };
        (environment_chain, settings, cookie_jar)
    };

    let cb = PluginTemplateCallback::new(
        params.plugin_manager.clone(),
        params.encryption_manager.clone(),
        params.plugin_context,
        RenderPurpose::Send,
    );
    let render_opt = RenderOptions { error_behavior: RenderErrorBehavior::Throw };

    let rendered_url = if params.request.url.contains("${[") {
        let vars = make_vars_hashmap(environment_chain.clone());
        Some(
            parse_and_render(&params.request.url, &vars, &cb, &render_opt)
                .await
                .map_err(|e| format!("Failed to render WebSocket URL: {e}"))?,
        )
    } else {
        None
    };

    let (resolved_settings, resolved_request, auth_context_id) = {
        let extra_urls: Vec<&str> = rendered_url.as_deref().into_iter().collect();
        let db = params.query_manager.connect();
        let resolved_settings = db
            .resolve_settings_for_websocket_request_with_urls(&params.request, &extra_urls)
            .map_err(|e| format!("Failed to resolve request settings: {e}"))?;
        let (auth_type, auth, auth_ctx_id) = db
            .resolve_auth_for_websocket_request_with_urls(&params.request, &extra_urls)
            .map_err(|e| format!("Failed to resolve auth: {e}"))?;
        let headers = db
            .resolve_headers_for_websocket_request_with_urls(&params.request, &extra_urls)
            .map_err(|e| format!("Failed to resolve headers: {e}"))?;
        let mut req = params.request.clone();
        req.authentication_type = auth_type;
        req.authentication = auth;
        req.headers = headers;
        req.message = params.request.message.clone();
        if cookie_jar.is_none()
            && (resolved_settings.send_cookies.value || resolved_settings.store_cookies.value)
            && let Some(id) = params.cookie_jar_id.as_deref()
        {
            cookie_jar =
                Some(db.get_cookie_jar(id).map_err(|e| format!("Failed to load cookie jar: {e}"))?);
        }
        (resolved_settings, req, auth_ctx_id)
    };

    let request =
        render_websocket_request(&resolved_request, environment_chain.clone(), &cb, &render_opt)
            .await
            .map_err(|e| format!("Failed to render WebSocket request: {e}"))?;

    let outbound_messages: Vec<String> = match params.messages {
        Some(list) => {
            let vars = make_vars_hashmap(environment_chain);
            let mut rendered = Vec::with_capacity(list.len());
            for raw in list {
                let text = parse_and_render(&raw, &vars, &cb, &render_opt)
                    .await
                    .map_err(|e| format!("Failed to render WebSocket message: {e}"))?;
                rendered.push(maybe_strip_json_comments(&text));
            }
            rendered
        }
        None if !request.message.is_empty() => {
            vec![maybe_strip_json_comments(&request.message)]
        }
        None => Vec::new(),
    };

    let connection = params
        .query_manager
        .with_tx(|tx| {
            tx.upsert_websocket_connection(
                &WebsocketConnection {
                    workspace_id: request.workspace_id.clone(),
                    request_id: request.id.clone(),
                    url: request.url.clone(),
                    ..Default::default()
                },
                &params.update_source,
            )
        })
        .map_err(|e| format!("Failed to persist WebSocket connection: {e}"))?;

    let (mut url_str, url_parameters) =
        apply_path_placeholders(&request.url, &request.url_parameters);
    if let Some(rest) = url_str.strip_prefix("http://") {
        url_str = format!("ws://{rest}");
    } else if let Some(rest) = url_str.strip_prefix("https://") {
        url_str = format!("wss://{rest}");
    } else if !url_str.starts_with("ws://") && !url_str.starts_with("wss://") {
        url_str.insert_str(0, "ws://");
    }

    let mut url = match Url::parse(&url_str) {
        Ok(u) => u,
        Err(e) => {
            let closed = persist_closed_error(
                params.query_manager,
                &connection,
                &params.update_source,
                format!("Failed to parse URL: {e}"),
                started,
            )?;
            return Ok(WebsocketSessionResult { connection: closed, events: Vec::new() });
        }
    };

    let mut headers = HeaderMap::new();
    for h in &request.headers {
        if (h.name.is_empty() && h.value.is_empty()) || !h.enabled {
            continue;
        }
        let name = http::HeaderName::from_str(&h.name)
            .map_err(|e| format!("Invalid header name '{}': {e}", h.name))?;
        let value = HeaderValue::from_str(&h.value)
            .map_err(|e| format!("Invalid header value for '{}': {e}", h.name))?;
        headers.insert(name, value);
    }

    if let Some(authentication_type) = request.authentication_type.as_deref()
        && authentication_type != "none"
    {
        let plugin_req = CallHttpAuthenticationRequest {
            context_id: format!("{:x}", md5::compute(auth_context_id)),
            values: serde_json::from_value(
                serde_json::to_value(&request.authentication)
                    .map_err(|e| format!("Failed to serialize auth config: {e}"))?,
            )
            .map_err(|e| format!("Invalid auth config: {e}"))?,
            method: "POST".to_string(),
            url: request.url.clone(),
            headers: request
                .headers
                .iter()
                .map(|h| HttpHeader { name: h.name.clone(), value: h.value.clone() })
                .collect(),
            body: None,
        };
        let plugin_result = params
            .plugin_manager
            .call_http_authentication(params.plugin_context, authentication_type, plugin_req)
            .await
            .map_err(|e| format!("Authentication plugin failed: {e}"))?;
        for header in plugin_result.set_headers.unwrap_or_default() {
            if let (Ok(name), Ok(value)) =
                (http::HeaderName::from_str(&header.name), HeaderValue::from_str(&header.value))
            {
                headers.insert(name, value);
            }
        }
        if let Some(query_params) = plugin_result.set_query_parameters
            && !query_params.is_empty()
        {
            let mut pairs = url.query_pairs_mut();
            for p in query_params {
                pairs.append_pair(&p.name, &p.value);
            }
        }
    }

    let valid_query_pairs: Vec<_> =
        url_parameters.into_iter().filter(|p| p.enabled && !p.name.is_empty()).collect();
    if !valid_query_pairs.is_empty() {
        let mut pairs = url.query_pairs_mut();
        for p in valid_query_pairs {
            pairs.append_pair(p.name.as_str(), p.value.as_str());
        }
    }

    let mut cookie_store =
        cookie_jar.as_ref().map(|jar| CookieStore::from_cookies(jar.cookies.clone()));

    if let (true, Some(store)) = (resolved_settings.send_cookies.value, cookie_store.as_ref()) {
        let http_url = convert_ws_url_to_http(&url);
        if let Some(cookie_header_value) = store.get_cookie_header(&http_url) {
            debug!("Inserting cookies into WS upgrade to {url}: {cookie_header_value}");
            if let Ok(val) = HeaderValue::from_str(&cookie_header_value) {
                headers.insert(http::HeaderName::from_static("cookie"), val);
            }
        }
    }

    let client_cert = find_client_certificate(url.as_str(), &settings.client_certificates);
    let (stream, response) = match ws_connect(
        url.as_str(),
        headers,
        resolved_settings.validate_certificates.value,
        client_cert,
        resolved_settings.request_message_size.value,
    )
    .await
    {
        Ok(res) => res,
        Err(e) => {
            let closed = persist_closed_error(
                params.query_manager,
                &connection,
                &params.update_source,
                e.to_string(),
                started,
            )?;
            return Ok(WebsocketSessionResult { connection: closed, events: Vec::new() });
        }
    };

    let response_headers = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|v| HttpResponseHeader { name: name.to_string(), value: v.to_string() })
        })
        .collect::<Vec<_>>();

    if let (true, Some(jar), Some(store)) =
        (resolved_settings.store_cookies.value, cookie_jar.as_mut(), cookie_store.as_mut())
    {
        let set_cookies: Vec<String> = response
            .headers()
            .iter()
            .filter(|(name, _)| name.as_str().eq_ignore_ascii_case("set-cookie"))
            .filter_map(|(_, value)| value.to_str().ok().map(ToString::to_string))
            .collect();
        if !set_cookies.is_empty() {
            store.store_cookies_from_response(&convert_ws_url_to_http(&url), &set_cookies);
            jar.cookies = store.get_all_cookies();
            params
                .query_manager
                .with_tx(|tx| tx.upsert_cookie_jar(jar, &UpdateSource::Background))
                .map_err(|e| format!("Failed to persist cookie jar: {e}"))?;
        }
    }

    let status = response.status().as_u16() as i32;
    let mut connection = params
        .query_manager
        .with_tx(|tx| {
            tx.upsert_websocket_connection(
                &WebsocketConnection {
                    state: WebsocketConnectionState::Connected,
                    headers: response_headers,
                    status,
                    url: url.to_string(),
                    elapsed: started.elapsed().as_millis() as i32,
                    ..connection
                },
                &params.update_source,
            )
        })
        .map_err(|e| format!("Failed to update WebSocket connection: {e}"))?;

    let mut events = Vec::new();
    events.push(record_event(
        params.query_manager,
        &connection,
        false,
        WebsocketEventType::Open,
        Vec::new(),
        &params.update_source,
    )?);

    let (mut write, mut read) = stream.split();
    let max_size = resolved_settings.request_message_size.value;
    let mut send_error: Option<String> = None;

    for msg_text in &outbound_messages {
        if max_size > 0 && msg_text.len() > max_size as usize {
            let err_msg = format!(
                "WebSocket message too large: found {} bytes, the limit is {} bytes",
                msg_text.len(),
                max_size
            );
            events.push(record_event(
                params.query_manager,
                &connection,
                false,
                WebsocketEventType::Error,
                err_msg.as_bytes().to_vec(),
                &params.update_source,
            )?);
            send_error = Some(err_msg);
            break;
        }
        if let Err(e) = write.send(Message::Text(msg_text.clone().into())).await {
            let err_msg = format!("Failed to send WebSocket message: {e}");
            events.push(record_event(
                params.query_manager,
                &connection,
                false,
                WebsocketEventType::Error,
                err_msg.as_bytes().to_vec(),
                &params.update_source,
            )?);
            send_error = Some(err_msg);
            break;
        }
        events.push(record_event(
            params.query_manager,
            &connection,
            false,
            WebsocketEventType::Text,
            msg_text.as_bytes().to_vec(),
            &params.update_source,
        )?);
    }

    let default_max = if outbound_messages.is_empty() {
        DEFAULT_PASSIVE_MAX_MESSAGES
    } else {
        outbound_messages.len()
    };
    let max_data_messages = params.max_messages.unwrap_or(default_max);
    let timeout_ms = params
        .receive_timeout_ms
        .unwrap_or(DEFAULT_RECEIVE_TIMEOUT_MS)
        .clamp(MIN_RECEIVE_TIMEOUT_MS, MAX_RECEIVE_TIMEOUT_MS);

    let mut server_closed = false;
    if send_error.is_none() && max_data_messages > 0 {
        let mut collected = 0usize;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
        while collected < max_data_messages {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline - now;
            match timeout(remaining, read.next()).await {
                Err(_) => break,
                Ok(None) => {
                    server_closed = true;
                    break;
                }
                Ok(Some(Err(e))) => {
                    let err_msg = e.to_string();
                    events.push(record_event(
                        params.query_manager,
                        &connection,
                        true,
                        WebsocketEventType::Error,
                        err_msg.as_bytes().to_vec(),
                        &params.update_source,
                    )?);
                    send_error = Some(err_msg);
                    break;
                }
                Ok(Some(Ok(msg))) => match msg {
                    Message::Ping(payload) => {
                        events.push(record_event(
                            params.query_manager,
                            &connection,
                            true,
                            WebsocketEventType::Ping,
                            payload.to_vec(),
                            &params.update_source,
                        )?);
                        if let Err(e) = write.send(Message::Pong(payload.clone())).await {
                            warn!("Failed to reply Pong: {e}");
                        } else {
                            events.push(record_event(
                                params.query_manager,
                                &connection,
                                false,
                                WebsocketEventType::Pong,
                                payload.to_vec(),
                                &params.update_source,
                            )?);
                        }
                    }
                    Message::Pong(payload) => {
                        events.push(record_event(
                            params.query_manager,
                            &connection,
                            true,
                            WebsocketEventType::Pong,
                            payload.to_vec(),
                            &params.update_source,
                        )?);
                    }
                    Message::Close(frame) => {
                        server_closed = true;
                        let data = frame
                            .map(|f| format!("{} {}", f.code, f.reason).into_bytes())
                            .unwrap_or_default();
                        events.push(record_event(
                            params.query_manager,
                            &connection,
                            true,
                            WebsocketEventType::Close,
                            data,
                            &params.update_source,
                        )?);
                        break;
                    }
                    Message::Text(text) => {
                        events.push(record_event(
                            params.query_manager,
                            &connection,
                            true,
                            WebsocketEventType::Text,
                            text.as_bytes().to_vec(),
                            &params.update_source,
                        )?);
                        collected += 1;
                    }
                    Message::Binary(bin) => {
                        events.push(record_event(
                            params.query_manager,
                            &connection,
                            true,
                            WebsocketEventType::Binary,
                            bin.to_vec(),
                            &params.update_source,
                        )?);
                        collected += 1;
                    }
                    Message::Frame(frame) => {
                        events.push(record_event(
                            params.query_manager,
                            &connection,
                            true,
                            WebsocketEventType::Frame,
                            frame.into_payload().to_vec(),
                            &params.update_source,
                        )?);
                        collected += 1;
                    }
                },
            }
        }
    }

    let _ = timeout(Duration::from_millis(250), write.close()).await;
    if !server_closed {
        events.push(record_event(
            params.query_manager,
            &connection,
            false,
            WebsocketEventType::Close,
            Vec::new(),
            &params.update_source,
        )?);
    }

    connection = params
        .query_manager
        .with_tx(|tx| {
            tx.upsert_websocket_connection(
                &WebsocketConnection {
                    state: WebsocketConnectionState::Closed,
                    elapsed: started.elapsed().as_millis() as i32,
                    error: send_error,
                    ..connection
                },
                &params.update_source,
            )
        })
        .map_err(|e| format!("Failed to finalize WebSocket connection: {e}"))?;

    Ok(WebsocketSessionResult { connection, events })
}

fn persist_closed_error(
    query_manager: &QueryManager,
    connection: &WebsocketConnection,
    update_source: &UpdateSource,
    error: String,
    started: Instant,
) -> std::result::Result<WebsocketConnection, String> {
    query_manager
        .with_tx(|tx| {
            tx.upsert_websocket_connection(
                &WebsocketConnection {
                    error: Some(error),
                    state: WebsocketConnectionState::Closed,
                    elapsed: started.elapsed().as_millis() as i32,
                    ..connection.clone()
                },
                update_source,
            )
        })
        .map_err(|e| format!("Failed to persist WebSocket connection error: {e}"))
}

fn record_event(
    query_manager: &QueryManager,
    connection: &WebsocketConnection,
    is_server: bool,
    message_type: WebsocketEventType,
    message: Vec<u8>,
    update_source: &UpdateSource,
) -> std::result::Result<WebsocketEvent, String> {
    query_manager
        .with_tx(|tx| {
            tx.upsert_websocket_event(
                &WebsocketEvent {
                    connection_id: connection.id.clone(),
                    request_id: connection.request_id.clone(),
                    workspace_id: connection.workspace_id.clone(),
                    is_server,
                    message_type,
                    message,
                    ..Default::default()
                },
                update_source,
            )
        })
        .map_err(|e| format!("Failed to persist WebSocket event: {e}"))
}

fn convert_ws_url_to_http(ws_url: &Url) -> Url {
    let mut http_url = ws_url.clone();
    match ws_url.scheme() {
        "ws" => {
            let _ = http_url.set_scheme("http");
        }
        "wss" => {
            let _ = http_url.set_scheme("https");
        }
        _ => {}
    }
    http_url
}
