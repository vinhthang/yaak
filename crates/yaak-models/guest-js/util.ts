import { ModelStoreData } from "./types";

export function newStoreData(): ModelStoreData {
  return {
    cookie_jar: {},
    environment: {},
    folder: {},
    graphql_introspection: {},
    grpc_connection: {},
    grpc_event: {},
    grpc_request: {},
    http_request: {},
    http_response: {},
    http_response_event: {},
    import_source: {},
    key_value: {},
    plugin: {},
    request_format: {},
    settings: {},
    sync_state: {},
    url_setting: {},
    website_collection: {},
    websocket_connection: {},
    websocket_event: {},
    websocket_request: {},
    workspace: {},
    workspace_meta: {},
  };
}
