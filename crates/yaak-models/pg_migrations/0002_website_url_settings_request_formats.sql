CREATE TABLE IF NOT EXISTS website_collections (
    id                     TEXT PRIMARY KEY,
    model                  TEXT NOT NULL DEFAULT 'website_collection',
    created_at             TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at             TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    workspace_id           TEXT NOT NULL,
    domain_pattern         TEXT NOT NULL,
    base_url               TEXT NOT NULL DEFAULT '',
    site_name              TEXT NOT NULL DEFAULT '',
    default_environment_id TEXT,
    description            TEXT NOT NULL DEFAULT '',
    UNIQUE (workspace_id, domain_pattern)
);

CREATE INDEX IF NOT EXISTS idx_website_collections_workspace ON website_collections (workspace_id);

CREATE TABLE IF NOT EXISTS url_settings (
    id                            TEXT PRIMARY KEY,
    model                         TEXT NOT NULL DEFAULT 'url_setting',
    created_at                    TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at                    TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    workspace_id                  TEXT NOT NULL,
    url_pattern                   TEXT NOT NULL,
    enabled                       BOOLEAN NOT NULL DEFAULT TRUE,
    authentication                TEXT NOT NULL DEFAULT '{}',
    authentication_type           TEXT,
    headers                       TEXT NOT NULL DEFAULT '[]',
    setting_validate_certificates TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_follow_redirects      TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_request_timeout       TEXT NOT NULL DEFAULT '{"enabled":false,"value":0}',
    setting_send_cookies          TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_store_cookies         TEXT NOT NULL DEFAULT '{"enabled":false,"value":true}',
    setting_http_version          TEXT NOT NULL DEFAULT '{"enabled":false,"value":"auto"}',
    default_environment_id        TEXT,
    description                   TEXT NOT NULL DEFAULT '',
    UNIQUE (workspace_id, url_pattern)
);

CREATE INDEX IF NOT EXISTS idx_url_settings_workspace ON url_settings (workspace_id);

CREATE TABLE IF NOT EXISTS request_formats (
    id                  TEXT PRIMARY KEY,
    model               TEXT NOT NULL DEFAULT 'request_format',
    created_at          TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    updated_at          TIMESTAMP WITHOUT TIME ZONE NOT NULL DEFAULT (NOW() AT TIME ZONE 'UTC'),
    workspace_id        TEXT NOT NULL,
    request_id          TEXT,
    method              TEXT NOT NULL,
    url_template        TEXT NOT NULL,
    summary             TEXT NOT NULL DEFAULT '',
    content_type        TEXT,
    path_params_schema  TEXT NOT NULL DEFAULT '{}',
    query_params_schema TEXT NOT NULL DEFAULT '{}',
    headers_schema      TEXT NOT NULL DEFAULT '{}',
    body_schema         TEXT NOT NULL DEFAULT '{}',
    example_body        TEXT,
    response_schema     TEXT NOT NULL DEFAULT '{}',
    notes               TEXT NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS idx_request_formats_workspace ON request_formats (workspace_id);
CREATE INDEX IF NOT EXISTS idx_request_formats_request_id ON request_formats (workspace_id, request_id);
CREATE INDEX IF NOT EXISTS idx_request_formats_method_url ON request_formats (workspace_id, method, url_template);
