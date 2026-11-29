//! Tool inputs, mirroring the zod schemas of the `@yaak/mcp-server` plugin
//! they replace. Optional fields skip serializing so that a tool's input,
//! serialized, holds only what the caller gave, ready to lay over a model.

use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const WORKSPACE_ID: &str = "Workspace ID (required if multiple workspaces are open)";

const BODY_TYPE: &str = r#"Body type. Supported values: "binary", "graphql", "application/x-www-form-urlencoded", "multipart/form-data", or any text-based type (e.g., "application/json", "text/plain")"#;

const BODY: &str = r#"Body content object. Structure varies by bodyType:
- "binary": { filePath: "/path/to/file" }
- "graphql": { query: "{ users { name } }", variables: "{\"id\": \"123\"}" }
- "application/x-www-form-urlencoded": { form: [{ name: "key", value: "val", enabled: true }] }
- "multipart/form-data": { form: [{ name: "field", value: "text", file: "/path/to/file", enabled: true }] }
- text-based (application/json, etc.): { text: "raw body content" }"#;

const AUTHENTICATION_TYPE: &str = r#"Authentication type. Common values: "basic", "bearer", "oauth2", "apikey", "jwt", "awsv4", "oauth1", "ntlm", "none". Use null to inherit from parent."#;

const AUTHENTICATION: &str = r#"Authentication configuration object. Structure varies by authenticationType:
- "basic": { username: "user", password: "pass" }
- "bearer": { token: "abc123", prefix: "Bearer" }
- "oauth2": { clientId: "...", clientSecret: "...", grantType: "authorization_code", authorizationUrl: "...", accessTokenUrl: "...", scope: "...", ... }
- "apikey": { location: "header" | "query", key: "X-API-Key", value: "..." }
- "jwt": { algorithm: "HS256", secret: "...", payload: "{ ... }" }
- "awsv4": { accessKeyId: "...", secretAccessKey: "...", service: "sts", region: "us-east-1", sessionToken: "..." }
- "none": {}"#;

fn enabled_default() -> bool {
    true
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct Pair {
    pub name: String,
    pub value: String,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
}

/// The given fields of a tool input, by their model names.
pub fn given_fields<T: Serialize>(input: &T) -> Map<String, Value> {
    match serde_json::to_value(input) {
        Ok(Value::Object(fields)) => fields,
        _ => Map::new(),
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceParams {
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetEnvironmentParams {
    #[schemars(description = "The environment ID")]
    pub id: String,
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetHttpRequestParams {
    #[schemars(description = "The HTTP request ID")]
    pub id: String,
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendHttpRequestParams {
    #[schemars(description = "The HTTP request ID to send")]
    pub id: String,
    #[schemars(
        description = "Environment ID for this send only; defaults to the active environment"
    )]
    pub environment_id: Option<String>,
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetResponseBodyParams {
    #[schemars(description = "A response ID (rs_...) or HTTP request ID (rq_...)")]
    pub id: String,
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[schemars(
        description = "Include base64-encoded body bytes in bodyBase64 (useful for binary payloads)"
    )]
    pub include_base64: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendHttpBatchParams {
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[schemars(description = "Folder ID to send all HTTP requests recursively")]
    pub folder_id: Option<String>,
    #[schemars(
        description = "Explicit list of HTTP request IDs to send (mutually exclusive with folderId)"
    )]
    pub request_ids: Option<Vec<String>>,
    #[schemars(description = "Optional environment ID override for all requests in this batch")]
    pub environment_id: Option<String>,
    #[schemars(
        description = "Send requests concurrently instead of sequentially (default: false)"
    )]
    pub parallel: Option<bool>,
    #[schemars(
        description = "Stop sequential execution on first transport error or HTTP status >= 400 (default: false)"
    )]
    pub fail_fast: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateHttpRequestParams {
    #[serde(skip_serializing)]
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Request name (empty string to auto-generate from URL)")]
    pub name: Option<String>,
    #[schemars(description = "Request URL")]
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "HTTP method (defaults to GET)")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Parent folder ID")]
    pub folder_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Request description")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Request headers")]
    pub headers: Option<Vec<Pair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "URL query parameters")]
    pub url_parameters: Option<Vec<Pair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = BODY_TYPE)]
    pub body_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = BODY)]
    pub body: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION_TYPE)]
    pub authentication_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION)]
    pub authentication: Option<Map<String, Value>>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateHttpRequestParams {
    #[serde(skip_serializing)]
    #[schemars(description = "HTTP request ID to update")]
    pub id: String,
    #[serde(skip_serializing)]
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Request name")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Request URL")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "HTTP method")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Parent folder ID")]
    pub folder_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Request description")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Request headers")]
    pub headers: Option<Vec<Pair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "URL query parameters")]
    pub url_parameters: Option<Vec<Pair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = BODY_TYPE)]
    pub body_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = BODY)]
    pub body: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION_TYPE)]
    pub authentication_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION)]
    pub authentication: Option<Map<String, Value>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteHttpRequestParams {
    #[schemars(description = "HTTP request ID to delete")]
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetWebsocketRequestParams {
    #[schemars(description = "The WebSocket request ID (wr_...)")]
    pub id: String,
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateWebsocketRequestParams {
    #[serde(skip_serializing)]
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[schemars(description = "WebSocket request name (empty string to auto-generate from URL)")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[schemars(description = "WebSocket URL (ws:// or wss://)")]
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Default message payload to send on connect")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Parent folder ID")]
    pub folder_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Request description")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Sort priority for ordering")]
    pub sort_priority: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Handshake request headers")]
    pub headers: Option<Vec<Pair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "URL path/query parameters")]
    pub url_parameters: Option<Vec<Pair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION_TYPE)]
    pub authentication_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION)]
    pub authentication: Option<Map<String, Value>>,
    #[serde(skip_serializing)]
    #[schemars(
        description = "Whether to validate TLS certificates for wss:// (default inherits workspace setting)"
    )]
    pub validate_certificates: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateWebsocketRequestParams {
    #[serde(skip_serializing)]
    #[schemars(description = "WebSocket request ID to update (wr_...)")]
    pub id: String,
    #[serde(skip_serializing)]
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "WebSocket request name")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "WebSocket URL (ws:// or wss://)")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Default message payload to send on connect")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Parent folder ID")]
    pub folder_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Request description")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Sort priority for ordering")]
    pub sort_priority: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Handshake request headers")]
    pub headers: Option<Vec<Pair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "URL path/query parameters")]
    pub url_parameters: Option<Vec<Pair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION_TYPE)]
    pub authentication_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION)]
    pub authentication: Option<Map<String, Value>>,
    #[serde(skip_serializing)]
    #[schemars(description = "Whether to validate TLS certificates for wss://")]
    pub validate_certificates: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteWebsocketRequestParams {
    #[schemars(description = "WebSocket request ID to delete (wr_...)")]
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendWebsocketRequestParams {
    #[schemars(description = "WebSocket request ID to connect and send (wr_...)")]
    pub id: String,
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[schemars(
        description = "Environment ID for this send only; defaults to the active environment"
    )]
    pub environment_id: Option<String>,
    #[schemars(
        description = "Optional ordered list of messages to send after connecting; omit to send the request's saved message if non-empty"
    )]
    pub messages: Option<Vec<String>>,
    #[schemars(
        description = "Maximum number of inbound Text/Binary frames to collect before closing (default: sent message count, or 10 if none sent)"
    )]
    pub max_messages: Option<usize>,
    #[schemars(
        description = "Timeout in milliseconds to wait for inbound frames before closing (default: 3000, max: 60000)"
    )]
    pub receive_timeout_ms: Option<u64>,
    #[schemars(description = "Include base64-encoded event payloads in messageBase64")]
    pub include_base64: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetWebsocketConnectionParams {
    #[schemars(
        description = "A WebSocket connection ID (wc_...) or WebSocket request ID (wr_...) for its latest connection"
    )]
    pub id: String,
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[schemars(description = "Include base64-encoded event payloads in messageBase64")]
    pub include_base64: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetFolderParams {
    #[schemars(description = "The folder ID")]
    pub id: String,
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateFolderParams {
    #[serde(skip_serializing)]
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[schemars(description = "Folder name")]
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Parent folder ID (for nested folders)")]
    pub folder_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Folder description")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Sort priority for ordering")]
    pub sort_priority: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Default headers to apply to requests in this folder")]
    pub headers: Option<Vec<Pair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION_TYPE)]
    pub authentication_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION)]
    pub authentication: Option<Map<String, Value>>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateFolderParams {
    #[serde(skip_serializing)]
    #[schemars(description = "Folder ID to update")]
    pub id: String,
    #[serde(skip_serializing)]
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Folder name")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Parent folder ID (for nested folders)")]
    pub folder_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Folder description")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Sort priority for ordering")]
    pub sort_priority: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Default headers to apply to requests in this folder")]
    pub headers: Option<Vec<Pair>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION_TYPE)]
    pub authentication_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION)]
    pub authentication: Option<Map<String, Value>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteFolderParams {
    #[schemars(description = "Folder ID to delete")]
    pub id: String,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToastIcon {
    AlertTriangle,
    Check,
    CheckCircle,
    ChevronDown,
    Copy,
    Info,
    Pin,
    Search,
    Trash,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToastColor {
    Primary,
    Secondary,
    Info,
    Success,
    Notice,
    Warning,
    Danger,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ShowToastParams {
    #[schemars(description = "The message to display")]
    pub message: String,
    #[schemars(description = "Icon name")]
    pub icon: Option<ToastIcon>,
    #[schemars(description = "Toast color")]
    pub color: Option<ToastColor>,
    #[schemars(description = "Timeout in milliseconds")]
    pub timeout: Option<f64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OptionalWorkspaceFilterParams {
    #[schemars(
        description = "Optional workspace ID filter (lists across all workspaces when omitted)"
    )]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertWebsiteCollectionParams {
    #[serde(skip_serializing)]
    #[schemars(description = "Existing website collection ID (ws_...) to update")]
    pub id: Option<String>,
    #[serde(skip_serializing)]
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(
        description = "Domain or wildcard host pattern (e.g. api.example.com or *.example.com)"
    )]
    pub domain_pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Canonical base URL for this site (e.g. https://api.example.com)")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Human-readable website or service name")]
    pub site_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(
        description = "Default environment ID used when sends to this website omit environmentId"
    )]
    pub default_environment_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Collection description or notes")]
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteWebsiteCollectionParams {
    #[schemars(description = "Website collection ID to delete (ws_...)")]
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResolveCollectionForUrlParams {
    #[schemars(
        description = "Target URL or hostname to match against configured website collections"
    )]
    pub url: String,
    #[schemars(
        description = "Optional HTTP/WS method filter when returning matching request formats"
    )]
    pub method: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertUrlSettingParams {
    #[serde(skip_serializing)]
    #[schemars(description = "Existing URL setting ID (us_...) to update")]
    pub id: Option<String>,
    #[serde(skip_serializing)]
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(
        description = "URL or host pattern (e.g. https://api.example.com/v1/* or *.example.com)"
    )]
    pub url_pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Whether this rule is active (defaults to true)")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION_TYPE)]
    pub authentication_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = AUTHENTICATION)]
    pub authentication: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Default headers merged onto matching requests")]
    pub headers: Option<Vec<Pair>>,
    #[serde(skip_serializing)]
    #[schemars(description = "Override TLS certificate verification for matching URLs")]
    pub validate_certificates: Option<bool>,
    #[serde(skip_serializing)]
    #[schemars(description = "Override HTTP redirect following for matching URLs")]
    pub follow_redirects: Option<bool>,
    #[serde(skip_serializing)]
    #[schemars(description = "Override request timeout in milliseconds (0 = no timeout)")]
    pub request_timeout: Option<i32>,
    #[serde(skip_serializing)]
    #[schemars(description = "Override whether cookies are sent for matching URLs")]
    pub send_cookies: Option<bool>,
    #[serde(skip_serializing)]
    #[schemars(description = "Override whether cookies are stored for matching URLs")]
    pub store_cookies: Option<bool>,
    #[serde(skip_serializing)]
    #[schemars(description = "Override HTTP version: \"auto\", \"http1\", or \"http2\"")]
    pub http_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(
        description = "Default environment ID when sends to matching URLs omit environmentId"
    )]
    pub default_environment_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Notes describing why these per-URL settings exist")]
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteUrlSettingParams {
    #[schemars(description = "URL setting ID to delete (us_...)")]
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResolveUrlSettingsParams {
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[schemars(description = "Target URL to evaluate against workspace and per-URL rules")]
    pub url: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListRequestFormatsParams {
    #[schemars(description = "Optional workspace ID filter")]
    pub workspace_id: Option<String>,
    #[schemars(description = "Optional method filter (GET, POST, WS, etc.)")]
    pub method: Option<String>,
    #[schemars(description = "Optional case-insensitive URL template substring filter")]
    pub url_substring: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetRequestFormatParams {
    #[schemars(description = "Request format ID (rf_...) or linked request ID (rq_... / wr_...)")]
    pub id: Option<String>,
    #[schemars(description = "Optional workspace ID filter when matching by method + url")]
    pub workspace_id: Option<String>,
    #[schemars(description = "Optional method filter when matching by URL")]
    pub method: Option<String>,
    #[schemars(description = "Concrete URL or URL template to match stored request formats")]
    pub url: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertRequestFormatParams {
    #[serde(skip_serializing)]
    #[schemars(description = "Existing request format ID (rf_...) to update")]
    pub id: Option<String>,
    #[serde(skip_serializing)]
    #[schemars(description = WORKSPACE_ID)]
    pub workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Optional linked HTTP or WebSocket request ID (rq_... / wr_...)")]
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "HTTP/WS method (e.g. GET, POST, PUT, DELETE, WS)")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(
        description = "Normalized URL template (e.g. https://api.example.com/v1/items/{id})"
    )]
    pub url_template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Short human summary of the endpoint")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Request content type (e.g. application/json)")]
    pub content_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "JSON Schema object describing path parameters")]
    pub path_params_schema: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "JSON Schema object describing query parameters")]
    pub query_params_schema: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "JSON Schema object describing required/common headers")]
    pub headers_schema: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "JSON Schema object describing the request payload")]
    pub body_schema: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Example request body string")]
    pub example_body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "JSON Schema object describing expected responses")]
    pub response_schema: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Additional contract notes or gotchas")]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteRequestFormatParams {
    #[schemars(description = "Request format ID to delete (rf_...)")]
    pub id: String,
}
