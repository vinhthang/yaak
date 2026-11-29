use crate::cli::McpArgs;
use crate::commands::db::collect_database_status;
use crate::config::ResolvedDatabaseConfig;
use crate::context::{CliContext, CliExecutionContext};
use crate::plugin_events::SendContexts;
use rand::RngExt;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use yaak::send::{SendHttpRequestWithPluginsParams, send_http_request_with_plugins};
use yaak::ws::{SendWebsocketRequestWithPluginsParams, send_websocket_request_with_plugins};
use yaak_crypto::manager::EncryptionManager;
use yaak_http::manager::HttpConnectionManager;
use yaak_mcp::{
    CollectionResolutionResult, DatabaseStatusInfo, EnvironmentSummary, HostResult, McpHost,
    SentHttpResponse, UrlResolutionResult, WebsiteCollectionMatchInfo, WebsocketSendParams,
    WebsocketSession, WorkspaceInfo,
};
use yaak_models::blob_manager::BlobManager;
use yaak_models::client_db::ClientDb;
use yaak_models::models::{
    Environment, Folder, HttpRequest, RequestFormat, UrlSetting, WebsiteCollection,
    WebsocketRequest,
};
use yaak_models::query_manager::QueryManager;
use yaak_models::util::UpdateSource;
use yaak_plugins::events::{PluginContext, ShowToastRequest};
use yaak_plugins::manager::PluginManager;

enum Transport {
    Stdio,
    Http {
        host: IpAddr,
        port: u16,
        token: Option<String>,
    },
}

impl From<McpArgs> for Transport {
    fn from(args: McpArgs) -> Self {
        if args.http {
            Transport::Http { host: args.host, port: args.port, token: args.token }
        } else {
            Transport::Stdio
        }
    }
}

pub async fn run(
    ctx: &CliContext,
    args: McpArgs,
    environment: Option<&str>,
    cookie_jar_id: Option<&str>,
) -> i32 {
    let host = CliMcpHost {
        query_manager: ctx.query_manager().clone(),
        blob_manager: ctx.blob_manager().clone(),
        database_config: ctx.database_config().clone(),
        plugin_manager: ctx.plugin_manager(),
        encryption_manager: ctx.encryption_manager.clone(),
        connection_manager: ctx.connection_manager().clone(),
        response_dir: ctx.data_dir().join("responses"),
        send_contexts: ctx.send_contexts().await,
        environment_id: environment.map(str::to_string),
        cookie_jar_id: cookie_jar_id.map(str::to_string),
    };
    let result = match Transport::from(args) {
        Transport::Stdio => yaak_mcp::serve_stdio(host).await,
        Transport::Http { host: bind_host, port, token } => {
            serve_http(host, bind_host, port, token).await
        }
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Error: {error}");
            1
        }
    }
}

async fn serve_http(
    host: CliMcpHost,
    bind_host: IpAddr,
    port: u16,
    token: Option<String>,
) -> Result<(), String> {
    let token = token.unwrap_or_else(generate_token);
    let addr = SocketAddr::from((bind_host, port));
    let server = yaak_mcp::http::serve(Arc::new(host), addr, token.clone())
        .await
        .map_err(|e| format!("Failed to start MCP server on {addr}: {e}"))?;
    eprintln!("Yaak MCP server listening on http://{}{}", server.addr, yaak_mcp::http::PATH);
    eprintln!("Token: {token}");
    eprintln!("Clients must send it as \"Authorization: Bearer <token>\". Press Ctrl+C to stop.");
    wait_for_shutdown_signal().await?;
    server.stop().await;
    Ok(())
}

async fn wait_for_shutdown_signal() -> Result<(), String> {
    #[cfg(unix)]
    {
        let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .map_err(|e| format!("Failed to install SIGTERM handler: {e}"))?;
        tokio::select! {
            res = tokio::signal::ctrl_c() => {
                res.map_err(|e| format!("Failed to wait for Ctrl+C: {e}"))?;
            }
            _ = sigterm.recv() => {}
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await.map_err(|e| format!("Failed to wait for Ctrl+C: {e}"))
    }
}

fn generate_token() -> String {
    hex::encode(rand::rng().random::<[u8; 32]>())
}

/// Every workspace in the database is "open", and the global `--environment`
/// and `--cookie-jar` flags stand in for a window's selection.
struct CliMcpHost {
    query_manager: QueryManager,
    blob_manager: BlobManager,
    database_config: ResolvedDatabaseConfig,
    plugin_manager: Arc<PluginManager>,
    encryption_manager: Arc<EncryptionManager>,
    connection_manager: Arc<HttpConnectionManager>,
    response_dir: PathBuf,
    send_contexts: SendContexts,
    environment_id: Option<String>,
    cookie_jar_id: Option<String>,
}

/// Registers a send's execution context for as long as the send runs.
struct SendContextGuard<'a> {
    send_contexts: &'a SendContexts,
    id: String,
}

impl<'a> SendContextGuard<'a> {
    fn new(send_contexts: &'a SendContexts, id: &str, context: CliExecutionContext) -> Self {
        send_contexts.lock().expect("send contexts lock").insert(id.to_string(), context);
        Self { send_contexts, id: id.to_string() }
    }
}

impl Drop for SendContextGuard<'_> {
    fn drop(&mut self) {
        self.send_contexts.lock().expect("send contexts lock").remove(&self.id);
    }
}

impl CliMcpHost {
    fn resolve_send_env_and_cookies(
        &self,
        workspace_id: &str,
        request_workspace_id: &str,
        environment_id: Option<String>,
        request_url: Option<&str>,
        kind: &str,
    ) -> HostResult<(Option<String>, Option<String>)> {
        let environment_id = match environment_id {
            Some(environment_id) => {
                if request_workspace_id != workspace_id {
                    return Err(format!("{kind} does not belong to the selected workspace"));
                }
                let environment = self
                    .query_manager
                    .connect()
                    .get_environment_for_workspace(request_workspace_id, &environment_id)
                    .map_err(|e| e.to_string())?;
                Some(environment.id)
            }
            None => match self.active_environment_id(request_workspace_id)? {
                Some(id) => Some(id),
                None => {
                    if let Some(url) = request_url.map(str::trim).filter(|u| !u.is_empty()) {
                        let db = self.query_manager.connect();
                        db.resolve_default_environment_for_url(request_workspace_id, &[url])
                            .map_err(|e| e.to_string())?
                            .and_then(|env_id| {
                                db.get_environment_for_workspace(request_workspace_id, &env_id)
                                    .ok()
                                    .map(|e| e.id)
                            })
                    } else {
                        None
                    }
                }
            },
        };
        let cookie_jar_id = match &self.cookie_jar_id {
            Some(id) => Some(id.clone()),
            None => self
                .query_manager
                .connect()
                .list_cookie_jars(request_workspace_id)
                .map_err(|e| format!("Failed to list cookie jars: {e}"))?
                .into_iter()
                .min_by_key(|jar| jar.created_at)
                .map(|jar| jar.id),
        };
        Ok((environment_id, cookie_jar_id))
    }

    fn build_url_resolution_result(
        db: &ClientDb<'_>,
        workspace_id: &str,
        url: &str,
    ) -> HostResult<UrlResolutionResult> {
        let probe = HttpRequest {
            workspace_id: workspace_id.to_string(),
            url: url.to_string(),
            ..Default::default()
        };
        let layer =
            db.resolve_url_settings_layer(workspace_id, &[url]).map_err(|e| e.to_string())?;
        let (effective_authentication_type, effective_authentication, _) =
            db.resolve_auth_for_http_request(&probe).map_err(|e| e.to_string())?;
        let effective_headers =
            db.resolve_headers_for_http_request(&probe).map_err(|e| e.to_string())?;
        let settings = db.resolve_settings_for_http_request(&probe).map_err(|e| e.to_string())?;
        let effective_default_environment_id = db
            .resolve_default_environment_for_url(workspace_id, &[url])
            .map_err(|e| e.to_string())?;

        Ok(UrlResolutionResult {
            workspace_id: workspace_id.to_string(),
            url: url.to_string(),
            matched_rules: layer.matched_rules,
            effective_authentication_type,
            effective_authentication,
            effective_headers,
            effective_default_environment_id,
            effective_validate_certificates: settings.validate_certificates.value,
            effective_follow_redirects: settings.follow_redirects.value,
            effective_request_timeout: settings.request_timeout.value,
            effective_send_cookies: settings.send_cookies.value,
            effective_store_cookies: settings.store_cookies.value,
            effective_http_version: settings.http_version.value,
        })
    }
}

impl McpHost for CliMcpHost {
    fn list_workspaces(&self) -> HostResult<Vec<WorkspaceInfo>> {
        let workspaces =
            self.query_manager.connect().list_workspaces().map_err(|e| e.to_string())?;
        Ok(workspaces.into_iter().map(|w| WorkspaceInfo { id: w.id, name: w.name }).collect())
    }

    fn active_environment_id(&self, workspace_id: &str) -> HostResult<Option<String>> {
        let Some(environment_id) = &self.environment_id else {
            return Ok(None);
        };
        Ok(self
            .query_manager
            .connect()
            .get_environment_for_workspace(workspace_id, environment_id)
            .ok()
            .map(|e| e.id))
    }

    fn list_environments(&self, workspace_id: &str) -> HostResult<Vec<EnvironmentSummary>> {
        let mut environments = self
            .query_manager
            .with_tx(|tx| {
                tx.ensure_base_environment(workspace_id)?;
                tx.list_environments(workspace_id)
            })
            .map_err(|e| format!("Failed to list environments: {e}"))?;
        environments.retain(|e| matches!(e.parent_model.as_str(), "workspace" | "environment"));
        environments.sort_by(|a, b| {
            let a_is_base = a.parent_model == "workspace";
            let b_is_base = b.parent_model == "workspace";
            b_is_base
                .cmp(&a_is_base)
                .then_with(|| a.sort_priority.total_cmp(&b.sort_priority))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(environments
            .into_iter()
            .map(|e| EnvironmentSummary {
                is_base: e.parent_model == "workspace",
                id: e.id,
                workspace_id: e.workspace_id,
                name: e.name,
                parent_model: e.parent_model,
                parent_id: e.parent_id,
                color: e.color,
                variable_names: e.variables.into_iter().map(|v| v.name).collect(),
            })
            .collect())
    }

    fn get_environment(&self, workspace_id: &str, environment_id: &str) -> HostResult<Environment> {
        self.query_manager
            .connect()
            .get_environment_for_workspace(workspace_id, environment_id)
            .map_err(|e| e.to_string())
    }

    fn list_http_requests(&self, workspace_id: &str) -> HostResult<Vec<HttpRequest>> {
        self.query_manager.connect().list_http_requests(workspace_id).map_err(|e| e.to_string())
    }

    fn get_http_request(&self, id: &str) -> HostResult<Option<HttpRequest>> {
        Ok(self.query_manager.connect().get_http_request(id).ok())
    }

    fn upsert_http_request(&self, request: &HttpRequest) -> HostResult<HttpRequest> {
        self.query_manager
            .with_tx(|tx| tx.upsert_http_request(request, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to upsert HTTP request: {e}"))
    }

    fn delete_http_request(&self, id: &str) -> HostResult<HttpRequest> {
        self.query_manager
            .with_tx(|tx| tx.delete_http_request_by_id(id, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to delete HTTP request: {e}"))
    }

    fn list_folders(&self, workspace_id: &str) -> HostResult<Vec<Folder>> {
        self.query_manager.connect().list_folders(workspace_id).map_err(|e| e.to_string())
    }

    fn list_folder_http_requests_recursive(
        &self,
        workspace_id: &str,
        folder_id: &str,
    ) -> HostResult<Vec<HttpRequest>> {
        let db = self.query_manager.connect();
        let folder = db
            .get_folder(folder_id)
            .map_err(|_| format!("Folder with ID {folder_id} not found"))?;
        if folder.workspace_id != workspace_id {
            return Err(format!("Folder {folder_id} does not belong to workspace {workspace_id}"));
        }
        let mut requests = db
            .list_http_requests_for_folder_recursive(folder_id)
            .map_err(|e| format!("Failed to list folder HTTP requests: {e}"))?;
        requests.sort_by(|a, b| {
            a.sort_priority.total_cmp(&b.sort_priority).then_with(|| a.id.cmp(&b.id))
        });
        Ok(requests)
    }

    fn upsert_folder(&self, folder: &Folder) -> HostResult<Folder> {
        self.query_manager
            .with_tx(|tx| tx.upsert_folder(folder, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to upsert folder: {e}"))
    }

    fn delete_folder(&self, id: &str) -> HostResult<Folder> {
        self.query_manager
            .with_tx(|tx| tx.delete_folder_by_id(id, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to delete folder: {e}"))
    }

    async fn send_http_request(
        &self,
        workspace_id: &str,
        request: HttpRequest,
        environment_id: Option<String>,
    ) -> HostResult<SentHttpResponse> {
        let (environment_id, cookie_jar_id) = self.resolve_send_env_and_cookies(
            workspace_id,
            &request.workspace_id,
            environment_id,
            Some(&request.url),
            "HTTP request",
        )?;
        let plugin_context =
            PluginContext::new(Some("cli".to_string()), Some(request.workspace_id.clone()));
        let _send_context = SendContextGuard::new(
            &self.send_contexts,
            &plugin_context.id,
            CliExecutionContext {
                request_id: Some(request.id.clone()),
                workspace_id: Some(request.workspace_id.clone()),
                environment_id: environment_id.clone(),
                cookie_jar_id: cookie_jar_id.clone(),
            },
        );

        let result = send_http_request_with_plugins(SendHttpRequestWithPluginsParams {
            query_manager: &self.query_manager,
            blob_manager: &self.blob_manager,
            request,
            environment_id: environment_id.as_deref(),
            update_source: UpdateSource::Sync,
            cookie_jar_id,
            response_dir: &self.response_dir,
            emit_events_to: None,
            emit_response_body_chunks_to: None,
            existing_response: None,
            plugin_manager: self.plugin_manager.clone(),
            encryption_manager: self.encryption_manager.clone(),
            plugin_context: &plugin_context,
            cancelled_rx: None,
            connection_manager: &self.connection_manager,
        })
        .await
        .map_err(|e| e.to_string())?;
        let store = yaak::response_body::StorageResponseBodyStore::new(
            &self.query_manager,
            &self.blob_manager,
        );
        let body = yaak::response_body::read_sent_response_bytes(
            &store,
            &result.response.id,
            result.response_body,
        );
        Ok(SentHttpResponse { response: result.response, body })
    }

    fn get_http_response(&self, workspace_id: &str, id: &str) -> HostResult<SentHttpResponse> {
        let db = self.query_manager.connect();
        let response = if let Ok(resp) = db.get_http_response(id) {
            if resp.workspace_id != workspace_id {
                return Err(format!(
                    "HTTP response {id} does not belong to workspace {workspace_id}"
                ));
            }
            resp
        } else if let Ok(req) = db.get_http_request(id) {
            if req.workspace_id != workspace_id {
                return Err(format!(
                    "HTTP request {id} does not belong to workspace {workspace_id}"
                ));
            }
            db.list_http_responses_for_request(&req.id, Some(1))
                .map_err(|e| format!("Failed to list HTTP responses: {e}"))?
                .into_iter()
                .next()
                .ok_or_else(|| format!("HTTP request {} has no stored responses yet", req.id))?
        } else if id.starts_with("gr_") {
            return Err(format!(
                "{id} is a gRPC request, and these tools only work with HTTP requests. Use the Yaak app or the `yaak response` CLI commands for it."
            ));
        } else if id.starts_with("wr_") {
            return Err(format!(
                "{id} is a WebSocket request, and these tools only work with HTTP requests. Use the Yaak app or the `yaak response` CLI commands for it."
            ));
        } else {
            return Err(format!("No HTTP response or request with ID {id} found"));
        };

        let store = yaak::response_body::StorageResponseBodyStore::new(
            &self.query_manager,
            &self.blob_manager,
        );
        let body = if store.has_stored_body(&response.id).map_err(|e| e.to_string())? {
            Some(
                yaak::response_body::read_all_bytes(&store, &response.id)
                    .map_err(|e| e.to_string())?,
            )
        } else {
            None
        };
        Ok(SentHttpResponse { response, body })
    }

    fn list_websocket_requests(&self, workspace_id: &str) -> HostResult<Vec<WebsocketRequest>> {
        self.query_manager
            .connect()
            .list_websocket_requests(workspace_id)
            .map_err(|e| e.to_string())
    }

    fn get_websocket_request(&self, id: &str) -> HostResult<Option<WebsocketRequest>> {
        Ok(self.query_manager.connect().get_websocket_request(id).ok())
    }

    fn upsert_websocket_request(&self, request: &WebsocketRequest) -> HostResult<WebsocketRequest> {
        self.query_manager
            .with_tx(|tx| tx.upsert_websocket_request(request, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to upsert WebSocket request: {e}"))
    }

    fn delete_websocket_request(&self, id: &str) -> HostResult<WebsocketRequest> {
        self.query_manager
            .with_tx(|tx| tx.delete_websocket_request_by_id(id, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to delete WebSocket request: {e}"))
    }

    async fn send_websocket_request(
        &self,
        workspace_id: &str,
        request: WebsocketRequest,
        params: WebsocketSendParams,
    ) -> HostResult<WebsocketSession> {
        let (environment_id, cookie_jar_id) = self.resolve_send_env_and_cookies(
            workspace_id,
            &request.workspace_id,
            params.environment_id,
            Some(&request.url),
            "WebSocket request",
        )?;
        let plugin_context =
            PluginContext::new(Some("cli".to_string()), Some(request.workspace_id.clone()));
        let _send_context = SendContextGuard::new(
            &self.send_contexts,
            &plugin_context.id,
            CliExecutionContext {
                request_id: Some(request.id.clone()),
                workspace_id: Some(request.workspace_id.clone()),
                environment_id: environment_id.clone(),
                cookie_jar_id: cookie_jar_id.clone(),
            },
        );
        let result = send_websocket_request_with_plugins(SendWebsocketRequestWithPluginsParams {
            query_manager: &self.query_manager,
            request,
            environment_id: environment_id.as_deref(),
            update_source: UpdateSource::Sync,
            cookie_jar_id,
            plugin_manager: self.plugin_manager.clone(),
            encryption_manager: self.encryption_manager.clone(),
            plugin_context: &plugin_context,
            messages: params.messages,
            max_messages: params.max_messages,
            receive_timeout_ms: params.receive_timeout_ms,
        })
        .await?;
        Ok(WebsocketSession { connection: result.connection, events: result.events })
    }

    fn get_websocket_connection(
        &self,
        workspace_id: &str,
        id: &str,
    ) -> HostResult<WebsocketSession> {
        let db = self.query_manager.connect();
        let connection = if let Ok(conn) = db.get_websocket_connection(id) {
            if conn.workspace_id != workspace_id {
                return Err(format!(
                    "WebSocket connection {id} does not belong to workspace {workspace_id}"
                ));
            }
            conn
        } else if let Ok(req) = db.get_websocket_request(id) {
            if req.workspace_id != workspace_id {
                return Err(format!(
                    "WebSocket request {id} does not belong to workspace {workspace_id}"
                ));
            }
            let mut conns = db
                .list_websocket_connections_for_request(&req.id)
                .map_err(|e| format!("Failed to list WebSocket connections: {e}"))?;
            conns.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
            conns
                .into_iter()
                .next()
                .ok_or_else(|| format!("WebSocket request {} has no connections yet", req.id))?
        } else if id.starts_with("rq_") || id.starts_with("rs_") {
            return Err(format!(
                "{id} is an HTTP request/response, and get_websocket_connection only works with WebSocket connections or requests."
            ));
        } else {
            return Err(format!("No WebSocket connection or request with ID {id} found"));
        };
        let mut events = db
            .list_websocket_events(&connection.id)
            .map_err(|e| format!("Failed to list WebSocket events: {e}"))?;
        events.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
        Ok(WebsocketSession { connection, events })
    }

    fn get_database_status(&self) -> HostResult<DatabaseStatusInfo> {
        collect_database_status(&self.query_manager, &self.database_config)
    }

    fn list_website_collections(
        &self,
        workspace_id: Option<&str>,
    ) -> HostResult<Vec<WebsiteCollection>> {
        let db = self.query_manager.connect();
        match workspace_id {
            Some(wid) => db.list_website_collections(wid).map_err(|e| e.to_string()),
            None => db.list_all_website_collections().map_err(|e| e.to_string()),
        }
    }

    fn upsert_website_collection(
        &self,
        collection: &WebsiteCollection,
    ) -> HostResult<WebsiteCollection> {
        self.query_manager
            .with_tx(|tx| tx.upsert_website_collection(collection, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to upsert website collection: {e}"))
    }

    fn delete_website_collection(&self, id: &str) -> HostResult<WebsiteCollection> {
        self.query_manager
            .with_tx(|tx| tx.delete_website_collection_by_id(id, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to delete website collection: {e}"))
    }

    fn resolve_collection_for_url(
        &self,
        url: &str,
        method: Option<&str>,
    ) -> HostResult<CollectionResolutionResult> {
        let db = self.query_manager.connect();
        let matched = db.resolve_collections_for_url(url).map_err(|e| e.to_string())?;
        let mut collections = Vec::with_capacity(matched.len());
        for entry in matched {
            let wid = entry.collection.workspace_id.clone();
            let workspace = db.get_workspace(&wid).map_err(|e| e.to_string())?;
            let url_resolution = Self::build_url_resolution_result(&db, &wid, url)?;
            let matching_formats = db
                .find_request_formats_by_url(Some(&wid), method, url)
                .map_err(|e| e.to_string())?;
            collections.push(WebsiteCollectionMatchInfo {
                collection: entry.collection,
                workspace: WorkspaceInfo { id: workspace.id, name: workspace.name },
                url_resolution,
                matching_formats,
            });
        }
        Ok(CollectionResolutionResult { url: url.to_string(), collections })
    }

    fn list_url_settings(&self, workspace_id: &str) -> HostResult<Vec<UrlSetting>> {
        self.query_manager.connect().list_url_settings(workspace_id).map_err(|e| e.to_string())
    }

    fn upsert_url_setting(&self, rule: &UrlSetting) -> HostResult<UrlSetting> {
        self.query_manager
            .with_tx(|tx| tx.upsert_url_setting(rule, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to upsert URL setting: {e}"))
    }

    fn delete_url_setting(&self, id: &str) -> HostResult<UrlSetting> {
        self.query_manager
            .with_tx(|tx| tx.delete_url_setting_by_id(id, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to delete URL setting: {e}"))
    }

    fn resolve_url_settings(
        &self,
        workspace_id: &str,
        url: &str,
    ) -> HostResult<UrlResolutionResult> {
        let db = self.query_manager.connect();
        Self::build_url_resolution_result(&db, workspace_id, url)
    }

    fn list_request_formats(
        &self,
        workspace_id: Option<&str>,
        method: Option<&str>,
        url_substring: Option<&str>,
    ) -> HostResult<Vec<RequestFormat>> {
        let db = self.query_manager.connect();
        let mut formats = match workspace_id {
            Some(wid) => db.list_request_formats(wid).map_err(|e| e.to_string())?,
            None => db.list_all_request_formats().map_err(|e| e.to_string())?,
        };
        if let Some(m) = method.map(str::trim).filter(|m| !m.is_empty()) {
            formats.retain(|f| f.method.eq_ignore_ascii_case(m));
        }
        if let Some(sub) = url_substring.map(str::trim).filter(|s| !s.is_empty()) {
            let sub_lower = sub.to_lowercase();
            formats.retain(|f| f.url_template.to_lowercase().contains(&sub_lower));
        }
        Ok(formats)
    }

    fn get_request_format(
        &self,
        id: Option<&str>,
        workspace_id: Option<&str>,
        method: Option<&str>,
        url: Option<&str>,
    ) -> HostResult<Vec<RequestFormat>> {
        let db = self.query_manager.connect();
        if let Some(id) = id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(fmt) = db.get_request_format(id) {
                return Ok(vec![fmt]);
            }
            if let Some(wid) = workspace_id
                && let Some(fmt) = db.get_request_format_by_request_id(wid, id)
            {
                return Ok(vec![fmt]);
            }
            let by_req: Vec<RequestFormat> = db
                .list_all_request_formats()
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|f| f.request_id.as_deref() == Some(id))
                .collect();
            if !by_req.is_empty() {
                return Ok(by_req);
            }
            return Err(format!("No request format found with ID or request ID {id}"));
        }
        if let Some(url) = url.map(str::trim).filter(|s| !s.is_empty()) {
            return db
                .find_request_formats_by_url(workspace_id, method, url)
                .map_err(|e| e.to_string());
        }
        Err("Provide either 'id' or 'url' to get_request_format".to_string())
    }

    fn upsert_request_format(&self, format: &RequestFormat) -> HostResult<RequestFormat> {
        self.query_manager
            .with_tx(|tx| tx.upsert_request_format(format, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to upsert request format: {e}"))
    }

    fn delete_request_format(&self, id: &str) -> HostResult<RequestFormat> {
        self.query_manager
            .with_tx(|tx| tx.delete_request_format_by_id(id, &UpdateSource::Sync))
            .map_err(|e| format!("Failed to delete request format: {e}"))
    }

    fn show_toast(&self, toast: ShowToastRequest) -> HostResult<()> {
        // stdout carries the protocol
        eprintln!("[mcp] {}", toast.message);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::{CallToolRequestParams, CallToolResult};
    use rmcp::service::RunningService;
    use rmcp::{RoleClient, ServiceExt};
    use serde_json::{Value, json};
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::mpsc::UnboundedReceiver;
    use yaak_mcp::YaakMcpServer;
    use yaak_models::models::{Environment, EnvironmentVariable, HttpRequestHeader, Workspace};

    struct Fixture {
        client: RunningService<RoleClient, ()>,
        query_manager: QueryManager,
        plugin_manager: Arc<PluginManager>,
        workspace_id: String,
        request_id: String,
        environments: [String; 3],
        received: UnboundedReceiver<String>,
        _dir: TempDir,
    }

    impl Fixture {
        async fn new(active_environment: Option<&str>) -> Self {
            let dir = TempDir::new().unwrap();
            let (query_manager, blob_manager, _rx) = yaak_models::init_standalone(
                dir.path().join("db.sqlite"),
                dir.path().join("blobs.sqlite"),
            )
            .unwrap();
            let (url, received) = echo_server().await;
            let (workspace_id, request_id, environments) = seed(&query_manager, &url);

            let plugin_dir = dir.path().join("plugins");
            std::fs::create_dir_all(&plugin_dir).unwrap();
            let plugin_manager = Arc::new(
                PluginManager::new(
                    plugin_dir.clone(),
                    plugin_dir,
                    PathBuf::from("node"),
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
                        "../../crates-tauri/yaak-app-client/vendored/plugin-runtime/index.cjs",
                    ),
                    &query_manager,
                    &PluginContext::new_empty(),
                    false,
                )
                .await
                .unwrap(),
            );
            let environment_id = active_environment.map(|name| match name {
                "a" => environments[1].clone(),
                other => other.to_string(),
            });
            let host = CliMcpHost {
                encryption_manager: Arc::new(EncryptionManager::new(
                    query_manager.clone(),
                    "yaak-test",
                )),
                query_manager: query_manager.clone(),
                blob_manager,
                database_config: crate::config::ResolvedDatabaseConfig {
                    backend: crate::config::ResolvedDatabaseBackend::Sqlite {
                        db_path: dir.path().join("db.sqlite"),
                        blob_path: dir.path().join("blobs.sqlite"),
                    },
                    source: crate::config::DatabaseConfigSource::DefaultSqlite,
                },
                plugin_manager: plugin_manager.clone(),
                connection_manager: Arc::new(HttpConnectionManager::new()),
                response_dir: dir.path().join("responses"),
                send_contexts: SendContexts::default(),
                environment_id,
                cookie_jar_id: None,
            };

            let (client_io, server_io) = tokio::io::duplex(64 * 1024);
            tokio::spawn(async move {
                let server = YaakMcpServer::new(host).serve(server_io).await.unwrap();
                let _ = server.waiting().await;
            });
            let client = ().serve(client_io).await.unwrap();

            Self {
                client,
                query_manager,
                plugin_manager,
                workspace_id,
                request_id,
                environments,
                received,
                _dir: dir,
            }
        }

        async fn call(&self, name: &'static str, arguments: Value) -> CallToolResult {
            let Value::Object(arguments) = arguments else {
                panic!("arguments must be an object")
            };
            self.client
                .call_tool(CallToolRequestParams::new(name).with_arguments(arguments))
                .await
                .unwrap()
        }

        async fn ok(&self, name: &'static str, arguments: Value) -> String {
            let result = self.call(name, arguments).await;
            assert_ne!(result.is_error, Some(true), "{name} failed: {}", text(&result));
            text(&result)
        }

        async fn err(&self, name: &'static str, arguments: Value) -> String {
            let result = self.call(name, arguments).await;
            assert_eq!(result.is_error, Some(true), "{name} should fail: {}", text(&result));
            text(&result)
        }

        async fn json(&self, name: &'static str, arguments: Value) -> Value {
            serde_json::from_str(&self.ok(name, arguments).await).unwrap()
        }

        async fn next_marker(&mut self) -> String {
            let request = self.received.recv().await.unwrap().to_lowercase();
            let line = request.lines().find(|l| l.starts_with("x-environment:")).unwrap();
            line["x-environment:".len()..].trim().to_string()
        }

        async fn finish(self) {
            assert!(self.received.is_empty(), "unexpected requests reached the server");
            self.client.cancel().await.unwrap();
            self.plugin_manager.terminate().await;
        }
    }

    fn text(result: &CallToolResult) -> String {
        result.content.iter().filter_map(|c| c.as_text()).map(|t| t.text.clone()).collect()
    }

    async fn echo_server() -> (String, UnboundedReceiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/echo", listener.local_addr().unwrap());
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    let mut chunk = [0u8; 1024];
                    let n = socket.read(&mut chunk).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&chunk[..n]);
                }
                tx.send(String::from_utf8(request).unwrap()).unwrap();
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .await
                    .unwrap();
            }
        });
        (url, rx)
    }

    /// A workspace with base environment "global", sub-environments "a" and
    /// "b", and a request that echoes its environment's marker in a header.
    fn seed(query_manager: &QueryManager, url: &str) -> (String, String, [String; 3]) {
        query_manager
            .with_tx(|db| {
                let source = &UpdateSource::Background;
                let workspace = db.upsert_workspace(
                    &Workspace { name: "Test".into(), ..Default::default() },
                    source,
                )?;
                let vars = |value: &str| {
                    vec![EnvironmentVariable {
                        enabled: true,
                        name: "marker".into(),
                        value: value.into(),
                        ..Default::default()
                    }]
                };
                let base = db.ensure_base_environment(&workspace.id)?;
                let base = db.upsert_environment(
                    &Environment { variables: vars("global"), ..base },
                    source,
                )?;
                let sub = |name: &str| {
                    db.upsert_environment(
                        &Environment {
                            name: name.into(),
                            workspace_id: workspace.id.clone(),
                            parent_model: "environment".into(),
                            parent_id: Some(base.id.clone()),
                            variables: vars(name),
                            ..Default::default()
                        },
                        source,
                    )
                };
                let a = sub("a")?;
                let b = sub("b")?;
                let request = db.upsert_http_request(
                    &HttpRequest {
                        workspace_id: workspace.id.clone(),
                        name: "Echo".into(),
                        url: url.to_string(),
                        method: "GET".into(),
                        headers: vec![HttpRequestHeader {
                            enabled: true,
                            name: "X-Environment".into(),
                            value: "${[ marker ]}".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    },
                    source,
                )?;
                Ok::<_, yaak_models::error::Error>((
                    workspace.id,
                    request.id,
                    [base.id, a.id, b.id],
                ))
            })
            .unwrap()
    }

    #[tokio::test]
    async fn advertises_the_plugin_tools() {
        let fx = Fixture::new(None).await;
        let tools = fx.client.list_all_tools().await.unwrap();
        let mut names = tools.iter().map(|t| t.name.to_string()).collect::<Vec<_>>();
        names.sort();
        assert_eq!(
            names,
            [
                "create_folder",
                "create_http_request",
                "create_websocket_request",
                "delete_folder",
                "delete_http_request",
                "delete_request_format",
                "delete_url_settings",
                "delete_website_collection",
                "delete_websocket_request",
                "get_database_status",
                "get_environment",
                "get_environment_id",
                "get_folder",
                "get_http_request",
                "get_request_format",
                "get_response_body",
                "get_websocket_connection",
                "get_websocket_request",
                "get_workspace_id",
                "list_environments",
                "list_folders",
                "list_http_requests",
                "list_request_formats",
                "list_url_settings",
                "list_website_collections",
                "list_websocket_requests",
                "list_workspaces",
                "resolve_collection_for_url",
                "resolve_url_settings",
                "send_http_batch",
                "send_http_request",
                "send_websocket_request",
                "show_toast",
                "update_folder",
                "update_http_request",
                "update_websocket_request",
                "upsert_request_format",
                "upsert_url_settings",
                "upsert_website_collection",
            ]
        );
        let send = tools.iter().find(|t| t.name == "send_http_request").unwrap();
        let properties = send.input_schema["properties"].as_object().unwrap();
        assert!(properties.contains_key("environmentId"), "{properties:?}");
        assert_eq!(send.input_schema["required"], json!(["id"]));
        fx.finish().await;
    }

    #[tokio::test]
    async fn send_uses_the_given_environment() {
        let mut fx = Fixture::new(Some("a")).await;
        let response = fx
            .json(
                "send_http_request",
                json!({ "id": fx.request_id, "workspaceId": fx.workspace_id, "environmentId": fx.environments[2] }),
            )
            .await;
        assert_eq!(response["status"], 200);
        assert!(response.get("bodyPath").is_none(), "{response}");
        assert_eq!(response["body"], "ok");
        assert_eq!(fx.next_marker().await, "b");
        fx.finish().await;
    }

    #[tokio::test]
    async fn send_and_get_response_body_handle_text_and_binary_responses() {
        let mut fx = Fixture::new(None).await;
        let sent = fx.json("send_http_request", json!({ "id": fx.request_id })).await;
        assert_eq!(sent["status"], 200);
        assert_eq!(sent["body"], "ok");
        assert!(sent.get("bodyPath").is_none(), "{sent}");
        assert!(sent.get("bodyBinary").is_none(), "{sent}");
        assert_eq!(fx.next_marker().await, "global");

        let response_id = sent["id"].as_str().unwrap().to_string();
        let by_req = fx.json("get_response_body", json!({ "id": fx.request_id })).await;
        assert_eq!(by_req["id"], response_id);
        assert_eq!(by_req["body"], "ok");
        assert!(by_req.get("bodyPath").is_none(), "{by_req}");

        let by_res =
            fx.json("get_response_body", json!({ "id": response_id, "includeBase64": true })).await;
        assert_eq!(by_res["body"], "ok");
        assert_eq!(by_res["bodyBase64"], "b2s=");

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bin_url = format!("http://{}/bin", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req = [0u8; 512];
            let _ = socket.read(&mut req).await;
            let mut resp = b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 4\r\nConnection: close\r\n\r\n".to_vec();
            resp.extend_from_slice(&[0xff, 0x00, 0xfe, 0x01]);
            socket.write_all(&resp).await.unwrap();
        });

        let bin_req = fx
            .json(
                "create_http_request",
                json!({ "name": "Binary", "url": bin_url, "workspaceId": fx.workspace_id }),
            )
            .await;
        let bin_req_id = bin_req["id"].as_str().unwrap().to_string();
        let bin_sent = fx.json("send_http_request", json!({ "id": bin_req_id })).await;
        assert!(bin_sent.get("body").is_none(), "{bin_sent}");
        assert_eq!(bin_sent["bodyBinary"], true);
        assert_eq!(bin_sent["bodyByteLength"], 4);

        let bin_fetched =
            fx.json("get_response_body", json!({ "id": bin_req_id, "includeBase64": true })).await;
        assert_eq!(bin_fetched["bodyBinary"], true);
        assert_eq!(bin_fetched["bodyByteLength"], 4);
        assert_eq!(bin_fetched["bodyBase64"], "/wD+AQ==");

        let other_ws = fx
            .query_manager
            .with_tx(|db| {
                db.upsert_workspace(
                    &Workspace { name: "Foreign".into(), ..Default::default() },
                    &UpdateSource::Background,
                )
            })
            .unwrap();
        let foreign_err = fx
            .err("get_response_body", json!({ "id": response_id, "workspaceId": other_ws.id }))
            .await;
        assert!(foreign_err.contains("does not belong"), "{foreign_err}");

        fx.finish().await;
    }

    #[tokio::test]
    async fn send_without_an_environment_uses_the_active_one() {
        let mut fx = Fixture::new(Some("a")).await;
        fx.ok("send_http_request", json!({ "id": fx.request_id })).await;
        assert_eq!(fx.next_marker().await, "a");
        fx.finish().await;

        let mut fx = Fixture::new(None).await;
        fx.ok("send_http_request", json!({ "id": fx.request_id })).await;
        assert_eq!(fx.next_marker().await, "global");
        fx.finish().await;
    }

    #[tokio::test]
    async fn send_does_not_send_a_missing_request() {
        let fx = Fixture::new(None).await;
        let error = fx.err("send_http_request", json!({ "id": "rq_missing" })).await;
        assert_eq!(error, "HTTP request with ID rq_missing not found");
        fx.finish().await;
    }

    #[tokio::test]
    async fn send_returns_host_environment_errors() {
        let fx = Fixture::new(None).await;
        let expected = fx
            .query_manager
            .connect()
            .get_environment_for_workspace(&fx.workspace_id, "ev_missing")
            .unwrap_err()
            .to_string();
        let error = fx
            .err("send_http_request", json!({ "id": fx.request_id, "environmentId": "ev_missing" }))
            .await;
        assert_eq!(error, expected);
        fx.finish().await;
    }

    #[tokio::test]
    async fn concurrent_sends_keep_their_environments() {
        let mut fx = Fixture::new(None).await;
        let (a, b) = (fx.environments[1].clone(), fx.environments[2].clone());
        tokio::join!(
            fx.ok("send_http_request", json!({ "id": fx.request_id, "environmentId": a })),
            fx.ok("send_http_request", json!({ "id": fx.request_id, "environmentId": b })),
        );
        let mut markers = vec![fx.next_marker().await, fx.next_marker().await];
        markers.sort();
        assert_eq!(markers, ["a", "b"]);
        let responses =
            fx.query_manager.connect().list_http_responses_for_request(&fx.request_id, None);
        assert_eq!(responses.unwrap().len(), 2);
        fx.finish().await;
    }

    #[tokio::test]
    async fn workspace_and_environment_tools() {
        let fx = Fixture::new(Some("a")).await;
        assert_eq!(
            fx.json("list_workspaces", json!({})).await,
            json!([{ "id": fx.workspace_id, "name": "Test" }])
        );
        assert_eq!(fx.ok("get_workspace_id", json!({})).await, fx.workspace_id);
        assert_eq!(fx.ok("get_environment_id", json!({})).await, fx.environments[1]);

        let error = fx.err("list_http_requests", json!({ "workspaceId": "wk_missing" })).await;
        assert!(error.starts_with("Workspace with ID \"wk_missing\" not found."), "{error}");

        fx.query_manager
            .with_tx(|db| {
                db.upsert_workspace(
                    &Workspace { name: "Other".into(), ..Default::default() },
                    &UpdateSource::Background,
                )
            })
            .unwrap();
        let error = fx.err("get_workspace_id", json!({})).await;
        assert!(error.starts_with("Multiple workspaces are open."), "{error}");
        let error = fx.err("list_http_requests", json!({})).await;
        assert!(error.contains(&format!("Test (ID: {})", fx.workspace_id)), "{error}");
        let requests =
            fx.json("list_http_requests", json!({ "workspaceId": fx.workspace_id })).await;
        assert_eq!(requests.as_array().unwrap().len(), 1);
        fx.finish().await;

        let fx = Fixture::new(None).await;
        assert_eq!(fx.ok("get_environment_id", json!({})).await, "No environment selected");
        fx.finish().await;
    }

    #[tokio::test]
    async fn environment_discovery_tools() {
        let fx = Fixture::new(None).await;
        // Seed a folder-scoped environment (must be excluded from list_environments / rejected by get_environment)
        // and an encrypted variable on environment "a"
        let (folder_env_id, foreign_env_id) = fx
            .query_manager
            .with_tx(|db| {
                let source = &UpdateSource::Background;
                let folder = db.upsert_folder(
                    &Folder {
                        workspace_id: fx.workspace_id.clone(),
                        name: "Scoped".into(),
                        ..Default::default()
                    },
                    source,
                )?;
                let folder_env = db.upsert_environment(
                    &Environment {
                        workspace_id: fx.workspace_id.clone(),
                        name: "Folder Env".into(),
                        parent_model: "folder".into(),
                        parent_id: Some(folder.id.clone()),
                        ..Default::default()
                    },
                    source,
                )?;
                let mut env_a = db.get_environment(&fx.environments[1])?;
                env_a.variables.push(EnvironmentVariable {
                    enabled: true,
                    name: "api_secret".into(),
                    value: "YENC_abc123cipher".into(),
                    ..Default::default()
                });
                db.upsert_environment(&env_a, source)?;

                let other_ws = db.upsert_workspace(
                    &Workspace { name: "Foreign".into(), ..Default::default() },
                    source,
                )?;
                let foreign_env = db.ensure_base_environment(&other_ws.id)?;
                Ok::<_, yaak_models::error::Error>((folder_env.id, foreign_env.id))
            })
            .unwrap();

        let listed = fx.json("list_environments", json!({ "workspaceId": fx.workspace_id })).await;
        let envs = listed.as_array().unwrap();
        assert_eq!(envs.len(), 3, "{listed}");
        assert_eq!(envs[0]["id"], fx.environments[0]);
        assert_eq!(envs[0]["isBase"], true);
        assert_eq!(envs[0]["variableNames"], json!(["marker"]));
        assert!(envs.iter().all(|e| e["id"] != folder_env_id), "{listed}");
        assert_eq!(envs[1]["name"], "a");
        assert_eq!(envs[1]["variableNames"], json!(["marker", "api_secret"]));
        assert_eq!(envs[2]["name"], "b");

        let env_a = fx
            .json(
                "get_environment",
                json!({ "workspaceId": fx.workspace_id, "id": fx.environments[1] }),
            )
            .await;
        assert_eq!(env_a["id"], fx.environments[1]);
        assert_eq!(env_a["variables"][0]["name"], "marker");
        assert_eq!(env_a["variables"][0]["value"], "a");
        assert_eq!(env_a["variables"][1]["name"], "api_secret");
        assert_eq!(env_a["variables"][1]["value"], "[ENCRYPTED]");

        let folder_err = fx
            .err("get_environment", json!({ "workspaceId": fx.workspace_id, "id": folder_env_id }))
            .await;
        assert!(folder_err.contains("not a workspace environment"), "{folder_err}");

        let foreign_err = fx
            .err("get_environment", json!({ "workspaceId": fx.workspace_id, "id": foreign_env_id }))
            .await;
        assert!(foreign_err.contains("does not belong to workspace"), "{foreign_err}");

        fx.finish().await;
    }

    #[tokio::test]
    async fn http_request_tools() {
        let fx = Fixture::new(None).await;
        let created = fx
            .json(
                "create_http_request",
                json!({
                    "name": "Created",
                    "url": "https://example.com/items",
                    "headers": [{ "name": "Accept", "value": "application/json" }],
                    "bodyType": "application/json",
                    "body": { "text": "{}" },
                }),
            )
            .await;
        let id = created["id"].as_str().unwrap().to_string();
        assert!(id.starts_with("rq_"), "{created}");
        assert_eq!(created["workspaceId"], fx.workspace_id);
        assert_eq!(created["method"], "GET");
        assert_eq!(created["headers"][0]["enabled"], true);
        assert_eq!(fx.json("get_http_request", json!({ "id": id })).await, created);

        let updated = fx
            .json(
                "update_http_request",
                json!({ "id": id, "url": "https://example.com/v2", "method": "POST" }),
            )
            .await;
        assert_eq!(updated["id"], id);
        assert_eq!(updated["url"], "https://example.com/v2");
        assert_eq!(updated["method"], "POST");
        assert_eq!(updated["name"], "Created");
        assert_eq!(updated["body"], json!({ "text": "{}" }));

        let error = fx.err("update_http_request", json!({ "id": "rq_missing", "name": "x" })).await;
        assert_eq!(error, "HTTP request with ID rq_missing not found");

        let listed = fx.json("list_http_requests", json!({})).await;
        assert_eq!(listed.as_array().unwrap().len(), 2);

        assert_eq!(
            fx.ok("delete_http_request", json!({ "id": id })).await,
            format!("Deleted: Created ({id})")
        );
        assert_eq!(
            fx.err("get_http_request", json!({ "id": id })).await,
            format!("HTTP request with ID {id} not found")
        );
        fx.finish().await;
    }

    /// QA sweep bug 6: `get_http_request` with a `wr_` ID or `rq_bogus` answered `"null"`
    /// with `isError: false`, and `delete_http_request` on a `wr_` ID failed obscurely.
    #[tokio::test]
    async fn http_request_tools_reject_unknown_and_non_http_ids() {
        let fx = Fixture::new(None).await;
        let websocket = fx
            .query_manager
            .with_tx(|db| {
                db.upsert_websocket_request(
                    &yaak_models::models::WebsocketRequest {
                        workspace_id: fx.workspace_id.clone(),
                        name: "Socket".into(),
                        ..Default::default()
                    },
                    &UpdateSource::Background,
                )
            })
            .unwrap();

        assert_eq!(
            fx.err("get_http_request", json!({ "id": "rq_bogus" })).await,
            "HTTP request with ID rq_bogus not found"
        );
        let expected = format!(
            "{} is a WebSocket request, and these tools only work with HTTP requests. Use the `*_websocket_request` tools for WebSocket requests or the Yaak app for gRPC.",
            websocket.id
        );
        assert_eq!(fx.err("get_http_request", json!({ "id": websocket.id })).await, expected);
        assert_eq!(fx.err("delete_http_request", json!({ "id": websocket.id })).await, expected);
        assert!(fx.query_manager.connect().get_websocket_request(&websocket.id).is_ok());
        fx.finish().await;
    }

    #[tokio::test]
    async fn folder_tools() {
        let fx = Fixture::new(None).await;
        let parent = fx.json("create_folder", json!({ "name": "Parent" })).await;
        let parent_id = parent["id"].as_str().unwrap().to_string();
        assert!(parent_id.starts_with("fl_"), "{parent}");
        let child = fx
            .json(
                "create_folder",
                json!({
                    "name": "Child",
                    "folderId": parent_id,
                    "sortPriority": 2.5,
                    "authenticationType": "bearer",
                    "authentication": { "token": "abc" },
                }),
            )
            .await;
        let child_id = child["id"].as_str().unwrap().to_string();
        assert_eq!(child["folderId"], parent_id);
        assert_eq!(child["authentication"]["token"], "abc");
        assert_eq!(fx.json("get_folder", json!({ "id": child_id })).await, child);
        assert_eq!(fx.json("list_folders", json!({})).await.as_array().unwrap().len(), 2);

        let updated =
            fx.json("update_folder", json!({ "id": child_id, "description": "Nested" })).await;
        assert_eq!(updated["description"], "Nested");
        assert_eq!(updated["name"], "Child");
        assert_eq!(updated["folderId"], parent_id);

        let error = fx.err("update_folder", json!({ "id": "fl_missing" })).await;
        assert_eq!(error, "Folder with ID fl_missing not found");

        assert_eq!(
            fx.ok("delete_folder", json!({ "id": child_id })).await,
            format!("Deleted: Child ({child_id})")
        );
        assert_eq!(fx.json("get_folder", json!({ "id": child_id })).await, Value::Null);
        fx.finish().await;
    }

    #[tokio::test]
    async fn show_toast_reports_the_message() {
        let fx = Fixture::new(None).await;
        assert_eq!(
            fx.ok("show_toast", json!({ "message": "Hello", "icon": "info", "color": "success" }))
                .await,
            "✓ Toast shown: \"Hello\""
        );
        fx.finish().await;
    }

    #[tokio::test]
    async fn send_http_batch_folder_fail_fast_parallel_and_validation() {
        let fx = Fixture::new(Some("a")).await;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(tokio::sync::Mutex::new(Vec::<(String, String)>::new()));
        let hits_bg = hits.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let hits_req = hits_bg.clone();
                tokio::spawn(async move {
                    let mut req = Vec::new();
                    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                        let mut chunk = [0u8; 1024];
                        let Ok(n) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        req.extend_from_slice(&chunk[..n]);
                    }
                    let req_str = String::from_utf8_lossy(&req).to_string();
                    let path = req_str
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    let env_hdr = req_str
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("x-environment:"))
                        .map(|l| l.split_once(':').unwrap().1.trim().to_string())
                        .unwrap_or_default();
                    hits_req.lock().await.push((path.clone(), env_hdr));
                    let (status_line, body) = if path == "/fail" {
                        ("HTTP/1.1 500 Internal Server Error", "boom")
                    } else {
                        ("HTTP/1.1 200 OK", "ok")
                    };
                    let resp = format!(
                        "{status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        let (parent_id, rq1_id, rq2_id, rq3_id, foreign_rq_id, ws_id) = fx
            .query_manager
            .with_tx(|db| {
                let source = &UpdateSource::Background;
                let parent = db.upsert_folder(
                    &Folder {
                        workspace_id: fx.workspace_id.clone(),
                        name: "Parent".into(),
                        ..Default::default()
                    },
                    source,
                )?;
                let child = db.upsert_folder(
                    &Folder {
                        workspace_id: fx.workspace_id.clone(),
                        name: "Child".into(),
                        folder_id: Some(parent.id.clone()),
                        ..Default::default()
                    },
                    source,
                )?;
                let mk_req = |name: &str, folder_id: &str, path: &str, sort: f64| HttpRequest {
                    workspace_id: fx.workspace_id.clone(),
                    folder_id: Some(folder_id.to_string()),
                    name: name.into(),
                    method: "GET".into(),
                    url: format!("{base_url}{path}"),
                    sort_priority: sort,
                    headers: vec![HttpRequestHeader {
                        enabled: true,
                        name: "X-Environment".into(),
                        value: "${[ marker ]}".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                // Intentionally insert rq3 before rq2/rq1 so sort_priority determines order.
                let r3 =
                    db.upsert_http_request(&mk_req("Step 3", &child.id, "/step3", 20.0), source)?;
                let r1 =
                    db.upsert_http_request(&mk_req("Step 1", &parent.id, "/step1", -10.0), source)?;
                let r2 =
                    db.upsert_http_request(&mk_req("Step 2", &child.id, "/fail", 5.0), source)?;

                let foreign_ws = db.upsert_workspace(
                    &Workspace { name: "Foreign".into(), ..Default::default() },
                    source,
                )?;
                let foreign_rq = db.upsert_http_request(
                    &HttpRequest {
                        workspace_id: foreign_ws.id,
                        name: "Foreign".into(),
                        url: format!("{base_url}/foreign"),
                        ..Default::default()
                    },
                    source,
                )?;
                let ws_req = db.upsert_websocket_request(
                    &yaak_models::models::WebsocketRequest {
                        workspace_id: fx.workspace_id.clone(),
                        name: "WS".into(),
                        ..Default::default()
                    },
                    source,
                )?;
                Ok::<_, yaak_models::error::Error>((
                    parent.id,
                    r1.id,
                    r2.id,
                    r3.id,
                    foreign_rq.id,
                    ws_req.id,
                ))
            })
            .unwrap();

        // 1. Recursive folder batch without failFast, overriding environment to "b"
        let res = fx
            .json(
                "send_http_batch",
                json!({
                    "workspaceId": fx.workspace_id,
                    "folderId": parent_id,
                    "environmentId": fx.environments[2],
                }),
            )
            .await;
        assert_eq!(res["total"], 3);
        assert_eq!(res["succeeded"], 2);
        assert_eq!(res["failed"], 1);
        assert_eq!(res["stoppedEarly"], false);
        assert_eq!(res["results"][0]["requestId"], rq1_id);
        assert_eq!(res["results"][0]["ok"], true);
        assert_eq!(res["results"][0]["response"]["body"], "ok");
        assert_eq!(res["results"][1]["requestId"], rq2_id);
        assert_eq!(res["results"][1]["ok"], false);
        assert_eq!(res["results"][1]["response"]["status"], 500);
        assert_eq!(res["results"][1]["response"]["body"], "boom");
        assert_eq!(res["results"][2]["requestId"], rq3_id);
        assert_eq!(res["results"][2]["ok"], true);
        {
            let recorded = hits.lock().await;
            assert_eq!(
                *recorded,
                vec![
                    ("/step1".to_string(), "b".to_string()),
                    ("/fail".to_string(), "b".to_string()),
                    ("/step3".to_string(), "b".to_string()),
                ]
            );
        }
        hits.lock().await.clear();

        // 2. Sequential failFast stops right after /fail without invoking /step3
        let ff = fx
            .json(
                "send_http_batch",
                json!({
                    "workspaceId": fx.workspace_id,
                    "folderId": parent_id,
                    "failFast": true,
                }),
            )
            .await;
        assert_eq!(ff["total"], 3);
        assert_eq!(ff["succeeded"], 1);
        assert_eq!(ff["failed"], 1);
        assert_eq!(ff["stoppedEarly"], true);
        assert_eq!(ff["results"].as_array().unwrap().len(), 2);
        {
            let recorded = hits.lock().await;
            assert_eq!(
                *recorded,
                vec![
                    ("/step1".to_string(), "a".to_string()),
                    ("/fail".to_string(), "a".to_string()),
                ]
            );
        }
        hits.lock().await.clear();

        // 3. Parallel explicit requestIds
        let par = fx
            .json(
                "send_http_batch",
                json!({
                    "workspaceId": fx.workspace_id,
                    "requestIds": [rq1_id, rq3_id],
                    "parallel": true,
                }),
            )
            .await;
        assert_eq!(par["total"], 2);
        assert_eq!(par["succeeded"], 2);
        assert_eq!(par["failed"], 0);
        assert_eq!(par["stoppedEarly"], false);
        assert_eq!(par["results"][0]["requestId"], rq1_id);
        assert_eq!(par["results"][1]["requestId"], rq3_id);
        assert_eq!(hits.lock().await.len(), 2);
        hits.lock().await.clear();

        // 4. Validation errors must fail before sending anything
        let both_err = fx
            .err(
                "send_http_batch",
                json!({
                    "workspaceId": fx.workspace_id,
                    "folderId": parent_id,
                    "requestIds": [rq1_id],
                }),
            )
            .await;
        assert!(both_err.contains("mutually exclusive"), "{both_err}");

        let empty_err = fx
            .err("send_http_batch", json!({ "workspaceId": fx.workspace_id, "requestIds": [] }))
            .await;
        assert!(empty_err.contains("empty"), "{empty_err}");

        let foreign_err = fx
            .err(
                "send_http_batch",
                json!({ "workspaceId": fx.workspace_id, "requestIds": [foreign_rq_id] }),
            )
            .await;
        assert!(foreign_err.contains("does not belong"), "{foreign_err}");

        let ws_err = fx
            .err(
                "send_http_batch",
                json!({ "workspaceId": fx.workspace_id, "requestIds": [ws_id] }),
            )
            .await;
        assert!(ws_err.contains("WebSocket request"), "{ws_err}");
        assert!(hits.lock().await.is_empty());

        fx.finish().await;
    }

    #[tokio::test]
    async fn websocket_crud_send_and_history() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;

        let fx = Fixture::new(Some("a")).await;
        let seen_headers = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
        let seen_pongs = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_url = format!("ws://{}/socket", listener.local_addr().unwrap());
        {
            let seen_headers = seen_headers.clone();
            let seen_pongs = seen_pongs.clone();
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let seen_headers = seen_headers.clone();
                    let seen_pongs = seen_pongs.clone();
                    tokio::spawn(async move {
                        let mut captured_env = String::new();
                        let ws = tokio_tungstenite::accept_hdr_async(
                            stream,
                            |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                             resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                                if let Some(val) = req.headers().get("x-environment") {
                                    captured_env = val.to_str().unwrap_or_default().to_string();
                                }
                                Ok(resp)
                            },
                        )
                        .await
                        .unwrap();
                        seen_headers.lock().await.push(captured_env.clone());

                        let (mut write, mut read) = ws.split();
                        // Send a Ping right away; client must auto-Pong and NOT count it as a data message.
                        write.send(Message::Ping(b"hb".to_vec().into())).await.unwrap();
                        while let Some(Ok(msg)) = read.next().await {
                            match msg {
                                Message::Pong(_) => {
                                    seen_pongs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                }
                                Message::Text(txt) => {
                                    let reply = format!("echo:{captured_env}:{txt}");
                                    write.send(Message::Text(reply.into())).await.unwrap();
                                }
                                Message::Binary(bin) => {
                                    write.send(Message::Binary(bin)).await.unwrap();
                                }
                                Message::Close(_) => break,
                                _ => {}
                            }
                        }
                    });
                }
            });
        }

        // 1. Create + validateCertificates + List + Get + Update
        let created = fx
            .json(
                "create_websocket_request",
                json!({
                    "workspaceId": fx.workspace_id,
                    "name": "Echo WS",
                    "url": ws_url,
                    "message": "hello ${[ marker ]}",
                    "headers": [{ "name": "X-Environment", "value": "${[ marker ]}", "enabled": true }],
                    "validateCertificates": false,
                }),
            )
            .await;
        let wr_id = created["id"].as_str().unwrap().to_string();
        assert!(wr_id.starts_with("wr_"), "{created}");
        assert_eq!(created["settingValidateCertificates"]["enabled"], true);
        assert_eq!(created["settingValidateCertificates"]["value"], false);

        let listed =
            fx.json("list_websocket_requests", json!({ "workspaceId": fx.workspace_id })).await;
        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["id"], wr_id);

        let got = fx.json("get_websocket_request", json!({ "id": wr_id })).await;
        assert_eq!(got["name"], "Echo WS");

        let updated =
            fx.json("update_websocket_request", json!({ "id": wr_id, "name": "Echo WS v2" })).await;
        assert_eq!(updated["name"], "Echo WS v2");

        // Guardrails: HTTP tools reject wr_, WebSocket tools reject rq_
        let http_err = fx.err("send_http_request", json!({ "id": wr_id })).await;
        assert!(http_err.contains("WebSocket"), "{http_err}");
        let ws_type_err = fx.err("get_websocket_request", json!({ "id": fx.request_id })).await;
        assert!(ws_type_err.contains("HTTP request"), "{ws_type_err}");

        // 2. Send using saved message + active env ("a")
        let s1 = fx
            .json("send_websocket_request", json!({ "id": wr_id, "receiveTimeoutMs": 2000 }))
            .await;
        assert_eq!(s1["status"], 101, "{s1}");
        assert_eq!(s1["state"], "closed", "{s1}");
        let events1 = s1["events"].as_array().unwrap();
        let inbound1: Vec<&Value> = events1
            .iter()
            .filter(|e| e["direction"] == "inbound" && e["messageType"] == "text")
            .collect();
        assert_eq!(inbound1.len(), 1, "{s1}");
        assert_eq!(inbound1[0]["text"], "echo:a:hello a");
        assert!(seen_pongs.load(std::sync::atomic::Ordering::SeqCst) >= 1);

        // 3. Send explicit messages list + override environment ("b") + maxMessages cap
        let s2 = fx
            .json(
                "send_websocket_request",
                json!({
                    "id": wr_id,
                    "environmentId": fx.environments[2],
                    "messages": ["one-${[ marker ]}", "two-${[ marker ]}"],
                    "maxMessages": 2,
                    "receiveTimeoutMs": 2000,
                    "includeBase64": true,
                }),
            )
            .await;
        assert_eq!(s2["status"], 101, "{s2}");
        let wc2_id = s2["id"].as_str().unwrap().to_string();
        let inbound2: Vec<&str> = s2["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["direction"] == "inbound" && e["messageType"] == "text")
            .filter_map(|e| e["text"].as_str())
            .collect();
        assert_eq!(inbound2, vec!["echo:b:one-b", "echo:b:two-b"]);
        assert!(s2["events"].as_array().unwrap().iter().any(|e| e["messageBase64"].is_string()));

        // Verify handshake headers saw both "a" and "b"
        assert_eq!(*seen_headers.lock().await, vec!["a".to_string(), "b".to_string()]);

        // 4. get_websocket_connection works by both wr_ (latest) and wc_
        let by_wr = fx.json("get_websocket_connection", json!({ "id": wr_id })).await;
        assert_eq!(by_wr["id"], wc2_id);
        let by_wc = fx.json("get_websocket_connection", json!({ "id": wc2_id })).await;
        assert_eq!(
            by_wc["events"].as_array().unwrap().len(),
            s2["events"].as_array().unwrap().len()
        );

        // 5. Delete cleans up
        let del = fx.ok("delete_websocket_request", json!({ "id": wr_id })).await;
        assert!(del.contains(&wr_id), "{del}");
        let empty =
            fx.json("list_websocket_requests", json!({ "workspaceId": fx.workspace_id })).await;
        assert_eq!(empty.as_array().unwrap().len(), 0);

        fx.finish().await;
    }

    #[tokio::test]
    async fn database_catalog_url_settings_and_formats_end_to_end() {
        let mut fx = Fixture::new(None).await;

        let tools = fx.client.list_all_tools().await.unwrap();
        assert_eq!(tools.len(), 39, "expected 39 MCP tools");

        // Database status reflects seeded counts
        let status = fx.json("get_database_status", json!({})).await;
        assert_eq!(status["backend"], "sqlite");
        assert_eq!(status["counts"]["workspaces"], 1);
        assert_eq!(status["counts"]["httpRequests"], 1);

        // Extract echo URL from seeded request
        let seeded_req = fx.json("get_http_request", json!({ "id": fx.request_id })).await;
        let url = seeded_req["url"].as_str().unwrap().to_string();
        let origin = url.strip_suffix("/echo").unwrap().to_string();
        let host = origin.strip_prefix("http://").unwrap().to_string();

        // Upsert website collection binding default environment "a" for this host
        let col = fx
            .json(
                "upsert_website_collection",
                json!({
                    "workspaceId": fx.workspace_id,
                    "domainPattern": host,
                    "baseUrl": origin,
                    "siteName": "Echo Local",
                    "defaultEnvironmentId": fx.environments[1],
                }),
            )
            .await;
        let ws_col_id = col["id"].as_str().unwrap().to_string();
        assert!(ws_col_id.starts_with("ws_"), "{col}");

        // Upsert URL setting adding shared header without overriding request auth
        let rule = fx
            .json(
                "upsert_url_settings",
                json!({
                    "workspaceId": fx.workspace_id,
                    "urlPattern": format!("{origin}/*"),
                    "headers": [{ "name": "X-Url-Rule", "value": "applied-${[ marker ]}", "enabled": true }],
                }),
            )
            .await;
        let us_id = rule["id"].as_str().unwrap().to_string();
        assert!(us_id.starts_with("us_"), "{rule}");

        // Upsert request format for this endpoint
        let fmt = fx
            .json(
                "upsert_request_format",
                json!({
                    "workspaceId": fx.workspace_id,
                    "requestId": fx.request_id,
                    "method": "GET",
                    "urlTemplate": url,
                    "summary": "Echo endpoint",
                }),
            )
            .await;
        let rf_id = fmt["id"].as_str().unwrap().to_string();
        assert!(rf_id.starts_with("rf_"), "{fmt}");

        // Resolve collection & URL settings for URL
        let resolved_col =
            fx.json("resolve_collection_for_url", json!({ "url": url, "method": "GET" })).await;
        assert_eq!(resolved_col["collections"].as_array().unwrap().len(), 1);
        assert_eq!(resolved_col["collections"][0]["collection"]["siteName"], "Echo Local");
        assert_eq!(resolved_col["collections"][0]["matchingFormats"].as_array().unwrap().len(), 1);

        let got_fmt = fx.json("get_request_format", json!({ "id": fx.request_id })).await;
        assert_eq!(got_fmt[0]["id"], rf_id);

        // Send HTTP request with NO active/explicit environment: must inherit env "a" from
        // website_collections + X-Url-Rule header from url_settings!
        let _sent = fx.json("send_http_request", json!({ "id": fx.request_id })).await;
        let raw_http = fx.received.recv().await.unwrap().to_lowercase();
        assert!(raw_http.contains("x-environment: a"), "expected default env 'a': {raw_http}");
        assert!(
            raw_http.contains("x-url-rule: applied-a"),
            "expected inherited X-Url-Rule header: {raw_http}"
        );

        // Clean up catalog items via delete tools
        fx.ok("delete_request_format", json!({ "id": rf_id })).await;
        fx.ok("delete_url_settings", json!({ "id": us_id })).await;
        fx.ok("delete_website_collection", json!({ "id": ws_col_id })).await;

        fx.finish().await;
    }
}
