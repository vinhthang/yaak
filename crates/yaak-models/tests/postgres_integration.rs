#![cfg(feature = "postgres-integration-tests")]

use serde_json::json;
use std::collections::BTreeMap;
use yaak_models::blob_manager::{BODY_CHUNK_SIZE, BodyChunk, BodyChunkWriter};
use yaak_models::models::{
    Environment, EnvironmentVariable, Folder, HttpRequest, HttpRequestHeader, HttpResponse,
    HttpResponseState, InheritedBoolSetting, InheritedIntSetting, RequestFormat, Settings,
    UrlSetting, WebsiteCollection, WebsocketConnection, WebsocketConnectionState, WebsocketEvent,
    WebsocketEventType, WebsocketRequest, Workspace,
};
use yaak_models::util::{ModelChangeEvent, UpdateSource, generate_prefixed_id};
use yaak_models::{PostgresConfig, init_postgres};

fn test_pg_config() -> PostgresConfig {
    let url = std::env::var("YAAK_TEST_POSTGRES_URL").expect(
        "YAAK_TEST_POSTGRES_URL must be set when running --features postgres-integration-tests",
    );
    PostgresConfig::new(url)
}

#[test]
fn postgres_full_schema_roundtrip_upsert_blobs_and_catalog() {
    let cfg = test_pg_config();
    let (qm, bm, _rx) = init_postgres(&cfg).expect("init_postgres failed");
    assert!(qm.is_postgres());
    assert!(bm.is_postgres());

    // Re-running init_postgres is idempotent.
    let (qm2, _bm2, _rx2) = init_postgres(&cfg).expect("second init_postgres failed");
    drop(qm2);

    let suffix = generate_prefixed_id("pgt");
    let source = UpdateSource::Sync;

    let (workspace, env_base, env_stage, req, rs, col, rule, fmt) = qm
        .with_tx(|tx| {
            // 1. Settings f32 roundtrip
            let mut settings = tx.get_settings();
            settings.interface_scale = 1.25;
            let saved_settings = tx.upsert_settings(&settings, &source)?;
            assert!((saved_settings.interface_scale - 1.25).abs() < f32::EPSILON);

            // 2. Workspace
            let wk = tx.upsert_workspace(
                &Workspace {
                    name: format!("PG Test {suffix}"),
                    setting_validate_certificates: true,
                    setting_request_timeout: 5000,
                    headers: vec![HttpRequestHeader {
                        enabled: true,
                        name: "X-Workspace".to_string(),
                        value: "wk-val".to_string(),
                        id: None,
                    }],
                    ..Default::default()
                },
                &source,
            )?;

            // 3. Environments (sort_priority f64)
            let base = tx.ensure_base_environment(&wk.id)?;
            let stage = tx.upsert_environment(
                &Environment {
                    workspace_id: wk.id.clone(),
                    name: "Staging PG".to_string(),
                    parent_model: "environment".to_string(),
                    parent_id: Some(base.id.clone()),
                    sort_priority: 12.5,
                    variables: vec![EnvironmentVariable {
                        enabled: true,
                        name: "api_host".to_string(),
                        value: "api.example.com".to_string(),
                        id: None,
                    }],
                    ..Default::default()
                },
                &source,
            )?;

            // 4. Folder + HttpRequest
            let folder = tx.upsert_folder(
                &Folder {
                    workspace_id: wk.id.clone(),
                    name: "V1".to_string(),
                    ..Default::default()
                },
                &source,
            )?;
            let req = tx.upsert_http_request(
                &HttpRequest {
                    workspace_id: wk.id.clone(),
                    folder_id: Some(folder.id.clone()),
                    name: "List Items".to_string(),
                    method: "GET".to_string(),
                    url: format!("https://api.example.com/v1/{suffix}/items"),
                    ..Default::default()
                },
                &source,
            )?;

            // 5. HttpResponse + WebSocket binary event (BYTEA) + PluginKeyValue upsert
            let rs = tx.upsert_http_response(
                &HttpResponse {
                    workspace_id: wk.id.clone(),
                    request_id: req.id.clone(),
                    status: 200,
                    state: HttpResponseState::Closed,
                    body_path: Some(format!("blob://rs_dummy_{suffix}")),
                    ..Default::default()
                },
                &source,
                &bm,
            )?;

            let ws_req = tx.upsert_websocket_request(
                &WebsocketRequest {
                    workspace_id: wk.id.clone(),
                    name: "WS Stream".to_string(),
                    url: "wss://api.example.com/ws".to_string(),
                    ..Default::default()
                },
                &source,
            )?;
            let ws_conn = tx.upsert_websocket_connection(
                &WebsocketConnection {
                    workspace_id: wk.id.clone(),
                    request_id: ws_req.id.clone(),
                    url: ws_req.url.clone(),
                    state: WebsocketConnectionState::Connected,
                    status: 101,
                    ..Default::default()
                },
                &source,
            )?;
            tx.upsert_websocket_event(
                &WebsocketEvent {
                    workspace_id: wk.id.clone(),
                    request_id: ws_req.id.clone(),
                    connection_id: ws_conn.id.clone(),
                    is_server: true,
                    message_type: WebsocketEventType::Binary,
                    message: vec![0x00, 0xFF, 0x42, 0x99],
                    ..Default::default()
                },
                &source,
            )?;

            let (_pkv, created1) = tx.set_plugin_key_value(&format!("plugin_{suffix}"), "k1", "v1");
            assert!(created1);
            let (pkv2, created2) = tx.set_plugin_key_value(&format!("plugin_{suffix}"), "k1", "v2");
            assert!(!created2);
            assert_eq!(pkv2.value, "v2");

            // 6. WebsiteCollection + UrlSetting + RequestFormat
            let col = tx.upsert_website_collection(
                &WebsiteCollection {
                    workspace_id: wk.id.clone(),
                    domain_pattern: format!("{suffix}.example.com"),
                    base_url: format!("https://{suffix}.example.com"),
                    site_name: "Example API".to_string(),
                    default_environment_id: Some(stage.id.clone()),
                    ..Default::default()
                },
                &source,
            )?;

            let mut auth_map = BTreeMap::new();
            auth_map.insert("token".to_string(), json!("secret-tok"));
            let rule = tx.upsert_url_setting(
                &UrlSetting {
                    workspace_id: wk.id.clone(),
                    url_pattern: format!("https://api.example.com/v1/{suffix}/*"),
                    authentication_type: Some("bearer".to_string()),
                    authentication: auth_map,
                    headers: vec![HttpRequestHeader {
                        enabled: true,
                        name: "X-Url-Rule".to_string(),
                        value: "matched".to_string(),
                        id: None,
                    }],
                    setting_validate_certificates: InheritedBoolSetting {
                        enabled: true,
                        value: false,
                    },
                    setting_request_timeout: InheritedIntSetting { enabled: true, value: 1234 },
                    default_environment_id: Some(stage.id.clone()),
                    ..Default::default()
                },
                &source,
            )?;

            let fmt = tx.upsert_request_format(
                &RequestFormat {
                    workspace_id: wk.id.clone(),
                    request_id: Some(req.id.clone()),
                    method: "GET".to_string(),
                    url_template: format!("https://api.example.com/v1/{suffix}/items"),
                    summary: "List items".to_string(),
                    ..Default::default()
                },
                &source,
            )?;

            Ok::<_, yaak_models::error::Error>((wk, base, stage, req, rs, col, rule, fmt))
        })
        .expect("transaction failed");

    // Check xmax=0 upsert update behavior (created = false) & model_changes cursor.
    let updated_fmt = qm
        .with_tx(|tx| {
            tx.upsert_request_format(
                &RequestFormat { summary: "Updated summary".to_string(), ..fmt.clone() },
                &source,
            )
        })
        .expect("update request_format failed");
    assert_eq!(updated_fmt.id, fmt.id);

    let db = qm.connect();
    let changes = db.list_model_changes_after(0, 500).expect("list_model_changes_after");
    let matching: Vec<_> = changes.into_iter().filter(|c| c.payload.model.id() == fmt.id).collect();
    assert_eq!(matching.len(), 2);
    assert!(matches!(matching[0].payload.change, ModelChangeEvent::Upsert { created: true }));
    assert!(matches!(matching[1].payload.change, ModelChangeEvent::Upsert { created: false }));

    // Verify URL setting & collection resolution against Postgres.
    let resolved_auth = db.resolve_auth_for_http_request(&req).unwrap();
    assert_eq!(resolved_auth.0.as_deref(), Some("bearer"));
    assert_eq!(resolved_auth.2, rule.id);

    let resolved_settings = db.resolve_settings_for_http_request(&req).unwrap();
    assert!(!resolved_settings.validate_certificates.value);
    assert_eq!(resolved_settings.request_timeout.value, 1234);

    let resolved_env = db.resolve_default_environment_for_url(&workspace.id, &[&req.url]).unwrap();
    assert_eq!(resolved_env.as_deref(), Some(env_stage.id.as_str()));

    let matched_cols =
        db.resolve_collections_for_url(&format!("https://{suffix}.example.com/v1/ping")).unwrap();
    assert_eq!(matched_cols.first().map(|c| c.collection.id.as_str()), Some(col.id.as_str()));

    let found_fmts =
        db.find_request_formats_by_url(Some(&workspace.id), Some("GET"), &req.url).unwrap();
    assert_eq!(found_fmts.len(), 1);
    assert_eq!(found_fmts[0].summary, "Updated summary");

    // Verify cancel_pending_* updates run cleanly on Postgres.
    drop(db);
    qm.with_tx(|tx| {
        tx.cancel_pending_http_responses()?;
        tx.cancel_pending_websocket_connections()?;
        tx.cancel_pending_grpc_connections()?;
        Ok::<_, yaak_models::error::Error>(())
    })
    .unwrap();

    // Verify BlobManager on Postgres (including > chunked read_range + delete).
    let body_id = format!("pg_body_{suffix}");
    let payload: Vec<u8> = (0..(BODY_CHUNK_SIZE + 17)).map(|i| (i % 251) as u8).collect();
    let mut writer = BodyChunkWriter::new(bm.clone(), &body_id);
    writer.write(&payload).unwrap();
    assert_eq!(writer.finish().unwrap(), payload.len());
    let bctx = bm.connect();
    assert_eq!(bctx.get_body_size(&body_id).unwrap(), payload.len());
    assert_eq!(
        bctx.read_range(&body_id, BODY_CHUNK_SIZE as u64 - 5, 10).unwrap(),
        &payload[BODY_CHUNK_SIZE - 5..BODY_CHUNK_SIZE + 5]
    );
    drop(bctx);
    bm.with_tx(|b| b.delete_chunks(&body_id)).unwrap();
    assert!(!bm.connect().body_exists(&body_id).unwrap());

    // Cleanup workspace & plugin kv + assert cascade removed catalog rows.
    let _ = env_base;
    let _ = rs;
    qm.with_tx(|tx| {
        tx.delete_plugin_key_value(&format!("plugin_{suffix}"), "k1")?;
        tx.delete_workspace(&workspace, &source, &bm)?;
        Ok::<_, yaak_models::error::Error>(())
    })
    .unwrap();

    let db = qm.connect();
    assert!(db.list_website_collections(&workspace.id).unwrap().is_empty());
    assert!(db.list_url_settings(&workspace.id).unwrap().is_empty());
    assert!(db.list_request_formats(&workspace.id).unwrap().is_empty());

    let _unused: Option<BodyChunk> = None;
    let _unused2: Option<Settings> = None;
}

#[tokio::test]
async fn postgres_manager_works_inside_active_tokio_runtime() {
    let cfg = test_pg_config();
    let suffix = format!(
        "tokio_{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    );
    let source = UpdateSource::Sync;

    let (qm, bm, _rx) = init_postgres(&cfg).expect("init_postgres in tokio");

    // 1. Committed transaction
    let wk = qm
        .with_tx(|tx| {
            tx.upsert_workspace(
                &Workspace { name: format!("Tokio PG {suffix}"), ..Default::default() },
                &source,
            )
        })
        .expect("with_tx commit inside tokio");

    assert_eq!(qm.connect().get_workspace(&wk.id).unwrap().name, format!("Tokio PG {suffix}"));

    // 2. Rolled-back transaction on Err + cleanup
    let res: std::result::Result<(), yaak_models::error::Error> = qm.with_tx(|tx| {
        tx.upsert_workspace(
            &Workspace { name: format!("RolledBack {suffix}"), ..Default::default() },
            &source,
        )?;
        Err(yaak_models::error::Error::GenericError("intentional rollback".to_string()))
    });
    assert!(res.is_err());

    qm.with_tx(|tx| tx.delete_workspace(&wk, &source, &bm)).unwrap();

    // Explicitly drop managers inside Tokio runtime to exercise Drop paths.
    drop(bm);
    drop(qm);
}
