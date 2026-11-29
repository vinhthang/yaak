use url::Url;

/// Specificity score ordering matched patterns from broadest (lowest) to most specific (highest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct MatchScore {
    pub has_path: bool,
    pub exact_host: bool,
    pub exact_scheme: bool,
    pub exact_path: bool,
    pub literal_chars: usize,
    pub pattern_len: usize,
}

#[derive(Debug, Clone)]
struct ParsedPattern {
    scheme: Option<String>,
    host: String,
    path: Option<String>,
}

#[derive(Debug, Clone)]
struct ParsedCandidate {
    scheme: Option<String>,
    host_and_port: String,
    host_only: String,
    path: String,
}

pub fn normalize_candidate_urls(urls: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in urls {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !out.iter().any(|u| u == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub fn extract_origin_and_host(raw_url: &str) -> Option<(String, String)> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = Url::parse(trimmed)
        && let Some(host) = parsed.host_str()
    {
        let origin = match parsed.port() {
            Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
            None => format!("{}://{}", parsed.scheme(), host),
        };
        return Some((origin, host.to_lowercase()));
    }
    let parsed = parse_candidate(trimmed)?;
    if parsed.host_only.is_empty() || parsed.host_only.contains("${[") {
        return None;
    }
    let scheme = parsed.scheme.unwrap_or_else(|| "https".to_string());
    let origin = format!("{scheme}://{}", parsed.host_and_port);
    Some((origin, parsed.host_only))
}

pub fn url_matches_pattern(candidate_url: &str, pattern: &str) -> Option<MatchScore> {
    let pat_trimmed = pattern.trim();
    if pat_trimmed.is_empty() {
        return None;
    }
    let candidate = parse_candidate(candidate_url.trim())?;
    let parsed_pat = parse_pattern(pat_trimmed)?;

    if let Some(ref pat_scheme) = parsed_pat.scheme {
        let cand_scheme = candidate.scheme.as_deref()?;
        if !glob_match_ci(pat_scheme, cand_scheme) {
            return None;
        }
    }

    let host_target = if parsed_pat.host.contains(':') {
        candidate.host_and_port.as_str()
    } else {
        candidate.host_only.as_str()
    };
    if !glob_match_ci(&parsed_pat.host, host_target) {
        return None;
    }

    let (has_path, exact_path) = match &parsed_pat.path {
        None => (false, false),
        Some(path_pat) => {
            if !path_matches(&candidate.path, path_pat) {
                return None;
            }
            (true, !path_pat.contains('*'))
        }
    };

    let literal_chars = pat_trimmed.chars().filter(|c| *c != '*').count();
    Some(MatchScore {
        has_path,
        exact_host: !parsed_pat.host.contains('*'),
        exact_scheme: parsed_pat.scheme.as_ref().is_some_and(|s| !s.contains('*')),
        exact_path,
        literal_chars,
        pattern_len: pat_trimmed.len(),
    })
}

fn parse_candidate(input: &str) -> Option<ParsedCandidate> {
    if input.is_empty() {
        return None;
    }
    if let Ok(u) = Url::parse(input)
        && let Some(host) = u.host_str()
    {
        let host_only = host.to_lowercase();
        let host_and_port = match u.port() {
            Some(p) => format!("{host_only}:{p}"),
            None => host_only.clone(),
        };
        let path = if u.path().is_empty() { "/".to_string() } else { u.path().to_string() };
        return Some(ParsedCandidate {
            scheme: Some(u.scheme().to_lowercase()),
            host_and_port,
            host_only,
            path,
        });
    }

    let (scheme, rest) = if let Some((s, r)) = input.split_once("://") {
        (Some(s.to_lowercase()), r)
    } else {
        (None, input)
    };
    let without_query = rest.split(['?', '#']).next().unwrap_or(rest);
    let (authority, path_raw) = match without_query.split_once('/') {
        Some((a, p)) => (a, format!("/{p}")),
        None => (without_query, "/".to_string()),
    };
    if authority.is_empty() {
        return None;
    }
    let host_only = strip_port(authority).to_lowercase();
    Some(ParsedCandidate {
        scheme,
        host_and_port: authority.to_lowercase(),
        host_only,
        path: path_raw,
    })
}

fn parse_pattern(pattern: &str) -> Option<ParsedPattern> {
    let without_query = pattern.split(['?', '#']).next().unwrap_or(pattern).trim();
    if without_query.is_empty() {
        return None;
    }
    let (scheme, rest) = if let Some((s, r)) = without_query.split_once("://") {
        (Some(s.to_lowercase()), r)
    } else {
        (None, without_query)
    };
    let (host, path) = match rest.split_once('/') {
        Some((h, p)) => {
            let trimmed_path = p.trim();
            if trimmed_path.is_empty() {
                (h.trim().to_lowercase(), None)
            } else {
                (h.trim().to_lowercase(), Some(format!("/{trimmed_path}")))
            }
        }
        None => (rest.trim().to_lowercase(), None),
    };
    if host.is_empty() {
        return None;
    }
    Some(ParsedPattern { scheme, host, path })
}

fn strip_port(authority: &str) -> &str {
    if let Some(after_bracket) = authority.strip_prefix('[')
        && let Some((ipv6, _)) = after_bracket.split_once(']')
    {
        return ipv6;
    }
    authority.split(':').next().unwrap_or(authority)
}

fn path_matches(candidate_path: &str, pattern_path: &str) -> bool {
    let cand = normalize_path(candidate_path);
    let pat = normalize_path(pattern_path);
    if pat == "/" || pat == "/*" {
        return true;
    }
    if pat.contains('*') {
        return glob_match_exact(&pat, &cand);
    }
    let pat_no_slash = pat.trim_end_matches('/');
    let cand_no_slash = cand.trim_end_matches('/');
    cand_no_slash == pat_no_slash
        || (cand_no_slash.len() > pat_no_slash.len()
            && cand_no_slash.starts_with(pat_no_slash)
            && cand_no_slash.as_bytes()[pat_no_slash.len()] == b'/')
}

fn normalize_path(path: &str) -> String {
    if path.starts_with('/') { path.to_string() } else { format!("/{path}") }
}

pub fn glob_match_ci(pattern: &str, text: &str) -> bool {
    glob_match_exact(&pattern.to_lowercase(), &text.to_lowercase())
}

fn glob_match_exact(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_wildcards_and_exact_hosts_match_case_insensitively() {
        let s_wild =
            url_matches_pattern("https://US.Example.com/v1/items", "*.example.com").unwrap();
        let s_exact =
            url_matches_pattern("https://us.example.com/v1/items", "us.example.com").unwrap();
        assert!(s_exact > s_wild);
        assert!(url_matches_pattern("https://other.org/v1/items", "*.example.com").is_none());
    }

    #[test]
    fn path_prefix_respects_segment_boundaries() {
        assert!(
            url_matches_pattern("https://api.example.com/v1/users", "https://api.example.com/v1")
                .is_some()
        );
        assert!(
            url_matches_pattern("https://api.example.com/v1", "https://api.example.com/v1")
                .is_some()
        );
        assert!(
            url_matches_pattern("https://api.example.com/v10/users", "https://api.example.com/v1")
                .is_none()
        );
    }

    #[test]
    fn path_rules_outrank_host_defaults_and_wildcards() {
        let host_only =
            url_matches_pattern("https://api.example.com/v1/orders/42", "https://api.example.com")
                .unwrap();
        let path_wild = url_matches_pattern(
            "https://api.example.com/v1/orders/42",
            "https://api.example.com/v1/*",
        )
        .unwrap();
        let path_specific = url_matches_pattern(
            "https://api.example.com/v1/orders/42",
            "https://api.example.com/v1/orders",
        )
        .unwrap();

        assert!(host_only < path_wild);
        assert!(path_wild < path_specific);
    }

    #[test]
    fn matches_templated_urls_when_pattern_uses_template_host() {
        assert!(
            url_matches_pattern("https://${[ host ]}/api/v1/items", "${[ host ]}/api/*").is_some()
        );
        assert!(
            url_matches_pattern("https://${[ host ]}/api/v1/items", "api.example.com").is_none()
        );
    }
}
