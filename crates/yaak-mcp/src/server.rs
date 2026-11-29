use crate::params::*;
use crate::{
    HostResult, McpHost, SentHttpResponse, WebsocketSendParams, WebsocketSession, WorkspaceInfo,
};
use base64::Engine as _;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use yaak_models::models::{
    Folder, HttpRequest, RequestFormat, UrlSetting, WebsiteCollection, WebsocketEventType,
    WebsocketRequest,
};
use yaak_plugins::events::{Color, Icon, ShowToastRequest};

type ToolResult = Result<String, String>;

pub struct YaakMcpServer<H: McpHost> {
    host: Arc<H>,
    tool_router: ToolRouter<Self>,
}

impl<H: McpHost> Clone for YaakMcpServer<H> {
    fn clone(&self) -> Self {
        Self { host: self.host.clone(), tool_router: self.tool_router.clone() }
    }
}

impl<H: McpHost> YaakMcpServer<H> {
    pub fn new(host: H) -> Self {
        Self::from_arc(Arc::new(host))
    }

    pub fn from_arc(host: Arc<H>) -> Self {
        Self { host, tool_router: Self::tool_router() }
    }

    fn resolve_workspace(&self, workspace_id: Option<&str>) -> HostResult<WorkspaceInfo> {
        let workspaces = self.host.list_workspaces()?;

        let Some(workspace_id) = workspace_id else {
            if workspaces.len() > 1 {
                let list = workspaces
                    .iter()
                    .enumerate()
                    .map(|(i, w)| format!("{}. {} (ID: {})", i + 1, w.name, w.id))
                    .collect::<Vec<_>>()
                    .join("\n");
                return Err(format!(
                    "Multiple workspaces are open. Please specify which workspace to use.\n\n\
                     Currently open workspaces:\n{list}\n\n\
                     You can use the list_workspaces tool to get workspace IDs, then use other tools \
                     with the workspace context. For example, ask the user which workspace they want \
                     to work with by presenting them with the numbered list above."
                ));
            }
            return workspaces.into_iter().next().ok_or_else(|| "No workspace is open".to_string());
        };

        if let Some(workspace) = workspaces.iter().find(|w| w.id == workspace_id) {
            return Ok(workspace.clone());
        }
        let list =
            workspaces.iter().map(|w| format!("- {} (ID: {})", w.name, w.id)).collect::<Vec<_>>();
        Err(format!(
            "Workspace with ID \"{workspace_id}\" not found.\n\nAvailable workspaces:\n{}",
            list.join("\n")
        ))
    }

    /// The HTTP request `id` names, or an error that says why there is none. These tools
    /// handle HTTP requests only, so a gRPC or WebSocket ID is named as such.
    fn require_http_request(&self, id: &str) -> HostResult<HttpRequest> {
        if let Some(request) = self.host.get_http_request(id)? {
            return Ok(request);
        }
        let other_type = if id.starts_with("gr_") {
            Some("a gRPC request")
        } else if id.starts_with("wr_") {
            Some("a WebSocket request")
        } else {
            None
        };
        Err(match other_type {
            Some(kind) => format!(
                "{id} is {kind}, and these tools only work with HTTP requests. Use the `*_websocket_request` tools for WebSocket requests or the Yaak app for gRPC."
            ),
            None => format!("HTTP request with ID {id} not found"),
        })
    }

    fn require_websocket_request(&self, id: &str) -> HostResult<WebsocketRequest> {
        if let Some(request) = self.host.get_websocket_request(id)? {
            return Ok(request);
        }
        let other_type = if id.starts_with("rq_") {
            Some("an HTTP request")
        } else if id.starts_with("gr_") {
            Some("a gRPC request")
        } else {
            None
        };
        Err(match other_type {
            Some(kind) => {
                format!("{id} is {kind}, and these tools only work with WebSocket requests.")
            }
            None => format!("WebSocket request with ID {id} not found"),
        })
    }

    fn find_folder(&self, workspace_id: &str, id: &str) -> HostResult<Option<Folder>> {
        Ok(self.host.list_folders(workspace_id)?.into_iter().find(|f| f.id == id))
    }

    async fn execute_batch_item(
        &self,
        workspace_id: &str,
        request: HttpRequest,
        environment_id: Option<String>,
    ) -> (bool, Value) {
        let req_id = request.id.clone();
        let req_name = request.name.clone();
        match self.host.send_http_request(workspace_id, request, environment_id).await {
            Ok(sent) => {
                let ok =
                    sent.response.error.is_none() && (100..400).contains(&sent.response.status);
                match sent_response_to_value(sent, false) {
                    Ok(response) => (
                        ok,
                        json!({ "requestId": req_id, "name": req_name, "ok": ok, "response": response }),
                    ),
                    Err(error) => (
                        false,
                        json!({ "requestId": req_id, "name": req_name, "ok": false, "error": error }),
                    ),
                }
            }
            Err(error) => (
                false,
                json!({ "requestId": req_id, "name": req_name, "ok": false, "error": error }),
            ),
        }
    }
}

#[tool_router]
impl<H: McpHost> YaakMcpServer<H> {
    #[tool(
        name = "list_workspaces",
        title = "List Workspaces",
        description = "List all open workspaces in Yaak"
    )]
    async fn list_workspaces(&self) -> ToolResult {
        to_json(&self.host.list_workspaces()?)
    }

    #[tool(
        name = "get_workspace_id",
        title = "Get Workspace ID",
        description = "Get the current workspace ID"
    )]
    async fn get_workspace_id(&self) -> ToolResult {
        Ok(self.resolve_workspace(None)?.id)
    }

    #[tool(
        name = "get_environment_id",
        title = "Get Environment ID",
        description = "Get the current environment ID"
    )]
    async fn get_environment_id(&self) -> ToolResult {
        let workspace = self.resolve_workspace(None)?;
        Ok(self
            .host
            .active_environment_id(&workspace.id)?
            .unwrap_or_else(|| "No environment selected".to_string()))
    }

    #[tool(
        name = "list_environments",
        title = "List Environments",
        description = "List all workspace environments (base and sub-environments) with variable names"
    )]
    async fn list_environments(&self, Parameters(p): Parameters<WorkspaceParams>) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        to_json(&self.host.list_environments(&workspace.id)?)
    }

    #[tool(
        name = "get_environment",
        title = "Get Environment",
        description = "Get details and variables for an environment by ID (encrypted values are redacted)"
    )]
    async fn get_environment(&self, Parameters(p): Parameters<GetEnvironmentParams>) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let mut env = self.host.get_environment(&workspace.id, &p.id)?;
        for var in &mut env.variables {
            if var.value.starts_with("YENC_") {
                var.value = "[ENCRYPTED]".to_string();
            }
        }
        to_json(&env)
    }

    #[tool(
        name = "list_http_requests",
        title = "List HTTP Requests",
        description = "List all HTTP requests in a workspace"
    )]
    async fn list_http_requests(&self, Parameters(p): Parameters<WorkspaceParams>) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        to_json(&self.host.list_http_requests(&workspace.id)?)
    }

    #[tool(
        name = "get_http_request",
        title = "Get HTTP Request",
        description = "Get details of a specific HTTP request by ID"
    )]
    async fn get_http_request(
        &self,
        Parameters(p): Parameters<GetHttpRequestParams>,
    ) -> ToolResult {
        self.resolve_workspace(p.workspace_id.as_deref())?;
        to_json(&self.require_http_request(&p.id)?)
    }

    #[tool(
        name = "send_http_request",
        title = "Send HTTP Request",
        description = "Send an HTTP request and get the response"
    )]
    async fn send_http_request(
        &self,
        Parameters(p): Parameters<SendHttpRequestParams>,
    ) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let request = self.require_http_request(&p.id)?;
        let sent = self.host.send_http_request(&workspace.id, request, p.environment_id).await?;
        format_sent_response(sent, false)
    }

    #[tool(
        name = "get_response_body",
        title = "Get Response Body",
        description = "Get the latest stored HTTP response metadata and body for a request ID or response ID"
    )]
    async fn get_response_body(
        &self,
        Parameters(p): Parameters<GetResponseBodyParams>,
    ) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let sent = self.host.get_http_response(&workspace.id, &p.id)?;
        format_sent_response(sent, p.include_base64.unwrap_or(false))
    }

    #[tool(
        name = "send_http_batch",
        title = "Send HTTP Batch",
        description = "Send all HTTP requests in a folder, workspace, or explicit request ID list sequentially or in parallel"
    )]
    async fn send_http_batch(&self, Parameters(p): Parameters<SendHttpBatchParams>) -> ToolResult {
        if p.folder_id.is_some() && p.request_ids.is_some() {
            return Err("folderId and requestIds are mutually exclusive".to_string());
        }
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let requests = if let Some(ids) = p.request_ids {
            if ids.is_empty() {
                return Err("requestIds cannot be empty".to_string());
            }
            let mut list = Vec::with_capacity(ids.len());
            for id in ids {
                let req = self.require_http_request(&id)?;
                if req.workspace_id != workspace.id {
                    return Err(format!(
                        "HTTP request {id} does not belong to workspace {}",
                        workspace.id
                    ));
                }
                list.push(req);
            }
            list
        } else if let Some(folder_id) = p.folder_id {
            self.host.list_folder_http_requests_recursive(&workspace.id, &folder_id)?
        } else {
            let mut list = self.host.list_http_requests(&workspace.id)?;
            list.sort_by(|a, b| {
                a.sort_priority.total_cmp(&b.sort_priority).then_with(|| a.id.cmp(&b.id))
            });
            list
        };

        let total = requests.len();
        let parallel = p.parallel.unwrap_or(false);
        let fail_fast = p.fail_fast.unwrap_or(false);
        let mut stopped_early = false;
        let outcomes: Vec<(bool, Value)> =
            if parallel {
                futures::future::join_all(requests.into_iter().map(|req| {
                    self.execute_batch_item(&workspace.id, req, p.environment_id.clone())
                }))
                .await
            } else {
                let mut acc = Vec::with_capacity(total);
                for req in requests {
                    let (ok, item) =
                        self.execute_batch_item(&workspace.id, req, p.environment_id.clone()).await;
                    acc.push((ok, item));
                    if !ok && fail_fast {
                        stopped_early = true;
                        break;
                    }
                }
                acc
            };

        let succeeded = outcomes.iter().filter(|(ok, _)| *ok).count();
        let failed = outcomes.len() - succeeded;
        let results: Vec<Value> = outcomes.into_iter().map(|(_, item)| item).collect();
        to_json(&json!({
            "total": total,
            "succeeded": succeeded,
            "failed": failed,
            "stoppedEarly": stopped_early,
            "results": results,
        }))
    }

    #[tool(
        name = "create_http_request",
        title = "Create HTTP Request",
        description = "Create a new HTTP request"
    )]
    async fn create_http_request(
        &self,
        Parameters(p): Parameters<CreateHttpRequestParams>,
    ) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let mut fields = Map::new();
        fields.insert("name".into(), json!(""));
        fields.insert("method".into(), json!("GET"));
        fields.insert("workspaceId".into(), json!(workspace.id));
        fields.extend(given_fields(&p));
        fields.insert("id".into(), json!(""));
        let request: HttpRequest = from_fields(fields)?;
        to_json(&self.host.upsert_http_request(&request)?)
    }

    #[tool(
        name = "update_http_request",
        title = "Update HTTP Request",
        description = "Update an existing HTTP request"
    )]
    async fn update_http_request(
        &self,
        Parameters(p): Parameters<UpdateHttpRequestParams>,
    ) -> ToolResult {
        self.resolve_workspace(p.workspace_id.as_deref())?;
        let existing = self.require_http_request(&p.id)?;
        let request: HttpRequest = merge(&existing, given_fields(&p))?;
        to_json(&self.host.upsert_http_request(&request)?)
    }

    #[tool(
        name = "delete_http_request",
        title = "Delete HTTP Request",
        description = "Delete an HTTP request by ID"
    )]
    async fn delete_http_request(
        &self,
        Parameters(p): Parameters<DeleteHttpRequestParams>,
    ) -> ToolResult {
        // Checked first so a gRPC or WebSocket ID gets an answer, not a missing-row error
        self.require_http_request(&p.id)?;
        let request = self.host.delete_http_request(&p.id)?;
        Ok(format!("Deleted: {} ({})", request.name, request.id))
    }

    #[tool(
        name = "list_websocket_requests",
        title = "List WebSocket Requests",
        description = "List all WebSocket requests in a workspace"
    )]
    async fn list_websocket_requests(
        &self,
        Parameters(p): Parameters<WorkspaceParams>,
    ) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        to_json(&self.host.list_websocket_requests(&workspace.id)?)
    }

    #[tool(
        name = "get_websocket_request",
        title = "Get WebSocket Request",
        description = "Get details of a specific WebSocket request by ID"
    )]
    async fn get_websocket_request(
        &self,
        Parameters(p): Parameters<GetWebsocketRequestParams>,
    ) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let request = self.require_websocket_request(&p.id)?;
        if request.workspace_id != workspace.id {
            return Err(format!(
                "WebSocket request {} does not belong to workspace {}",
                p.id, workspace.id
            ));
        }
        to_json(&request)
    }

    #[tool(
        name = "create_websocket_request",
        title = "Create WebSocket Request",
        description = "Create a new WebSocket request"
    )]
    async fn create_websocket_request(
        &self,
        Parameters(p): Parameters<CreateWebsocketRequestParams>,
    ) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let mut fields = Map::new();
        fields.insert("name".into(), json!(""));
        fields.insert("workspaceId".into(), json!(workspace.id));
        fields.extend(given_fields(&p));
        apply_validate_certificates(&mut fields, p.validate_certificates);
        fields.insert("id".into(), json!(""));
        let request: WebsocketRequest = from_fields(fields)?;
        to_json(&self.host.upsert_websocket_request(&request)?)
    }

    #[tool(
        name = "update_websocket_request",
        title = "Update WebSocket Request",
        description = "Update an existing WebSocket request"
    )]
    async fn update_websocket_request(
        &self,
        Parameters(p): Parameters<UpdateWebsocketRequestParams>,
    ) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let existing = self.require_websocket_request(&p.id)?;
        if existing.workspace_id != workspace.id {
            return Err(format!(
                "WebSocket request {} does not belong to workspace {}",
                p.id, workspace.id
            ));
        }
        let mut fields = given_fields(&p);
        apply_validate_certificates(&mut fields, p.validate_certificates);
        let request: WebsocketRequest = merge(&existing, fields)?;
        to_json(&self.host.upsert_websocket_request(&request)?)
    }

    #[tool(
        name = "delete_websocket_request",
        title = "Delete WebSocket Request",
        description = "Delete a WebSocket request by ID"
    )]
    async fn delete_websocket_request(
        &self,
        Parameters(p): Parameters<DeleteWebsocketRequestParams>,
    ) -> ToolResult {
        self.require_websocket_request(&p.id)?;
        let request = self.host.delete_websocket_request(&p.id)?;
        Ok(format!("Deleted: {} ({})", request.name, request.id))
    }

    #[tool(
        name = "send_websocket_request",
        title = "Send WebSocket Request",
        description = "Connect to a saved WebSocket request, optionally send messages, collect bounded inbound frames, and close cleanly"
    )]
    async fn send_websocket_request(
        &self,
        Parameters(p): Parameters<SendWebsocketRequestParams>,
    ) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let request = self.require_websocket_request(&p.id)?;
        if request.workspace_id != workspace.id {
            return Err(format!(
                "WebSocket request {} does not belong to workspace {}",
                p.id, workspace.id
            ));
        }
        let session = self
            .host
            .send_websocket_request(
                &workspace.id,
                request,
                WebsocketSendParams {
                    environment_id: p.environment_id,
                    messages: p.messages,
                    max_messages: p.max_messages,
                    receive_timeout_ms: p.receive_timeout_ms,
                },
            )
            .await?;
        to_json(&websocket_session_to_value(session, p.include_base64.unwrap_or(false))?)
    }

    #[tool(
        name = "get_websocket_connection",
        title = "Get WebSocket Connection",
        description = "Get a stored WebSocket connection and its recorded events by connection ID (wc_...) or request ID (wr_... for latest connection)"
    )]
    async fn get_websocket_connection(
        &self,
        Parameters(p): Parameters<GetWebsocketConnectionParams>,
    ) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let session = self.host.get_websocket_connection(&workspace.id, &p.id)?;
        to_json(&websocket_session_to_value(session, p.include_base64.unwrap_or(false))?)
    }

    #[tool(
        name = "list_folders",
        title = "List Folders",
        description = "List all folders in a workspace"
    )]
    async fn list_folders(&self, Parameters(p): Parameters<WorkspaceParams>) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        to_json(&self.host.list_folders(&workspace.id)?)
    }

    #[tool(
        name = "get_folder",
        title = "Get Folder",
        description = "Get details of a specific folder by ID"
    )]
    async fn get_folder(&self, Parameters(p): Parameters<GetFolderParams>) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        to_json(&self.find_folder(&workspace.id, &p.id)?)
    }

    #[tool(
        name = "create_folder",
        title = "Create Folder",
        description = "Create a new folder in a workspace"
    )]
    async fn create_folder(&self, Parameters(p): Parameters<CreateFolderParams>) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let mut fields = given_fields(&p);
        fields.insert("workspaceId".into(), json!(workspace.id));
        fields.insert("id".into(), json!(""));
        let folder: Folder = from_fields(fields)?;
        to_json(&self.host.upsert_folder(&folder)?)
    }

    #[tool(
        name = "update_folder",
        title = "Update Folder",
        description = "Update an existing folder"
    )]
    async fn update_folder(&self, Parameters(p): Parameters<UpdateFolderParams>) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        let existing = self
            .find_folder(&workspace.id, &p.id)?
            .ok_or_else(|| format!("Folder with ID {} not found", p.id))?;
        let folder: Folder = merge(&existing, given_fields(&p))?;
        to_json(&self.host.upsert_folder(&folder)?)
    }

    #[tool(
        name = "delete_folder",
        title = "Delete Folder",
        description = "Delete a folder by ID"
    )]
    async fn delete_folder(&self, Parameters(p): Parameters<DeleteFolderParams>) -> ToolResult {
        let folder = self.host.delete_folder(&p.id)?;
        Ok(format!("Deleted: {} ({})", folder.name, folder.id))
    }

    #[tool(
        name = "show_toast",
        title = "Show Toast",
        description = "Show a toast notification in Yaak"
    )]
    async fn show_toast(&self, Parameters(p): Parameters<ShowToastParams>) -> ToolResult {
        self.host.show_toast(ShowToastRequest {
            message: p.message.clone(),
            icon: p.icon.map(icon),
            color: p.color.map(color),
            timeout: Some(p.timeout.map_or(5000, |t| t as i32)),
        })?;
        Ok(format!("✓ Toast shown: \"{}\"", p.message))
    }

    #[tool(
        name = "get_database_status",
        title = "Get Database Status",
        description = "Inspect the active storage backend (sqlite or postgres), config source, and row counts"
    )]
    async fn get_database_status(&self) -> ToolResult {
        to_json(&self.host.get_database_status()?)
    }

    #[tool(
        name = "list_website_collections",
        title = "List Website Collections",
        description = "List website domain bindings mapping sites/domains to Yaak workspace collections"
    )]
    async fn list_website_collections(
        &self,
        Parameters(p): Parameters<OptionalWorkspaceFilterParams>,
    ) -> ToolResult {
        to_json(&self.host.list_website_collections(p.workspace_id.as_deref())?)
    }

    #[tool(
        name = "upsert_website_collection",
        title = "Upsert Website Collection",
        description = "Create or update a website-to-workspace collection binding (domain pattern, base URL, site name, default environment)"
    )]
    async fn upsert_website_collection(
        &self,
        Parameters(p): Parameters<UpsertWebsiteCollectionParams>,
    ) -> ToolResult {
        let collection: WebsiteCollection = if let Some(id) = p.id.as_deref() {
            let existing = self
                .host
                .list_website_collections(p.workspace_id.as_deref())?
                .into_iter()
                .find(|c| c.id == id)
                .ok_or_else(|| format!("Website collection with ID {id} not found"))?;
            merge(&existing, given_fields(&p))?
        } else {
            let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
            let domain_pattern = p
                .domain_pattern
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "domainPattern is required when creating a website collection".to_string()
                })?
                .to_string();
            let mut fields = given_fields(&p);
            fields.insert("domainPattern".into(), Value::String(domain_pattern));
            let mut created: WebsiteCollection = from_fields(fields)?;
            created.workspace_id = workspace.id;
            created
        };
        to_json(&self.host.upsert_website_collection(&collection)?)
    }

    #[tool(
        name = "delete_website_collection",
        title = "Delete Website Collection",
        description = "Delete a website collection binding by ID (ws_...)"
    )]
    async fn delete_website_collection(
        &self,
        Parameters(p): Parameters<DeleteWebsiteCollectionParams>,
    ) -> ToolResult {
        let deleted = self.host.delete_website_collection(&p.id)?;
        Ok(format!("Deleted: {} ({})", deleted.domain_pattern, deleted.id))
    }

    #[tool(
        name = "resolve_collection_for_url",
        title = "Resolve Collection for URL",
        description = "Given a website URL, resolve matching workspace collections, effective URL settings, and known request formats"
    )]
    async fn resolve_collection_for_url(
        &self,
        Parameters(p): Parameters<ResolveCollectionForUrlParams>,
    ) -> ToolResult {
        to_json(&self.host.resolve_collection_for_url(&p.url, p.method.as_deref())?)
    }

    #[tool(
        name = "list_url_settings",
        title = "List URL Settings",
        description = "List per-URL settings rules (auth, headers, TLS verification, timeout, redirects, default environment) in a workspace"
    )]
    async fn list_url_settings(&self, Parameters(p): Parameters<WorkspaceParams>) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        to_json(&self.host.list_url_settings(&workspace.id)?)
    }

    #[tool(
        name = "upsert_url_settings",
        title = "Upsert URL Settings",
        description = "Create or update per-URL settings (auth, headers, validateCertificates, followRedirects, requestTimeout, defaultEnvironmentId) automatically inherited by matching requests"
    )]
    async fn upsert_url_settings(
        &self,
        Parameters(p): Parameters<UpsertUrlSettingParams>,
    ) -> ToolResult {
        let mut rule: UrlSetting = if let Some(id) = p.id.as_deref() {
            let existing = if let Some(wid) = p.workspace_id.as_deref() {
                self.host.list_url_settings(wid)?
            } else {
                let workspaces = self.host.list_workspaces()?;
                let mut all = Vec::new();
                for w in workspaces {
                    all.extend(self.host.list_url_settings(&w.id)?);
                }
                all
            }
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| format!("URL setting with ID {id} not found"))?;
            merge(&existing, given_fields(&p))?
        } else {
            let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
            let url_pattern = p
                .url_pattern
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "urlPattern is required when creating URL settings".to_string())?
                .to_string();
            let mut fields = given_fields(&p);
            fields.insert("urlPattern".into(), Value::String(url_pattern));
            let mut created: UrlSetting = from_fields(fields)?;
            created.workspace_id = workspace.id;
            created
        };

        if let Some(v) = p.validate_certificates {
            rule.setting_validate_certificates.enabled = true;
            rule.setting_validate_certificates.value = v;
        }
        if let Some(v) = p.follow_redirects {
            rule.setting_follow_redirects.enabled = true;
            rule.setting_follow_redirects.value = v;
        }
        if let Some(v) = p.request_timeout {
            rule.setting_request_timeout.enabled = true;
            rule.setting_request_timeout.value = v;
        }
        if let Some(v) = p.send_cookies {
            rule.setting_send_cookies.enabled = true;
            rule.setting_send_cookies.value = v;
        }
        if let Some(v) = p.store_cookies {
            rule.setting_store_cookies.enabled = true;
            rule.setting_store_cookies.value = v;
        }
        if let Some(v) = p.http_version {
            rule.setting_http_version.enabled = true;
            rule.setting_http_version.value =
                v.parse().map_err(|e: yaak_models::error::Error| e.to_string())?;
        }

        to_json(&self.host.upsert_url_setting(&rule)?)
    }

    #[tool(
        name = "delete_url_settings",
        title = "Delete URL Settings",
        description = "Delete a per-URL settings rule by ID (us_...)"
    )]
    async fn delete_url_settings(
        &self,
        Parameters(p): Parameters<DeleteUrlSettingParams>,
    ) -> ToolResult {
        let deleted = self.host.delete_url_setting(&p.id)?;
        Ok(format!("Deleted: {} ({})", deleted.url_pattern, deleted.id))
    }

    #[tool(
        name = "resolve_url_settings",
        title = "Resolve URL Settings",
        description = "Preview the matched URL settings rules and effective auth/headers/TLS/timeout/environment for a URL in a workspace"
    )]
    async fn resolve_url_settings(
        &self,
        Parameters(p): Parameters<ResolveUrlSettingsParams>,
    ) -> ToolResult {
        let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
        to_json(&self.host.resolve_url_settings(&workspace.id, &p.url)?)
    }

    #[tool(
        name = "list_request_formats",
        title = "List Request Formats",
        description = "List stored request/response format schemas across a workspace or all workspaces"
    )]
    async fn list_request_formats(
        &self,
        Parameters(p): Parameters<ListRequestFormatsParams>,
    ) -> ToolResult {
        to_json(&self.host.list_request_formats(
            p.workspace_id.as_deref(),
            p.method.as_deref(),
            p.url_substring.as_deref(),
        )?)
    }

    #[tool(
        name = "get_request_format",
        title = "Get Request Format",
        description = "Fetch structured request format (URL template, path/query/header/body schemas, example body, response schema) by format ID (rf_...), request ID (rq_.../wr_...), or URL"
    )]
    async fn get_request_format(
        &self,
        Parameters(p): Parameters<GetRequestFormatParams>,
    ) -> ToolResult {
        if p.id.is_none() && p.url.is_none() {
            return Err("Provide either `id` (rf_..., rq_..., wr_...) or `url`".to_string());
        }
        to_json(&self.host.get_request_format(
            p.id.as_deref(),
            p.workspace_id.as_deref(),
            p.method.as_deref(),
            p.url.as_deref(),
        )?)
    }

    #[tool(
        name = "upsert_request_format",
        title = "Upsert Request Format",
        description = "Create or update a structured request format specification (URL template, parameter/header/body JSON schemas, example body, response schema)"
    )]
    async fn upsert_request_format(
        &self,
        Parameters(p): Parameters<UpsertRequestFormatParams>,
    ) -> ToolResult {
        let fmt: RequestFormat = if let Some(id) = p.id.as_deref() {
            let existing = self
                .host
                .get_request_format(Some(id), p.workspace_id.as_deref(), None, None)?
                .into_iter()
                .find(|f| f.id == id)
                .ok_or_else(|| format!("Request format with ID {id} not found"))?;
            merge(&existing, given_fields(&p))?
        } else {
            let workspace = self.resolve_workspace(p.workspace_id.as_deref())?;
            let url_template = p
                .url_template
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "urlTemplate is required when creating a request format".to_string()
                })?
                .to_string();
            let mut fields = given_fields(&p);
            fields.insert("urlTemplate".into(), Value::String(url_template));
            fields.entry("method".to_string()).or_insert_with(|| Value::String("GET".to_string()));
            let mut created: RequestFormat = from_fields(fields)?;
            created.workspace_id = workspace.id;
            created
        };
        to_json(&self.host.upsert_request_format(&fmt)?)
    }

    #[tool(
        name = "delete_request_format",
        title = "Delete Request Format",
        description = "Delete a request format specification by ID (rf_...)"
    )]
    async fn delete_request_format(
        &self,
        Parameters(p): Parameters<DeleteRequestFormatParams>,
    ) -> ToolResult {
        let deleted = self.host.delete_request_format(&p.id)?;
        Ok(format!("Deleted: {} {} ({})", deleted.method, deleted.url_template, deleted.id))
    }
}

#[tool_handler]
impl<H: McpHost> ServerHandler for YaakMcpServer<H> {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info = Implementation::new("yaak-mcp-server", env!("CARGO_PKG_VERSION"));
        info
    }
}

fn sent_response_to_value(sent: SentHttpResponse, include_base64: bool) -> HostResult<Value> {
    // Plugins never saw where the host keeps the body, so neither do MCP clients
    let mut response = serde_json::to_value(sent.response).map_err(|e| e.to_string())?;
    if let Value::Object(fields) = &mut response {
        fields.remove("bodyPath");
        if let Some(bytes) = sent.body {
            let encoded = if include_base64 {
                Some(base64::engine::general_purpose::STANDARD.encode(&bytes))
            } else {
                None
            };
            match String::from_utf8(bytes) {
                Ok(text) => {
                    fields.insert("body".into(), Value::String(text));
                }
                Err(err) => {
                    let raw = err.into_bytes();
                    fields.insert("bodyBinary".into(), Value::Bool(true));
                    fields.insert("bodyByteLength".into(), json!(raw.len()));
                }
            }
            if let Some(b64) = encoded {
                fields.insert("bodyBase64".into(), Value::String(b64));
            }
        }
    }
    Ok(response)
}

fn format_sent_response(sent: SentHttpResponse, include_base64: bool) -> ToolResult {
    to_json(&sent_response_to_value(sent, include_base64)?)
}

fn apply_validate_certificates(fields: &mut Map<String, Value>, validate: Option<bool>) {
    if let Some(value) = validate {
        fields.insert(
            "settingValidateCertificates".into(),
            json!({ "enabled": true, "value": value }),
        );
    }
}

fn websocket_session_to_value(
    session: WebsocketSession,
    include_base64: bool,
) -> HostResult<Value> {
    let mut conn = serde_json::to_value(session.connection).map_err(|e| e.to_string())?;
    let events = session
        .events
        .into_iter()
        .map(|mut ev| {
            let bytes = std::mem::take(&mut ev.message);
            let byte_len = bytes.len();
            let is_binary_type = matches!(ev.message_type, WebsocketEventType::Binary);
            let direction = if ev.is_server { "inbound" } else { "outbound" };
            let mut obj = serde_json::to_value(&ev).map_err(|e| e.to_string())?;
            if let Value::Object(map) = &mut obj {
                map.remove("message");
                map.insert("direction".into(), json!(direction));
                map.insert("byteLength".into(), json!(byte_len));
                let encoded = if include_base64 {
                    Some(base64::engine::general_purpose::STANDARD.encode(&bytes))
                } else {
                    None
                };
                if is_binary_type {
                    map.insert("binary".into(), Value::Bool(true));
                    map.insert(
                        "messageBase64".into(),
                        Value::String(encoded.unwrap_or_else(|| {
                            base64::engine::general_purpose::STANDARD.encode(&bytes)
                        })),
                    );
                } else if !bytes.is_empty() {
                    match String::from_utf8(bytes) {
                        Ok(text) => {
                            map.insert("text".into(), Value::String(text));
                            if let Some(b64) = encoded {
                                map.insert("messageBase64".into(), Value::String(b64));
                            }
                        }
                        Err(err) => {
                            let raw = err.into_bytes();
                            map.insert("binary".into(), Value::Bool(true));
                            map.insert(
                                "messageBase64".into(),
                                Value::String(encoded.unwrap_or_else(|| {
                                    base64::engine::general_purpose::STANDARD.encode(&raw)
                                })),
                            );
                        }
                    }
                } else if let Some(b64) = encoded {
                    map.insert("messageBase64".into(), Value::String(b64));
                }
            }
            Ok(obj)
        })
        .collect::<HostResult<Vec<Value>>>()?;
    if let Value::Object(map) = &mut conn {
        map.insert("events".into(), Value::Array(events));
    }
    Ok(conn)
}

fn to_json<T: Serialize>(value: &T) -> ToolResult {
    serde_json::to_string_pretty(value).map_err(|e| format!("Failed to serialize result: {e}"))
}

fn from_fields<T: DeserializeOwned>(fields: Map<String, Value>) -> HostResult<T> {
    serde_json::from_value(Value::Object(fields)).map_err(|e| format!("Invalid input: {e}"))
}

/// The given fields laid over `existing`, keeping its id.
fn merge<T: Serialize + DeserializeOwned>(
    existing: &T,
    given: Map<String, Value>,
) -> HostResult<T> {
    let Value::Object(mut fields) = serde_json::to_value(existing).map_err(|e| e.to_string())?
    else {
        return Err("Model did not serialize to an object".to_string());
    };
    let id = fields.get("id").cloned();
    fields.extend(given);
    if let Some(id) = id {
        fields.insert("id".into(), id);
    }
    from_fields(fields)
}

fn icon(icon: ToastIcon) -> Icon {
    match icon {
        ToastIcon::AlertTriangle => Icon::AlertTriangle,
        ToastIcon::Check => Icon::Check,
        ToastIcon::CheckCircle => Icon::CheckCircle,
        ToastIcon::ChevronDown => Icon::ChevronDown,
        ToastIcon::Copy => Icon::Copy,
        ToastIcon::Info => Icon::Info,
        ToastIcon::Pin => Icon::Pin,
        ToastIcon::Search => Icon::Search,
        ToastIcon::Trash => Icon::Trash,
    }
}

fn color(color: ToastColor) -> Color {
    match color {
        ToastColor::Primary => Color::Primary,
        ToastColor::Secondary => Color::Secondary,
        ToastColor::Info => Color::Info,
        ToastColor::Success => Color::Success,
        ToastColor::Notice => Color::Notice,
        ToastColor::Warning => Color::Warning,
        ToastColor::Danger => Color::Danger,
    }
}
