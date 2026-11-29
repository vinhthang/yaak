CREATE TABLE IF NOT EXISTS settings (
    id                        TEXT PRIMARY KEY,
    model                     TEXT NOT NULL DEFAULT 'settings',
    created_at                TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at                TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    theme                     TEXT NOT NULL DEFAULT 'default',
    appearance                TEXT NOT NULL DEFAULT 'system',
    update_channel            TEXT NOT NULL DEFAULT 'stable',
    theme_dark                TEXT NOT NULL DEFAULT 'yaak-dark',
    theme_light               TEXT NOT NULL DEFAULT 'yaak-light',
    interface_font_size       INTEGER NOT NULL DEFAULT 15,
    interface_scale           REAL NOT NULL DEFAULT 1.0,
    editor_font_size          INTEGER NOT NULL DEFAULT 13,
    editor_soft_wrap          BOOLEAN NOT NULL DEFAULT TRUE,
    open_workspace_new_window BOOLEAN DEFAULT NULL,
    telemetry                 BOOLEAN DEFAULT TRUE,
    proxy                     TEXT,
    editor_keymap             TEXT NOT NULL DEFAULT 'codemirror',
    hide_window_controls      BOOLEAN NOT NULL DEFAULT FALSE,
    colored_methods           BOOLEAN DEFAULT FALSE,
    interface_font            TEXT,
    editor_font               TEXT,
    autoupdate                BOOLEAN NOT NULL DEFAULT TRUE,
    hide_license_badge        BOOLEAN DEFAULT FALSE,
    auto_download_updates     BOOLEAN DEFAULT TRUE,
    check_notifications       BOOLEAN NOT NULL DEFAULT TRUE,
    use_native_titlebar       BOOLEAN NOT NULL DEFAULT FALSE,
    client_certificates       TEXT NOT NULL DEFAULT '[]',
    hotkeys                   TEXT NOT NULL DEFAULT '{}',
    prompt_feedback           BOOLEAN NOT NULL DEFAULT TRUE,
    mcp_server_enabled        BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE TABLE IF NOT EXISTS workspaces (
    id                           TEXT PRIMARY KEY,
    model                        TEXT NOT NULL DEFAULT 'workspace',
    created_at                   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at                   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    deleted_at                   TIMESTAMP WITHOUT TIME ZONE,
    name                         TEXT NOT NULL,
    description                  TEXT NOT NULL DEFAULT '',
    variables                    TEXT NOT NULL DEFAULT '[]',
    setting_request_timeout      INTEGER NOT NULL DEFAULT 0,
    setting_validate_certificates BOOLEAN NOT NULL DEFAULT TRUE,
    setting_follow_redirects     BOOLEAN NOT NULL DEFAULT TRUE,
    encryption_key_challenge     TEXT,
    authentication               TEXT NOT NULL DEFAULT '{}',
    authentication_type          TEXT,
    headers                      TEXT NOT NULL DEFAULT '[]',
    setting_dns_overrides        TEXT NOT NULL DEFAULT '[]',
    setting_send_cookies         BOOLEAN NOT NULL DEFAULT TRUE,
    setting_store_cookies        BOOLEAN NOT NULL DEFAULT TRUE,
    setting_request_message_size INTEGER NOT NULL DEFAULT 67108864,
    setting_http_version         TEXT NOT NULL DEFAULT 'auto'
);

CREATE TABLE IF NOT EXISTS workspace_metas (
    id               TEXT PRIMARY KEY,
    model            TEXT NOT NULL DEFAULT 'workspace_meta',
    workspace_id     TEXT NOT NULL,
    created_at       TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at       TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    setting_sync_dir TEXT,
    encryption_key   TEXT
);

CREATE TABLE IF NOT EXISTS cookie_jars (
    id           TEXT PRIMARY KEY,
    model        TEXT NOT NULL DEFAULT 'cookie_jar',
    created_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    name         TEXT NOT NULL,
    cookies      TEXT NOT NULL DEFAULT '[]',
    workspace_id TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS environments (
    id            TEXT PRIMARY KEY,
    created_at    TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at    TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    deleted_at    TIMESTAMP WITHOUT TIME ZONE,
    workspace_id  TEXT NOT NULL,
    name          TEXT NOT NULL,
    variables     TEXT NOT NULL DEFAULT '[]',
    model         TEXT NOT NULL DEFAULT 'environment',
    public        BOOLEAN NOT NULL DEFAULT FALSE,
    color         TEXT,
    parent_model  TEXT NOT NULL DEFAULT 'workspace',
    parent_id     TEXT,
    sort_priority DOUBLE PRECISION NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS folders (
    id                           TEXT PRIMARY KEY,
    model                        TEXT NOT NULL DEFAULT 'folder',
    created_at                   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at                   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    deleted_at                   TIMESTAMP WITHOUT TIME ZONE,
    workspace_id                 TEXT NOT NULL,
    folder_id                    TEXT,
    name                         TEXT NOT NULL,
    sort_priority                DOUBLE PRECISION NOT NULL DEFAULT 0,
    description                  TEXT NOT NULL DEFAULT '',
    authentication               TEXT NOT NULL DEFAULT '{}',
    authentication_type          TEXT,
    headers                      TEXT NOT NULL DEFAULT '[]',
    setting_send_cookies         TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_store_cookies        TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_request_timeout      TEXT NOT NULL DEFAULT '{"enabled":false,"value":0}',
    setting_validate_certificates TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_follow_redirects     TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_request_message_size TEXT NOT NULL DEFAULT '{"enabled":false,"value":67108864}',
    setting_http_version         TEXT NOT NULL DEFAULT '{"enabled":false,"value":"auto"}'
);

CREATE TABLE IF NOT EXISTS http_requests (
    id                           TEXT PRIMARY KEY,
    model                        TEXT NOT NULL DEFAULT 'http_request',
    workspace_id                 TEXT NOT NULL,
    created_at                   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at                   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    deleted_at                   TIMESTAMP WITHOUT TIME ZONE,
    name                         TEXT NOT NULL,
    url                          TEXT NOT NULL,
    method                       TEXT NOT NULL,
    headers                      TEXT NOT NULL DEFAULT '[]',
    body_type                    TEXT,
    sort_priority                DOUBLE PRECISION NOT NULL DEFAULT 0,
    authentication               TEXT NOT NULL DEFAULT '{}',
    authentication_type          TEXT,
    folder_id                    TEXT,
    body                         TEXT NOT NULL DEFAULT '{}',
    url_parameters               TEXT NOT NULL DEFAULT '[]',
    description                  TEXT NOT NULL DEFAULT '',
    setting_send_cookies         TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_store_cookies        TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_request_timeout      TEXT NOT NULL DEFAULT '{"enabled":false,"value":0}',
    setting_validate_certificates TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_follow_redirects     TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_http_version         TEXT NOT NULL DEFAULT '{"enabled":false,"value":"auto"}'
);

CREATE TABLE IF NOT EXISTS http_responses (
    id                        TEXT PRIMARY KEY,
    model                     TEXT NOT NULL DEFAULT 'http_response',
    request_id                TEXT NOT NULL,
    workspace_id              TEXT NOT NULL,
    created_at                TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at                TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    deleted_at                TIMESTAMP WITHOUT TIME ZONE,
    elapsed                   INTEGER NOT NULL DEFAULT 0,
    status                    INTEGER NOT NULL DEFAULT 0,
    status_reason             TEXT,
    url                       TEXT NOT NULL,
    headers                   TEXT NOT NULL DEFAULT '[]',
    error                     TEXT,
    body_path                 TEXT,
    content_length            INTEGER,
    elapsed_headers           INTEGER NOT NULL DEFAULT 0,
    remote_addr               TEXT,
    version                   TEXT,
    state                     TEXT NOT NULL DEFAULT 'closed',
    request_headers           TEXT NOT NULL DEFAULT '[]',
    content_length_compressed INTEGER,
    request_content_length    INTEGER,
    elapsed_dns               INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS http_response_events (
    id           TEXT PRIMARY KEY,
    model        TEXT NOT NULL DEFAULT 'http_response_event',
    workspace_id TEXT NOT NULL,
    response_id  TEXT NOT NULL,
    created_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    event        TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS websocket_requests (
    id                           TEXT PRIMARY KEY,
    model                        TEXT NOT NULL DEFAULT 'websocket_request',
    workspace_id                 TEXT NOT NULL,
    folder_id                    TEXT,
    created_at                   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at                   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    deleted_at                   TIMESTAMP WITHOUT TIME ZONE,
    authentication               TEXT NOT NULL DEFAULT '{}',
    authentication_type          TEXT,
    description                  TEXT NOT NULL DEFAULT '',
    name                         TEXT NOT NULL DEFAULT '',
    url                          TEXT NOT NULL DEFAULT '',
    headers                      TEXT NOT NULL DEFAULT '[]',
    message                      TEXT NOT NULL DEFAULT '',
    sort_priority                DOUBLE PRECISION NOT NULL DEFAULT 0,
    url_parameters               TEXT NOT NULL DEFAULT '[]',
    setting_send_cookies         TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_store_cookies        TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_validate_certificates TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_request_message_size TEXT NOT NULL DEFAULT '{"enabled":false,"value":67108864}'
);

CREATE TABLE IF NOT EXISTS websocket_connections (
    id           TEXT PRIMARY KEY,
    model        TEXT NOT NULL DEFAULT 'websocket_connection',
    workspace_id TEXT NOT NULL,
    request_id   TEXT NOT NULL,
    created_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    url          TEXT NOT NULL,
    state        TEXT NOT NULL,
    status       INTEGER NOT NULL DEFAULT -1,
    error        TEXT,
    elapsed      INTEGER NOT NULL DEFAULT 0,
    headers      TEXT NOT NULL DEFAULT '{}'
);

CREATE TABLE IF NOT EXISTS websocket_events (
    id            TEXT PRIMARY KEY,
    model         TEXT NOT NULL DEFAULT 'websocket_event',
    workspace_id  TEXT NOT NULL,
    request_id    TEXT NOT NULL,
    connection_id TEXT NOT NULL,
    created_at    TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at    TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    is_server     BOOLEAN NOT NULL,
    message_type  TEXT NOT NULL,
    message       BYTEA NOT NULL
);

CREATE TABLE IF NOT EXISTS grpc_requests (
    id                           TEXT PRIMARY KEY,
    model                        TEXT NOT NULL DEFAULT 'grpc_request',
    workspace_id                 TEXT NOT NULL,
    folder_id                    TEXT,
    created_at                   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at                   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    name                         TEXT NOT NULL,
    sort_priority                DOUBLE PRECISION NOT NULL DEFAULT 0,
    url                          TEXT NOT NULL,
    service                      TEXT,
    method                       TEXT,
    message                      TEXT NOT NULL DEFAULT '',
    authentication               TEXT NOT NULL DEFAULT '{}',
    authentication_type          TEXT,
    metadata                     TEXT NOT NULL DEFAULT '[]',
    description                  TEXT NOT NULL DEFAULT '',
    setting_validate_certificates TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_request_message_size TEXT NOT NULL DEFAULT '{"enabled":false,"value":67108864}'
);

CREATE TABLE IF NOT EXISTS grpc_connections (
    id           TEXT PRIMARY KEY,
    model        TEXT NOT NULL DEFAULT 'grpc_connection',
    workspace_id TEXT NOT NULL,
    request_id   TEXT NOT NULL,
    created_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    url          TEXT NOT NULL,
    service      TEXT NOT NULL,
    method       TEXT NOT NULL,
    status       INTEGER NOT NULL DEFAULT -1,
    error        TEXT,
    elapsed      INTEGER NOT NULL DEFAULT 0,
    trailers     TEXT NOT NULL DEFAULT '{}',
    state        TEXT NOT NULL DEFAULT 'closed'
);

CREATE TABLE IF NOT EXISTS grpc_events (
    id            TEXT PRIMARY KEY,
    model         TEXT NOT NULL DEFAULT 'grpc_event',
    workspace_id  TEXT NOT NULL,
    request_id    TEXT NOT NULL,
    connection_id TEXT NOT NULL,
    created_at    TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at    TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    metadata      TEXT NOT NULL DEFAULT '{}',
    event_type    TEXT NOT NULL,
    status        INTEGER,
    error         TEXT,
    content       TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS graphql_introspections (
    id           TEXT PRIMARY KEY,
    model        TEXT NOT NULL DEFAULT 'graphql_introspection',
    created_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    workspace_id TEXT NOT NULL,
    request_id   TEXT,
    content      TEXT
);

CREATE TABLE IF NOT EXISTS plugins (
    id         TEXT PRIMARY KEY,
    model      TEXT NOT NULL DEFAULT 'plugin',
    created_at TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    checked_at TIMESTAMP WITHOUT TIME ZONE,
    enabled    BOOLEAN NOT NULL DEFAULT TRUE,
    directory  TEXT NOT NULL,
    url        TEXT,
    source     TEXT NOT NULL DEFAULT 'filesystem'
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_plugins_directory_unique ON plugins (directory);

CREATE TABLE IF NOT EXISTS sync_states (
    id           TEXT PRIMARY KEY,
    model        TEXT NOT NULL DEFAULT 'sync_state',
    workspace_id TEXT NOT NULL,
    created_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    flushed_at   TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    checksum     TEXT NOT NULL,
    model_id     TEXT NOT NULL,
    sync_dir     TEXT NOT NULL,
    rel_path     TEXT NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_sync_states_unique ON sync_states (workspace_id, model_id, sync_dir);

CREATE TABLE IF NOT EXISTS key_values (
    id         TEXT PRIMARY KEY,
    model      TEXT NOT NULL DEFAULT 'key_value',
    created_at TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    deleted_at TIMESTAMP WITHOUT TIME ZONE,
    namespace  TEXT NOT NULL,
    key        TEXT NOT NULL,
    value      TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS plugin_key_values (
    model       TEXT NOT NULL DEFAULT 'plugin_key_value',
    created_at  TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at  TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    deleted_at  TIMESTAMP WITHOUT TIME ZONE,
    plugin_name TEXT NOT NULL,
    key         TEXT NOT NULL,
    value       TEXT NOT NULL,
    PRIMARY KEY (plugin_name, key)
);

CREATE TABLE IF NOT EXISTS import_sources (
    id               TEXT PRIMARY KEY,
    model            TEXT NOT NULL DEFAULT 'import_source',
    created_at       TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at       TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    workspace_id     TEXT NOT NULL,
    importer         TEXT NOT NULL,
    origin           TEXT NOT NULL,
    origin_label     TEXT NOT NULL,
    last_imported_at TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC')
);

CREATE TABLE IF NOT EXISTS import_source_resources (
    model            TEXT NOT NULL DEFAULT 'import_source_resource',
    created_at       TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at       TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    import_source_id TEXT NOT NULL,
    source_key       TEXT NOT NULL,
    model_type       TEXT NOT NULL,
    model_id         TEXT,
    content_hash     TEXT,
    PRIMARY KEY (import_source_id, source_key)
);

CREATE TABLE IF NOT EXISTS model_changes (
    id            BIGSERIAL PRIMARY KEY,
    model         TEXT NOT NULL,
    model_id      TEXT NOT NULL,
    change        TEXT NOT NULL,
    update_source TEXT NOT NULL,
    payload       TEXT NOT NULL,
    created_at    TEXT NOT NULL DEFAULT to_char(NOW() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS.MS')
);

CREATE INDEX IF NOT EXISTS idx_model_changes_created_at ON model_changes (created_at);

CREATE TABLE IF NOT EXISTS body_chunks (
    id          TEXT PRIMARY KEY,
    body_id     TEXT NOT NULL,
    chunk_index INTEGER NOT NULL,
    data        BYTEA NOT NULL,
    created_at  TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    UNIQUE (body_id, chunk_index)
);

CREATE INDEX IF NOT EXISTS idx_body_chunks_body_id ON body_chunks (body_id, chunk_index);
