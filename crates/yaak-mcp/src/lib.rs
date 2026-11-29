//! Yaak's MCP server: the tools, written once against [`McpHost`], and the
//! transports the CLI serves them on: stdio by default, streamable HTTP with
//! `yaak mcp --http`.

pub mod http;
mod params;
mod server;

use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::future::Future;
use yaak_models::models::{
    Environment, Folder, HttpRequest, HttpRequestHeader, HttpResponse, HttpVersion, RequestFormat,
    UrlSetting, WebsiteCollection, WebsocketConnection, WebsocketEvent, WebsocketRequest,
};
use yaak_plugins::events::ShowToastRequest;

pub use server::YaakMcpServer;

pub type HostResult<T> = Result<T, String>;

#[derive(Debug, Clone, Default)]
pub struct WebsocketSendParams {
    pub environment_id: Option<String>,
    pub messages: Option<Vec<String>>,
    pub max_messages: Option<usize>,
    pub receive_timeout_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct WebsocketSession {
    pub connection: WebsocketConnection,
    pub events: Vec<WebsocketEvent>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct SentHttpResponse {
    pub response: HttpResponse,
    pub body: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentSummary {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub parent_model: String,
    pub parent_id: Option<String>,
    pub is_base: bool,
    pub color: Option<String>,
    pub variable_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseTableCounts {
    pub workspaces: usize,
    pub environments: usize,
    pub folders: usize,
    pub http_requests: usize,
    pub websocket_requests: usize,
    pub website_collections: usize,
    pub url_settings: usize,
    pub request_formats: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseStatusInfo {
    pub backend: String,
    pub config_source: String,
    pub target: String,
    pub counts: DatabaseTableCounts,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UrlResolutionResult {
    pub workspace_id: String,
    pub url: String,
    pub matched_rules: Vec<UrlSetting>,
    pub effective_authentication_type: Option<String>,
    pub effective_authentication: BTreeMap<String, Value>,
    pub effective_headers: Vec<HttpRequestHeader>,
    pub effective_default_environment_id: Option<String>,
    pub effective_validate_certificates: bool,
    pub effective_follow_redirects: bool,
    pub effective_request_timeout: i32,
    pub effective_send_cookies: bool,
    pub effective_store_cookies: bool,
    pub effective_http_version: HttpVersion,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebsiteCollectionMatchInfo {
    pub collection: WebsiteCollection,
    pub workspace: WorkspaceInfo,
    pub url_resolution: UrlResolutionResult,
    pub matching_formats: Vec<RequestFormat>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionResolutionResult {
    pub url: String,
    pub collections: Vec<WebsiteCollectionMatchInfo>,
}

/// What the tools need from whichever process hosts them. Errors are shown to
/// the MCP client as is.
pub trait McpHost: Send + Sync + 'static {
    /// The workspaces a tool may act on: open windows in the app, every
    /// workspace in the CLI.
    fn list_workspaces(&self) -> HostResult<Vec<WorkspaceInfo>>;

    /// The environment a send uses when the caller names none.
    fn active_environment_id(&self, workspace_id: &str) -> HostResult<Option<String>>;

    fn list_environments(&self, workspace_id: &str) -> HostResult<Vec<EnvironmentSummary>>;
    fn get_environment(&self, workspace_id: &str, environment_id: &str) -> HostResult<Environment>;

    fn list_http_requests(&self, workspace_id: &str) -> HostResult<Vec<HttpRequest>>;
    fn get_http_request(&self, id: &str) -> HostResult<Option<HttpRequest>>;
    fn upsert_http_request(&self, request: &HttpRequest) -> HostResult<HttpRequest>;
    fn delete_http_request(&self, id: &str) -> HostResult<HttpRequest>;

    fn list_folders(&self, workspace_id: &str) -> HostResult<Vec<Folder>>;
    fn list_folder_http_requests_recursive(
        &self,
        workspace_id: &str,
        folder_id: &str,
    ) -> HostResult<Vec<HttpRequest>>;
    fn upsert_folder(&self, folder: &Folder) -> HostResult<Folder>;
    fn delete_folder(&self, id: &str) -> HostResult<Folder>;

    /// Send `request` from `workspace_id`, with `environment_id` overriding the
    /// active environment for this send only.
    fn send_http_request(
        &self,
        workspace_id: &str,
        request: HttpRequest,
        environment_id: Option<String>,
    ) -> impl Future<Output = HostResult<SentHttpResponse>> + Send;

    /// Retrieve a stored HTTP response and its body bytes by response ID or
    /// HTTP request ID (resolving the latest stored response for that request).
    fn get_http_response(&self, workspace_id: &str, id: &str) -> HostResult<SentHttpResponse>;

    fn list_websocket_requests(&self, workspace_id: &str) -> HostResult<Vec<WebsocketRequest>>;
    fn get_websocket_request(&self, id: &str) -> HostResult<Option<WebsocketRequest>>;
    fn upsert_websocket_request(&self, request: &WebsocketRequest) -> HostResult<WebsocketRequest>;
    fn delete_websocket_request(&self, id: &str) -> HostResult<WebsocketRequest>;

    fn send_websocket_request(
        &self,
        workspace_id: &str,
        request: WebsocketRequest,
        params: WebsocketSendParams,
    ) -> impl Future<Output = HostResult<WebsocketSession>> + Send;

    fn get_websocket_connection(
        &self,
        workspace_id: &str,
        id: &str,
    ) -> HostResult<WebsocketSession>;

    fn get_database_status(&self) -> HostResult<DatabaseStatusInfo>;

    fn list_website_collections(
        &self,
        workspace_id: Option<&str>,
    ) -> HostResult<Vec<WebsiteCollection>>;
    fn upsert_website_collection(
        &self,
        collection: &WebsiteCollection,
    ) -> HostResult<WebsiteCollection>;
    fn delete_website_collection(&self, id: &str) -> HostResult<WebsiteCollection>;
    fn resolve_collection_for_url(
        &self,
        url: &str,
        method: Option<&str>,
    ) -> HostResult<CollectionResolutionResult>;

    fn list_url_settings(&self, workspace_id: &str) -> HostResult<Vec<UrlSetting>>;
    fn upsert_url_setting(&self, rule: &UrlSetting) -> HostResult<UrlSetting>;
    fn delete_url_setting(&self, id: &str) -> HostResult<UrlSetting>;
    fn resolve_url_settings(
        &self,
        workspace_id: &str,
        url: &str,
    ) -> HostResult<UrlResolutionResult>;

    fn list_request_formats(
        &self,
        workspace_id: Option<&str>,
        method: Option<&str>,
        url_substring: Option<&str>,
    ) -> HostResult<Vec<RequestFormat>>;
    fn get_request_format(
        &self,
        id: Option<&str>,
        workspace_id: Option<&str>,
        method: Option<&str>,
        url: Option<&str>,
    ) -> HostResult<Vec<RequestFormat>>;
    fn upsert_request_format(&self, format: &RequestFormat) -> HostResult<RequestFormat>;
    fn delete_request_format(&self, id: &str) -> HostResult<RequestFormat>;

    fn show_toast(&self, toast: ShowToastRequest) -> HostResult<()>;
}

/// Serve the tools on stdin and stdout until the client disconnects.
pub async fn serve_stdio<H: McpHost>(host: H) -> Result<(), String> {
    use rmcp::ServiceExt;
    let service = YaakMcpServer::new(host)
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| format!("Failed to start MCP server: {e}"))?;
    service.waiting().await.map_err(|e| format!("MCP server stopped: {e}"))?;
    Ok(())
}
