#![cfg(feature = "postgres-integration-tests")]

use assert_cmd::Command;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use tempfile::TempDir;
use yaak_models::blob_manager::BodyChunk;
use yaak_models::init_standalone;
use yaak_models::models::{Environment, EnvironmentVariable, HttpRequest, HttpResponse, Workspace};
use yaak_models::util::UpdateSource;
use yaak_models::{PostgresConfig, init_postgres};

fn test_postgres_url() -> String {
    std::env::var("YAAK_TEST_POSTGRES_URL").unwrap_or_else(|_| {
        panic!(
            "YAAK_TEST_POSTGRES_URL must be set when running --features postgres-integration-tests"
        )
    })
}

#[test]
fn cli_yaak_toml_migrate_sqlite_and_http_blob_storage_with_postgres() {
    let pg_url = test_postgres_url();
    let dir = TempDir::new().unwrap();

    // 1. Seed a standalone source SQLite + blobs database
    let src_db = dir.path().join("source.sqlite");
    let src_blobs = dir.path().join("source-blobs.sqlite");
    let (src_qm, src_bm, _rx) = init_standalone(&src_db, &src_blobs).unwrap();

    // Spin up a local one-shot TCP echo server
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let echo_url = format!("http://{addr}/v1/items/item-42");
    let server_handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = [0u8; 4096];
            let n = stream.read(&mut req_buf).unwrap_or(0);
            let req_text = String::from_utf8_lossy(&req_buf[..n]).to_string();
            let resp_body = br#"{"status":"ok","via":"postgres"}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                resp_body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
            let _ = stream.write_all(resp_body);
            req_text
        } else {
            String::new()
        }
    });

    let unique_wk_id = format!("wk_pgcli_{}", std::process::id());
    let unique_rq_id = format!("rq_pgcli_{}", std::process::id());
    let (wk_id, rq_id, env_id) = src_qm
        .with_tx(|tx| {
            let src = &UpdateSource::Sync;
            let wk = tx.upsert_workspace(
                &Workspace {
                    id: unique_wk_id.clone(),
                    name: format!("PG CLI Test {}", std::process::id()),
                    ..Default::default()
                },
                src,
            )?;
            let base = tx.ensure_base_environment(&wk.id)?;
            let sub_env = tx.upsert_environment(
                &Environment {
                    workspace_id: wk.id.clone(),
                    name: "CI".into(),
                    parent_model: "environment".into(),
                    parent_id: Some(base.id),
                    variables: vec![
                        EnvironmentVariable {
                            enabled: true,
                            name: "api_user".into(),
                            value: "svc-user".into(),
                            ..Default::default()
                        },
                        EnvironmentVariable {
                            enabled: true,
                            name: "api_pass".into(),
                            value: "svc-pass".into(),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                src,
            )?;

            let mut auth = BTreeMap::new();
            auth.insert("username".into(), json!("${[ api_user ]}"));
            auth.insert("password".into(), json!("${[ api_pass ]}"));

            let req = tx.upsert_http_request(
                &HttpRequest {
                    id: unique_rq_id.clone(),
                    workspace_id: wk.id.clone(),
                    name: "Get Item".into(),
                    method: "GET".into(),
                    url: echo_url.clone(),
                    authentication_type: Some("basic".into()),
                    authentication: auth,
                    ..Default::default()
                },
                src,
            )?;

            let resp = tx.upsert_http_response(
                &HttpResponse {
                    id: format!("rs_hist_{}", std::process::id()),
                    workspace_id: wk.id.clone(),
                    request_id: req.id.clone(),
                    body_path: Some(format!("blob://rs_hist_{}", std::process::id())),
                    ..Default::default()
                },
                src,
                &src_bm,
            )?;
            src_bm.with_tx(|btx| {
                btx.insert_chunk(&BodyChunk::new(&resp.id, 0, b"historical-body".to_vec()))
            })?;

            Ok::<_, yaak_models::error::Error>((wk.id, req.id, sub_env.id))
        })
        .unwrap();

    // 2. Write yaak.toml in data_dir referencing an env var placeholder
    let data_dir = dir.path().join("pg-data");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::write(
        data_dir.join("yaak.toml"),
        "[database]\nbackend = \"postgres\"\nurl = \"${TEST_PG_DSN}\"\nmax_connections = 8\nmin_idle = 1\n",
    )
    .unwrap();

    // 3. Migrate SQLite -> Postgres via CLI (`yaak db migrate-sqlite`)
    let migrate_assert = Command::cargo_bin("yaak")
        .unwrap()
        .env("TEST_PG_DSN", &pg_url)
        .env_remove("YAAK_DATABASE_URL")
        .args([
            "--data-dir",
            data_dir.to_str().unwrap(),
            "db",
            "migrate-sqlite",
            "--from",
            src_db.to_str().unwrap(),
            "--blobs",
            src_blobs.to_str().unwrap(),
            "--workspace",
            &wk_id,
            "--infer-url-settings",
            "--infer-formats",
        ])
        .assert()
        .success();
    let migrate_stdout = String::from_utf8_lossy(&migrate_assert.get_output().stdout);
    assert!(migrate_stdout.contains("Migrated 1 workspace(s)"), "{migrate_stdout}");

    // 4. Verify `yaak db status --json`
    let status_out = Command::cargo_bin("yaak")
        .unwrap()
        .env("TEST_PG_DSN", &pg_url)
        .env_remove("YAAK_DATABASE_URL")
        .args([
            "--data-dir",
            data_dir.to_str().unwrap(),
            "db",
            "status",
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let status_json: Value = serde_json::from_slice(&status_out).unwrap();
    assert_eq!(status_json["backend"], "postgres");
    assert!(status_json["counts"]["workspaces"].as_u64().unwrap() >= 1);
    assert!(status_json["counts"]["urlSettings"].as_u64().unwrap() >= 1);
    assert!(status_json["counts"]["requestFormats"].as_u64().unwrap() >= 1);

    // 5. Execute live HTTP send backed by Postgres and confirm `blob://` storage + `yaak response body`
    Command::cargo_bin("yaak")
        .unwrap()
        .env("TEST_PG_DSN", &pg_url)
        .env_remove("YAAK_DATABASE_URL")
        .args([
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--environment",
            &env_id,
            "send",
            &rq_id,
        ])
        .assert()
        .success();

    let captured_http = server_handle.join().unwrap().to_lowercase();
    assert!(
        captured_http.contains("authorization: basic "),
        "expected templated basic auth: {captured_http}"
    );

    let body_out = Command::cargo_bin("yaak")
        .unwrap()
        .env("TEST_PG_DSN", &pg_url)
        .env_remove("YAAK_DATABASE_URL")
        .args([
            "--data-dir",
            data_dir.to_str().unwrap(),
            "response",
            "body",
            &rq_id,
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(body_out, br#"{"status":"ok","via":"postgres"}"#);

    // Verify historical blob + live blob:// path in Postgres directly, then clean up test workspace
    let (pg_qm, pg_bm, _rx) = init_postgres(&PostgresConfig::new(&pg_url)).unwrap();
    {
        let db = pg_qm.connect();
        let hist_id = format!("rs_hist_{}", std::process::id());
        assert_eq!(
            String::from_utf8(pg_bm.connect().read_range(&hist_id, 0, 1024).unwrap()).unwrap(),
            "historical-body"
        );
        let latest = db.list_http_responses_for_request(&rq_id, Some(1)).unwrap();
        assert_eq!(latest.len(), 1);
        assert_eq!(
            latest[0].body_path.as_deref(),
            Some(format!("blob://{}", latest[0].id).as_str())
        );
    }
    pg_qm.with_tx(|tx| tx.delete_workspace_by_id(&wk_id, &UpdateSource::Sync, &pg_bm)).unwrap();
}
