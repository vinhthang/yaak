use crate::cli::{DbArgs, DbCommands};
use crate::config::ResolvedDatabaseConfig;
use crate::context::CliContext;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use yaak::response_body::BLOB_BODY_PREFIX;
use yaak_mcp::{DatabaseStatusInfo, DatabaseTableCounts};
use yaak_models::blob_manager::{BlobManager, BodyChunk};
use yaak_models::client_db::WriteDb;
use yaak_models::format_infer::{
    infer_format_from_http_request, infer_format_from_websocket_request,
};
use yaak_models::init_standalone_readonly;
use yaak_models::models::{
    Environment, Folder, HttpRequest, HttpRequestHeader, HttpResponse, RequestFormat, UrlSetting,
    WebsiteCollection, WebsocketRequest, Workspace,
};
use yaak_models::query_manager::QueryManager;
use yaak_models::url_matcher::{extract_origin_and_host, url_matches_pattern};
use yaak_models::util::UpdateSource;

const MAX_CHUNK_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationReport {
    pub workspaces_migrated: usize,
    pub environments_migrated: usize,
    pub folders_migrated: usize,
    pub http_requests_migrated: usize,
    pub websocket_requests_migrated: usize,
    pub grpc_requests_migrated: usize,
    pub responses_migrated: usize,
    pub blob_bodies_migrated: usize,
    pub collections_inferred: usize,
    pub url_settings_inferred: usize,
    pub formats_inferred: usize,
}

pub fn collect_database_status(
    query_manager: &QueryManager,
    config: &ResolvedDatabaseConfig,
) -> Result<DatabaseStatusInfo, String> {
    let db = query_manager.connect();
    let workspaces = db.list_workspaces().map_err(|e| format!("Failed to list workspaces: {e}"))?;

    let mut counts = DatabaseTableCounts { workspaces: workspaces.len(), ..Default::default() };

    for wk in &workspaces {
        counts.environments += db
            .list_environments(&wk.id)
            .map_err(|e| format!("Failed to list environments: {e}"))?
            .len();
        counts.folders +=
            db.list_folders(&wk.id).map_err(|e| format!("Failed to list folders: {e}"))?.len();
        counts.http_requests += db
            .list_http_requests(&wk.id)
            .map_err(|e| format!("Failed to list HTTP requests: {e}"))?
            .len();
        counts.websocket_requests += db
            .list_websocket_requests(&wk.id)
            .map_err(|e| format!("Failed to list WebSocket requests: {e}"))?
            .len();
        counts.website_collections += db
            .list_website_collections(&wk.id)
            .map_err(|e| format!("Failed to list website collections: {e}"))?
            .len();
        counts.url_settings += db
            .list_url_settings(&wk.id)
            .map_err(|e| format!("Failed to list URL settings: {e}"))?
            .len();
        counts.request_formats += db
            .list_request_formats(&wk.id)
            .map_err(|e| format!("Failed to list request formats: {e}"))?
            .len();
    }

    Ok(DatabaseStatusInfo {
        backend: config.backend_name().to_string(),
        config_source: config.config_source_label(),
        target: config.redacted_target(),
        counts,
    })
}

pub fn run(ctx: &CliContext, args: DbArgs) -> i32 {
    match args.command {
        DbCommands::Status { json } => {
            match collect_database_status(ctx.query_manager(), ctx.database_config()) {
                Ok(status) => {
                    if json {
                        match serde_json::to_string_pretty(&status) {
                            Ok(text) => println!("{text}"),
                            Err(e) => {
                                eprintln!("Error: Failed to serialize status JSON: {e}");
                                return 1;
                            }
                        }
                    } else {
                        println!("Backend:             {}", status.backend);
                        println!("Config source:       {}", status.config_source);
                        println!("Target:              {}", status.target);
                        println!("Workspaces:          {}", status.counts.workspaces);
                        println!("Environments:        {}", status.counts.environments);
                        println!("Folders:             {}", status.counts.folders);
                        println!("HTTP requests:       {}", status.counts.http_requests);
                        println!("WebSocket requests:  {}", status.counts.websocket_requests);
                        println!("Website collections: {}", status.counts.website_collections);
                        println!("URL settings:        {}", status.counts.url_settings);
                        println!("Request formats:     {}", status.counts.request_formats);
                    }
                    0
                }
                Err(err) => {
                    eprintln!("Error: {err}");
                    1
                }
            }
        }
        DbCommands::MigrateSqlite { from, blobs, workspace, infer_url_settings, infer_formats } => {
            match migrate_sqlite(
                ctx,
                &from,
                blobs.as_deref(),
                workspace.as_deref(),
                infer_url_settings,
                infer_formats,
            ) {
                Ok(report) => {
                    println!(
                        "Migrated {} workspace(s): {} env(s), {} folder(s), {} HTTP request(s), {} WS request(s), {} gRPC request(s), {} response(s), {} blob body(s); inferred {} collection(s), {} URL setting(s), {} format(s).",
                        report.workspaces_migrated,
                        report.environments_migrated,
                        report.folders_migrated,
                        report.http_requests_migrated,
                        report.websocket_requests_migrated,
                        report.grpc_requests_migrated,
                        report.responses_migrated,
                        report.blob_bodies_migrated,
                        report.collections_inferred,
                        report.url_settings_inferred,
                        report.formats_inferred,
                    );
                    0
                }
                Err(err) => {
                    eprintln!("Error: {err}");
                    1
                }
            }
        }
    }
}

pub fn migrate_sqlite(
    ctx: &CliContext,
    from: &Path,
    blobs: Option<&Path>,
    workspace_filter: Option<&str>,
    infer_url_settings: bool,
    infer_formats: bool,
) -> Result<MigrationReport, String> {
    if !from.is_file() {
        return Err(format!(
            "Source SQLite file does not exist or is not a file: {}",
            from.display()
        ));
    }

    if let crate::config::ResolvedDatabaseBackend::Sqlite { db_path, .. } =
        &ctx.database_config().backend
        && let (Ok(src_canon), Ok(dst_canon)) = (from.canonicalize(), db_path.canonicalize())
        && src_canon == dst_canon
    {
        return Err("Source and destination SQLite databases point to the same file".to_string());
    }

    let inferred_blobs = match blobs {
        Some(p) => {
            if !p.is_file() {
                return Err(format!("Source blobs SQLite file does not exist: {}", p.display()));
            }
            Some(p.to_path_buf())
        }
        None => from.parent().map(|p| p.join("blobs.sqlite")).filter(|p| p.is_file()),
    };

    let (src_qm, src_bm) = init_standalone_readonly(from, inferred_blobs.as_deref())
        .map_err(|e| format!("Failed to open source SQLite read-only: {e}"))?;

    let src_db = src_qm.connect();
    let all_workspaces =
        src_db.list_workspaces().map_err(|e| format!("Failed to list source workspaces: {e}"))?;

    let selected_workspaces: Vec<Workspace> = match workspace_filter {
        Some(filter) => {
            let matches: Vec<Workspace> =
                all_workspaces.into_iter().filter(|w| w.id == filter || w.name == filter).collect();
            if matches.is_empty() {
                return Err(format!(
                    "No workspace matching '{filter}' found in {}",
                    from.display()
                ));
            }
            if matches.len() > 1 {
                return Err(format!(
                    "Multiple workspaces named '{filter}' found; pass an exact workspace ID (wk_...)"
                ));
            }
            matches
        }
        None => all_workspaces,
    };

    let mut report = MigrationReport::default();
    let src = &UpdateSource::Import;

    for wk in selected_workspaces {
        let metas = src_db.list_workspace_metas(&wk.id).unwrap_or_default();
        let cookie_jars = src_db.list_cookie_jars(&wk.id).unwrap_or_default();
        let envs = sort_environments(src_db.list_environments(&wk.id).unwrap_or_default());
        let folders = sort_folders(src_db.list_folders(&wk.id).unwrap_or_default());
        let http_reqs = src_db.list_http_requests(&wk.id).unwrap_or_default();
        let ws_reqs = src_db.list_websocket_requests(&wk.id).unwrap_or_default();
        let grpc_reqs = src_db.list_grpc_requests(&wk.id).unwrap_or_default();
        let responses = src_db.list_http_responses(&wk.id, None).unwrap_or_default();
        let ws_conns = src_db.list_websocket_connections(&wk.id).unwrap_or_default();
        let grpc_conns = src_db.list_grpc_connections(&wk.id).unwrap_or_default();
        let existing_collections = src_db.list_website_collections(&wk.id).unwrap_or_default();
        let existing_url_settings = src_db.list_url_settings(&wk.id).unwrap_or_default();
        let existing_formats = src_db.list_request_formats(&wk.id).unwrap_or_default();

        // Collect response events and connection events upfront while src_db is borrowed.
        let mut resp_events = Vec::new();
        for resp in &responses {
            resp_events.extend(src_db.list_http_response_events(&resp.id).unwrap_or_default());
        }
        let mut ws_events = Vec::new();
        for conn in &ws_conns {
            ws_events.extend(src_db.list_websocket_events(&conn.id).unwrap_or_default());
        }
        let mut grpc_events = Vec::new();
        for conn in &grpc_conns {
            grpc_events.extend(src_db.list_grpc_events(&conn.id).unwrap_or_default());
        }

        let migrated_responses =
            migrate_response_blobs(&responses, src_bm.as_ref(), ctx.blob_manager())?;
        report.blob_bodies_migrated += migrated_responses.1;

        ctx.query_manager()
            .with_tx(|tx| {
                tx.upsert_workspace(&wk, src)?;
                for meta in &metas {
                    tx.upsert_workspace_meta(meta, src)?;
                }
                for jar in &cookie_jars {
                    tx.upsert_cookie_jar(jar, src)?;
                }
                for env in &envs {
                    tx.upsert_environment(env, src)?;
                }
                for folder in &folders {
                    tx.upsert_folder(folder, src)?;
                }
                for req in &http_reqs {
                    tx.upsert_http_request(req, src)?;
                }
                for req in &ws_reqs {
                    tx.upsert_websocket_request(req, src)?;
                }
                for req in &grpc_reqs {
                    tx.upsert_grpc_request(req, src)?;
                }
                for resp in &migrated_responses.0 {
                    tx.upsert_http_response(resp, src, ctx.blob_manager())?;
                }
                for ev in &resp_events {
                    tx.upsert_http_response_event(ev, src)?;
                }
                for conn in &ws_conns {
                    tx.upsert_websocket_connection(conn, src)?;
                }
                for ev in &ws_events {
                    tx.upsert_websocket_event(ev, src)?;
                }
                for conn in &grpc_conns {
                    tx.upsert_grpc_connection(conn, src)?;
                }
                for ev in &grpc_events {
                    tx.upsert_grpc_event(ev, src)?;
                }
                for col in &existing_collections {
                    tx.upsert_website_collection(col, src)?;
                }
                for rule in &existing_url_settings {
                    tx.upsert_url_setting(rule, src)?;
                }
                for fmt in &existing_formats {
                    tx.upsert_request_format(fmt, src)?;
                }

                if infer_url_settings {
                    let (cols, rules) = infer_collections_and_url_settings(
                        tx, &wk, &http_reqs, &ws_reqs, &envs, src,
                    )?;
                    report.collections_inferred += cols;
                    report.url_settings_inferred += rules;
                }

                if infer_formats {
                    report.formats_inferred +=
                        infer_formats_for_requests(tx, &http_reqs, &ws_reqs, src)?;
                }

                Ok::<_, yaak_models::error::Error>(())
            })
            .map_err(|e| format!("Failed migrating workspace '{}' ({}): {e}", wk.name, wk.id))?;

        report.workspaces_migrated += 1;
        report.environments_migrated += envs.len();
        report.folders_migrated += folders.len();
        report.http_requests_migrated += http_reqs.len();
        report.websocket_requests_migrated += ws_reqs.len();
        report.grpc_requests_migrated += grpc_reqs.len();
        report.responses_migrated += migrated_responses.0.len();
    }

    Ok(report)
}

fn migrate_response_blobs(
    responses: &[HttpResponse],
    src_bm: Option<&BlobManager>,
    dst_bm: &BlobManager,
) -> Result<(Vec<HttpResponse>, usize), String> {
    let mut updated = Vec::with_capacity(responses.len());
    let mut bodies_copied = 0usize;
    let src_conn = src_bm.map(|bm| bm.connect());
    let mut seen_body_ids = HashSet::new();

    for resp in responses {
        let mut copy = resp.clone();
        if let Some(ref body_path) = copy.body_path {
            if let Some(body_id) = body_path.strip_prefix(BLOB_BODY_PREFIX) {
                if let Some(ref src_ctx) = src_conn
                    && seen_body_ids.insert(body_id.to_string())
                {
                    let chunks = src_ctx
                        .get_chunks(body_id)
                        .map_err(|e| format!("Failed reading source blob {body_id}: {e}"))?;
                    if !chunks.is_empty() {
                        copy_chunks_to_dest(dst_bm, body_id, &chunks)?;
                        bodies_copied += 1;
                    }
                }
            } else if dst_bm.is_postgres() {
                let path = Path::new(body_path);
                if path.is_file() {
                    let bytes = std::fs::read(path).map_err(|e| {
                        format!("Failed reading local response body {}: {e}", path.display())
                    })?;
                    let body_id = resp.id.clone();
                    if seen_body_ids.insert(body_id.clone()) {
                        write_bytes_to_dest(dst_bm, &body_id, &bytes)?;
                        bodies_copied += 1;
                    }
                    copy.body_path = Some(format!("{BLOB_BODY_PREFIX}{body_id}"));
                } else {
                    // Filesystem path does not exist on this host (e.g., migrating a desktop snapshot);
                    // drop the unreachable local path cleanly instead of keeping a broken reference.
                    copy.body_path = None;
                }
            }
        }
        updated.push(copy);
    }

    Ok((updated, bodies_copied))
}

fn copy_chunks_to_dest(
    dst_bm: &BlobManager,
    body_id: &str,
    chunks: &[BodyChunk],
) -> Result<(), String> {
    dst_bm
        .with_tx(|tx| {
            tx.delete_chunks(body_id)?;
            for chunk in chunks {
                tx.insert_chunk(&BodyChunk::new(body_id, chunk.chunk_index, chunk.data.clone()))?;
            }
            Ok::<_, yaak_models::error::Error>(())
        })
        .map_err(|e| format!("Failed writing destination blob chunks for {body_id}: {e}"))
}

fn write_bytes_to_dest(dst_bm: &BlobManager, body_id: &str, bytes: &[u8]) -> Result<(), String> {
    dst_bm
        .with_tx(|tx| {
            tx.delete_chunks(body_id)?;
            for (idx, slice) in bytes.chunks(MAX_CHUNK_BYTES).enumerate() {
                tx.insert_chunk(&BodyChunk::new(body_id, idx as i32, slice.to_vec()))?;
            }
            Ok::<_, yaak_models::error::Error>(())
        })
        .map_err(|e| format!("Failed writing destination blob bytes for {body_id}: {e}"))
}

fn sort_environments(mut envs: Vec<Environment>) -> Vec<Environment> {
    envs.sort_by(|a, b| {
        let a_base = a.parent_model == "workspace" || a.parent_id.is_none();
        let b_base = b.parent_model == "workspace" || b.parent_id.is_none();
        b_base
            .cmp(&a_base)
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    envs
}

fn sort_folders(folders: Vec<Folder>) -> Vec<Folder> {
    let ids: HashSet<String> = folders.iter().map(|f| f.id.clone()).collect();
    let mut placed: HashSet<String> = HashSet::new();
    let mut remaining = folders;
    let mut ordered = Vec::with_capacity(remaining.len());

    while !remaining.is_empty() {
        let before = remaining.len();
        let mut next = Vec::new();
        for f in remaining {
            let parent_ready = match f.folder_id.as_deref() {
                None => true,
                Some(pid) if !ids.contains(pid) => true,
                Some(pid) => placed.contains(pid),
            };
            if parent_ready {
                placed.insert(f.id.clone());
                ordered.push(f);
            } else {
                next.push(f);
            }
        }
        remaining = next;
        if remaining.len() == before {
            ordered.extend(remaining);
            break;
        }
    }

    ordered
}

struct RequestEndpoint<'a> {
    origin: String,
    host: String,
    url: String,
    auth_type: Option<&'a str>,
    auth: &'a BTreeMap<String, serde_json::Value>,
    headers: &'a [HttpRequestHeader],
    validate_certs: Option<bool>,
    follow_redirects: Option<bool>,
    timeout: Option<i32>,
    send_cookies: Option<bool>,
    store_cookies: Option<bool>,
}

fn pick_templated_auth<'a, I>(endpoints: I) -> Option<(String, BTreeMap<String, serde_json::Value>)>
where
    I: IntoIterator<Item = &'a RequestEndpoint<'a>>,
{
    type TemplatedAuthVote<'v> = (&'v str, &'v BTreeMap<String, serde_json::Value>, usize);
    let mut votes: BTreeMap<(String, String), TemplatedAuthVote<'a>> = BTreeMap::new();
    for ep in endpoints {
        if let Some(at) = ep.auth_type
            && !ep.auth.is_empty()
            && auth_uses_only_templates(ep.auth)
        {
            let serialized = serde_json::to_string(ep.auth).unwrap_or_default();
            let entry = votes.entry((at.to_string(), serialized)).or_insert((at, ep.auth, 0));
            entry.2 += 1;
        }
    }
    votes
        .into_values()
        .max_by_key(|(_, _, count)| *count)
        .map(|(at, auth, _)| (at.to_string(), auth.clone()))
}

fn infer_collections_and_url_settings(
    tx: &WriteDb<'_>,
    workspace: &Workspace,
    http_reqs: &[HttpRequest],
    ws_reqs: &[WebsocketRequest],
    envs: &[Environment],
    source: &UpdateSource,
) -> yaak_models::error::Result<(usize, usize)> {
    let mut endpoints: Vec<RequestEndpoint<'_>> = Vec::new();
    for r in http_reqs {
        if let Some((origin, host)) = extract_origin_and_host(&r.url) {
            endpoints.push(RequestEndpoint {
                origin,
                host,
                url: r.url.clone(),
                auth_type: r.authentication_type.as_deref(),
                auth: &r.authentication,
                headers: &r.headers,
                validate_certs: r
                    .setting_validate_certificates
                    .enabled
                    .then_some(r.setting_validate_certificates.value),
                follow_redirects: r
                    .setting_follow_redirects
                    .enabled
                    .then_some(r.setting_follow_redirects.value),
                timeout: r
                    .setting_request_timeout
                    .enabled
                    .then_some(r.setting_request_timeout.value),
                send_cookies: r
                    .setting_send_cookies
                    .enabled
                    .then_some(r.setting_send_cookies.value),
                store_cookies: r
                    .setting_store_cookies
                    .enabled
                    .then_some(r.setting_store_cookies.value),
            });
        }
    }
    for r in ws_reqs {
        if let Some((origin, host)) = extract_origin_and_host(&r.url) {
            endpoints.push(RequestEndpoint {
                origin,
                host,
                url: r.url.clone(),
                auth_type: r.authentication_type.as_deref(),
                auth: &r.authentication,
                headers: &r.headers,
                validate_certs: r
                    .setting_validate_certificates
                    .enabled
                    .then_some(r.setting_validate_certificates.value),
                follow_redirects: None,
                timeout: None,
                send_cookies: None,
                store_cookies: None,
            });
        }
    }

    if endpoints.is_empty() {
        return Ok((0, 0));
    }

    // Group hosts into registrable site domains when multiple subdomains exist, or keep exact host.
    let distinct_hosts: BTreeSet<String> = endpoints.iter().map(|e| e.host.clone()).collect();
    let domain_groups = group_hosts_into_patterns(&distinct_hosts);

    let sub_envs: Vec<&Environment> =
        envs.iter().filter(|e| e.parent_model == "environment" || e.parent_id.is_some()).collect();
    let single_sub_env = if sub_envs.len() == 1 { Some(sub_envs[0].id.clone()) } else { None };

    let mut cols_created = 0usize;
    for (domain_pattern, hosts) in &domain_groups {
        let base_url = endpoints
            .iter()
            .find(|e| hosts.contains(&e.host))
            .map(|e| e.origin.clone())
            .unwrap_or_default();
        let site_name = if domain_groups.len() == 1 && !workspace.name.trim().is_empty() {
            workspace.name.trim().to_string()
        } else {
            domain_pattern.trim_start_matches("*.").to_string()
        };
        tx.upsert_website_collection(
            &WebsiteCollection {
                workspace_id: workspace.id.clone(),
                domain_pattern: domain_pattern.clone(),
                base_url: base_url.clone(),
                site_name,
                default_environment_id: single_sub_env.clone(),
                description: format!("Inferred from workspace '{}'", workspace.name),
                ..Default::default()
            },
            source,
        )?;
        cols_created += 1;
    }

    let mut by_origin: BTreeMap<String, Vec<&RequestEndpoint<'_>>> = BTreeMap::new();
    for ep in &endpoints {
        by_origin.entry(ep.origin.clone()).or_default().push(ep);
    }

    // Compute a workspace-wide templated auth default (across all endpoints in this collection)
    // so sibling origins (e.g. EU vs US API hosts where requests use literal creds or inherit auth)
    // can still receive the safe `${[ ... ]}` templated auth rule when their auth type matches or is None.
    let workspace_default_templated_auth = pick_templated_auth(endpoints.iter());

    let mut rules_created = 0usize;
    for (origin, group) in by_origin {
        let url_pattern = format!("{origin}/*");

        // Infer auth ONLY when parameterized with `${[ ... ]}` template expressions so raw
        // literal passwords or tokens from individual test requests are never promoted to a shared rule.
        let chosen_auth = pick_templated_auth(group.iter().copied())
            .map(|(at, auth)| (Some(at), auth))
            .or_else(|| {
                workspace_default_templated_auth.as_ref().and_then(|(default_at, default_auth)| {
                    let compatible = group.iter().any(|ep| {
                        ep.auth_type.is_none() || ep.auth_type == Some(default_at.as_str())
                    });
                    if compatible {
                        Some((Some(default_at.clone()), default_auth.clone()))
                    } else {
                        None
                    }
                })
            })
            .unwrap_or((None, BTreeMap::new()));

        // Shared safe headers present on at least 2 requests with identical non-secret or templated values
        let mut header_counts: BTreeMap<(String, String), usize> = BTreeMap::new();
        for ep in &group {
            let mut per_req_seen = BTreeSet::new();
            for h in ep.headers {
                if !h.enabled || h.name.trim().is_empty() {
                    continue;
                }
                if is_sensitive_header_literal(&h.name, &h.value) {
                    continue;
                }
                let key = (h.name.trim().to_string(), h.value.clone());
                if per_req_seen.insert(key.clone()) {
                    *header_counts.entry(key).or_insert(0) += 1;
                }
            }
        }
        let min_header_votes = if group.len() >= 2 { 2 } else { usize::MAX };
        let shared_headers: Vec<HttpRequestHeader> = header_counts
            .into_iter()
            .filter(|(_, c)| *c >= min_header_votes)
            .map(|((name, value), _)| HttpRequestHeader { enabled: true, name, value, id: None })
            .collect();

        let unanimous_bool =
            |vals: Vec<Option<bool>>| -> yaak_models::models::InheritedBoolSetting {
                let set: Vec<bool> = vals.into_iter().flatten().collect();
                if set.len() >= 2 && set.iter().all(|v| *v == set[0]) {
                    yaak_models::models::InheritedBoolSetting { enabled: true, value: set[0] }
                } else {
                    Default::default()
                }
            };
        let unanimous_i32 = |vals: Vec<Option<i32>>| -> yaak_models::models::InheritedIntSetting {
            let set: Vec<i32> = vals.into_iter().flatten().collect();
            if set.len() >= 2 && set.iter().all(|v| *v == set[0]) {
                yaak_models::models::InheritedIntSetting { enabled: true, value: set[0] }
            } else {
                Default::default()
            }
        };

        let setting_validate_certificates =
            unanimous_bool(group.iter().map(|e| e.validate_certs).collect());
        let setting_follow_redirects =
            unanimous_bool(group.iter().map(|e| e.follow_redirects).collect());
        let setting_request_timeout = unanimous_i32(group.iter().map(|e| e.timeout).collect());
        let setting_send_cookies = unanimous_bool(group.iter().map(|e| e.send_cookies).collect());
        let setting_store_cookies = unanimous_bool(group.iter().map(|e| e.store_cookies).collect());

        let has_any_setting = chosen_auth.0.is_some()
            || !shared_headers.is_empty()
            || setting_validate_certificates.enabled
            || setting_follow_redirects.enabled
            || setting_request_timeout.enabled
            || setting_send_cookies.enabled
            || setting_store_cookies.enabled;

        if has_any_setting {
            tx.upsert_url_setting(
                &UrlSetting {
                    workspace_id: workspace.id.clone(),
                    url_pattern,
                    enabled: true,
                    authentication_type: chosen_auth.0,
                    authentication: chosen_auth.1,
                    headers: shared_headers,
                    setting_validate_certificates,
                    setting_follow_redirects,
                    setting_request_timeout,
                    setting_send_cookies,
                    setting_store_cookies,
                    description: format!("Inferred across {} request(s) for {origin}", group.len()),
                    ..Default::default()
                },
                source,
            )?;
            rules_created += 1;
        } else {
            let _ = group.first().map(|ep| url_matches_pattern(&ep.url, &url_pattern));
        }
    }

    Ok((cols_created, rules_created))
}

fn infer_formats_for_requests(
    tx: &WriteDb<'_>,
    http_reqs: &[HttpRequest],
    ws_reqs: &[WebsocketRequest],
    source: &UpdateSource,
) -> yaak_models::error::Result<usize> {
    let mut count = 0usize;
    for req in http_reqs {
        let fmt: RequestFormat = infer_format_from_http_request(req);
        tx.upsert_request_format(&fmt, source)?;
        count += 1;
    }
    for req in ws_reqs {
        let fmt: RequestFormat = infer_format_from_websocket_request(req);
        tx.upsert_request_format(&fmt, source)?;
        count += 1;
    }
    Ok(count)
}

fn group_hosts_into_patterns(hosts: &BTreeSet<String>) -> Vec<(String, BTreeSet<String>)> {
    let mut by_suffix: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for host in hosts {
        let labels: Vec<&str> = host.split('.').collect();
        let key = if labels.len() >= 3 && host.parse::<std::net::IpAddr>().is_err() {
            format!("*.{}.{}", labels[labels.len() - 2], labels[labels.len() - 1])
        } else {
            host.clone()
        };
        by_suffix.entry(key).or_default().insert(host.clone());
    }

    // If a *.domain.tld bucket only contains a single host, prefer the exact host pattern
    // instead of an overly broad wildcard.
    by_suffix
        .into_iter()
        .map(|(pat, set)| {
            if pat.starts_with("*.") && set.len() == 1 {
                (set.iter().next().cloned().unwrap_or(pat), set)
            } else {
                (pat, set)
            }
        })
        .collect()
}

fn auth_uses_only_templates(auth: &BTreeMap<String, serde_json::Value>) -> bool {
    let mut saw_non_empty_string = false;
    for (k, v) in auth {
        if k == "disabled" {
            continue;
        }
        if let Some(s) = v.as_str() {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                continue;
            }
            saw_non_empty_string = true;
            if !trimmed.contains("${[") {
                return false;
            }
        }
    }
    saw_non_empty_string
}

fn is_sensitive_header_literal(name: &str, value: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    let sensitive = matches!(
        lower.as_str(),
        "authorization" | "proxy-authorization" | "cookie" | "x-api-key" | "x-auth-token"
    );
    sensitive && !value.contains("${[")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;
    use yaak_models::init_standalone;
    use yaak_models::models::{Environment, HttpRequest, HttpResponse, Workspace};

    #[test]
    fn infer_url_settings_skips_literal_credentials_and_promotes_templated_auth() {
        let dir = TempDir::new().unwrap();
        let src_db = dir.path().join("src.sqlite");
        let src_blobs = dir.path().join("src-blobs.sqlite");
        let dst_dir = dir.path().join("dst");
        std::fs::create_dir_all(&dst_dir).unwrap();

        let (src_qm, src_bm, _rx) = init_standalone(&src_db, &src_blobs).unwrap();
        let wk_id = src_qm
            .with_tx(|tx| {
                let s = &UpdateSource::Sync;
                let wk = tx.upsert_workspace(
                    &Workspace { name: "Sample API".into(), ..Default::default() },
                    s,
                )?;
                let base = tx.ensure_base_environment(&wk.id)?;
                tx.upsert_environment(
                    &Environment {
                        workspace_id: wk.id.clone(),
                        name: "Staging".into(),
                        parent_model: "environment".into(),
                        parent_id: Some(base.id),
                        ..Default::default()
                    },
                    s,
                )?;
                let mut auth_tmpl = BTreeMap::new();
                auth_tmpl.insert("username".into(), json!("${[ user ]}"));
                auth_tmpl.insert("password".into(), json!("${[ pass ]}"));
                let req1 = tx.upsert_http_request(
                    &HttpRequest {
                        workspace_id: wk.id.clone(),
                        name: "Templated".into(),
                        url: "https://api.example.test/v1/items/abc".into(),
                        authentication_type: Some("basic".into()),
                        authentication: auth_tmpl,
                        ..Default::default()
                    },
                    s,
                )?;

                let mut auth_literal = BTreeMap::new();
                auth_literal.insert("username".into(), json!("alice"));
                auth_literal.insert("password".into(), json!("hardcoded-pw"));
                tx.upsert_http_request(
                    &HttpRequest {
                        workspace_id: wk.id.clone(),
                        name: "Literal".into(),
                        url: "https://us.api.example.test/v1/items/123".into(),
                        authentication_type: Some("basic".into()),
                        authentication: auth_literal,
                        ..Default::default()
                    },
                    s,
                )?;

                let resp = tx.upsert_http_response(
                    &HttpResponse {
                        id: "rs_1".into(),
                        workspace_id: wk.id.clone(),
                        request_id: req1.id.clone(),
                        body_path: Some("blob://rs_1".into()),
                        ..Default::default()
                    },
                    s,
                    &src_bm,
                )?;
                src_bm.with_tx(|btx| {
                    btx.insert_chunk(&BodyChunk::new(&resp.id, 0, b"hello".to_vec()))
                })?;

                Ok::<_, yaak_models::error::Error>(wk.id)
            })
            .unwrap();

        let ctx = CliContext::new_with_options(dst_dir, "app.yaak.desktop.dev", None, None);
        let report =
            migrate_sqlite(&ctx, &src_db, Some(&src_blobs), Some("Sample API"), true, true)
                .unwrap();

        assert_eq!(report.workspaces_migrated, 1);
        assert_eq!(report.http_requests_migrated, 2);
        assert_eq!(report.blob_bodies_migrated, 1);
        assert_eq!(report.collections_inferred, 1);
        assert_eq!(report.url_settings_inferred, 2);
        assert_eq!(report.formats_inferred, 2);

        let dst = ctx.db();
        let rules = dst.list_url_settings(&wk_id).unwrap();
        assert_eq!(rules.len(), 2);
        for rule in &rules {
            assert_eq!(rule.authentication_type.as_deref(), Some("basic"));
            assert_eq!(rule.authentication.get("password"), Some(&json!("${[ pass ]}")));
            assert_ne!(rule.authentication.get("password"), Some(&json!("hardcoded-pw")));
        }

        let cols = dst.list_website_collections(&wk_id).unwrap();
        assert_eq!(cols.len(), 1);
        assert_eq!(cols[0].domain_pattern, "*.example.test");
        assert!(cols[0].default_environment_id.is_some());

        let formats = dst.list_request_formats(&wk_id).unwrap();
        assert_eq!(formats.len(), 2);

        // Idempotent second run must not duplicate inferred records
        let report2 =
            migrate_sqlite(&ctx, &src_db, Some(&src_blobs), Some(&wk_id), true, true).unwrap();
        assert_eq!(report2.workspaces_migrated, 1);
        assert_eq!(dst.list_url_settings(&wk_id).unwrap().len(), 2);
        assert_eq!(dst.list_website_collections(&wk_id).unwrap().len(), 1);
        assert_eq!(dst.list_request_formats(&wk_id).unwrap().len(), 2);
    }
}
