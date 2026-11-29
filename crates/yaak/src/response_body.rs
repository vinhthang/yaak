//! Reading response bodies back out, by response id.
//!
//! Plugins only ever name a response. Where its bytes actually live — files the
//! engine wrote under `<data dir>/responses/<id>` today, blob rows later — is
//! behind [`ResponseBodyStore`], so moving the bytes is a change to this file
//! and nothing a plugin can see.
//!
//! Only saved responses are reachable by id. A send that saved nothing hands
//! its body back with the reply instead, which is the only copy of it there is.

use crate::error::Result;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use yaak_models::blob_manager::BlobManager;
use yaak_models::models::{HttpResponse, HttpResponseState};
use yaak_models::query_manager::QueryManager;

pub const BLOB_BODY_PREFIX: &str = "blob://";

/// The most bytes one read will hand back, however much was asked for.
///
/// A chunk is buffered whole and, on the desktop transport, base64'd into a
/// single WebSocket frame, so an unbounded request is a way to make the host
/// allocate on a plugin's say-so.
pub const MAX_CHUNK_BYTES: u64 = 8 * 1024 * 1024;

/// What a stored body is, without reading any of it.
#[derive(Debug, Clone, Default)]
pub struct ResponseBodyInfo {
    /// Bytes actually stored, which is not necessarily what `Content-Length`
    /// claimed. Zero when the response has no body.
    pub content_length: u64,
    /// The response's `Content-Type` header, verbatim.
    pub content_type: Option<String>,
    /// Whether the response has finished arriving, so `content_length` is
    /// final. A body still being written grows past it.
    pub complete: bool,
}

/// Somewhere response bodies can be read from, a window at a time.
///
/// Reads are repeatable — the bytes are durable, so nothing is consumed by
/// looking at it.
pub trait ResponseBodyStore {
    fn info(&self, response_id: &str) -> Result<ResponseBodyInfo>;

    /// Bytes `[offset, offset + length)`, clamped to what is there. A short
    /// read means the body ended.
    fn read_chunk(&self, response_id: &str, offset: u64, length: u64) -> Result<Vec<u8>>;
}

/// The desktop and CLI store: the database says where the file is, and the
/// filesystem holds it.
pub struct FileResponseBodyStore<'a> {
    query_manager: &'a QueryManager,
}

impl<'a> FileResponseBodyStore<'a> {
    pub fn new(query_manager: &'a QueryManager) -> Self {
        Self { query_manager }
    }

    /// The file backing a response, or `None` when it stored no body.
    ///
    /// Only responses the store knows about are reachable here. A send with no
    /// request behind it never reaches the store at all, and its bytes come
    /// back from the send instead — see `SendHttpRequestResponse::body`.
    fn body_path(&self, response_id: &str) -> Result<Option<String>> {
        Ok(self.query_manager.connect().get_http_response(response_id)?.body_path)
    }

    pub fn has_stored_body(&self, response_id: &str) -> Result<bool> {
        Ok(self.body_path(response_id)?.is_some())
    }
}

/// Read an entire stored response body across [`MAX_CHUNK_BYTES`] chunks.
pub fn read_all_bytes(store: &impl ResponseBodyStore, response_id: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut offset = 0u64;
    loop {
        let chunk = store.read_chunk(response_id, offset, MAX_CHUNK_BYTES)?;
        if chunk.is_empty() {
            break;
        }
        offset += chunk.len() as u64;
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Read the raw body bytes from a completed send result without truncating at [`MAX_CHUNK_BYTES`].
pub fn sent_response_bytes(
    store: &FileResponseBodyStore<'_>,
    response_id: &str,
    body: crate::send::ResponseBody,
) -> Option<Vec<u8>> {
    match body {
        crate::send::ResponseBody::Returned(bytes) => Some(bytes),
        crate::send::ResponseBody::Stored => {
            if store.has_stored_body(response_id).ok()? {
                read_all_bytes(store, response_id).ok()
            } else {
                None
            }
        }
        crate::send::ResponseBody::Streamed => None,
    }
}

/// The desktop and CLI store: reads files from disk, or `blob://<id>` payloads from `BlobManager`
/// when running with PostgreSQL response body storage.
pub struct StorageResponseBodyStore<'a> {
    query_manager: &'a QueryManager,
    blob_manager: &'a BlobManager,
}

impl<'a> StorageResponseBodyStore<'a> {
    pub fn new(query_manager: &'a QueryManager, blob_manager: &'a BlobManager) -> Self {
        Self { query_manager, blob_manager }
    }

    pub fn has_stored_body(&self, response_id: &str) -> Result<bool> {
        Ok(self.query_manager.connect().get_http_response(response_id)?.body_path.is_some())
    }
}

fn response_info_from_model(
    response: &HttpResponse,
    blob_manager: Option<&BlobManager>,
) -> Result<ResponseBodyInfo> {
    let content_type = response
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-type"))
        .map(|h| h.value.clone());

    let content_length = match response.body_path.as_deref() {
        Some(path) if path.starts_with(BLOB_BODY_PREFIX) => {
            let body_id = &path[BLOB_BODY_PREFIX.len()..];
            match blob_manager {
                Some(bm) => bm.connect().get_body_size(body_id)? as u64,
                None => 0,
            }
        }
        Some(path) => std::fs::metadata(path)?.len(),
        None => 0,
    };

    Ok(ResponseBodyInfo {
        content_length,
        content_type,
        // Closed is the one terminal state: success, error, and cancel all end there.
        complete: matches!(response.state, HttpResponseState::Closed),
    })
}

fn read_chunk_from_path(
    body_path: Option<&str>,
    blob_manager: Option<&BlobManager>,
    offset: u64,
    length: u64,
) -> Result<Vec<u8>> {
    let Some(path) = body_path else {
        return Ok(Vec::new());
    };
    let length = length.min(MAX_CHUNK_BYTES);
    if length == 0 {
        return Ok(Vec::new());
    }
    if let Some(body_id) = path.strip_prefix(BLOB_BODY_PREFIX) {
        return match blob_manager {
            Some(bm) => Ok(bm.connect().read_range(body_id, offset, length)?),
            None => Ok(Vec::new()),
        };
    }

    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::new();
    file.take(length).read_to_end(&mut buf)?;
    Ok(buf)
}

impl ResponseBodyStore for StorageResponseBodyStore<'_> {
    fn info(&self, response_id: &str) -> Result<ResponseBodyInfo> {
        let response = self.query_manager.connect().get_http_response(response_id)?;
        response_info_from_model(&response, Some(self.blob_manager))
    }

    fn read_chunk(&self, response_id: &str, offset: u64, length: u64) -> Result<Vec<u8>> {
        let response = self.query_manager.connect().get_http_response(response_id)?;
        read_chunk_from_path(response.body_path.as_deref(), Some(self.blob_manager), offset, length)
    }
}

/// Read the raw body bytes from a completed send result using `StorageResponseBodyStore`.
pub fn read_sent_response_bytes(
    store: &StorageResponseBodyStore<'_>,
    response_id: &str,
    body: crate::send::ResponseBody,
) -> Option<Vec<u8>> {
    match body {
        crate::send::ResponseBody::Returned(bytes) => Some(bytes),
        crate::send::ResponseBody::Stored => {
            if store.has_stored_body(response_id).ok()? {
                read_all_bytes(store, response_id).ok()
            } else {
                None
            }
        }
        crate::send::ResponseBody::Streamed => None,
    }
}

impl ResponseBodyStore for FileResponseBodyStore<'_> {
    fn info(&self, response_id: &str) -> Result<ResponseBodyInfo> {
        let response = self.query_manager.connect().get_http_response(response_id)?;
        response_info_from_model(&response, None)
    }

    fn read_chunk(&self, response_id: &str, offset: u64, length: u64) -> Result<Vec<u8>> {
        let path = self.body_path(response_id)?;
        read_chunk_from_path(path.as_deref(), None, offset, length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;
    use yaak_models::models::{HttpRequest, HttpResponse, HttpResponseHeader, Workspace};
    use yaak_models::util::UpdateSource;

    fn seed(body: Option<&[u8]>) -> (QueryManager, TempDir, String) {
        let temp_dir = TempDir::new().unwrap();
        let (query_manager, blob_manager, _rx) = yaak_models::init_standalone(
            &temp_dir.path().join("db.sqlite"),
            &temp_dir.path().join("blobs.sqlite"),
        )
        .unwrap();

        query_manager
            .with_tx(|tx| {
                tx.upsert_workspace(
                    &Workspace { id: "wk_test".to_string(), ..Default::default() },
                    &UpdateSource::Sync,
                )
            })
            .unwrap();

        query_manager
            .with_tx(|tx| {
                tx.upsert_http_request(
                    &HttpRequest {
                        id: "rq_test".to_string(),
                        workspace_id: "wk_test".to_string(),
                        ..Default::default()
                    },
                    &UpdateSource::Sync,
                )
            })
            .unwrap();

        let body_path = body.map(|bytes| {
            let path = temp_dir.path().join("body");
            let mut f = std::fs::File::create(&path).unwrap();
            f.write_all(bytes).unwrap();
            path.to_string_lossy().to_string()
        });

        let response = query_manager
            .with_tx(|tx| {
                tx.upsert_http_response(
                    &HttpResponse {
                        workspace_id: "wk_test".to_string(),
                        request_id: "rq_test".to_string(),
                        body_path,
                        headers: vec![HttpResponseHeader {
                            name: "Content-Type".to_string(),
                            value: "application/json; charset=utf-8".to_string(),
                        }],
                        ..Default::default()
                    },
                    &UpdateSource::Sync,
                    &blob_manager,
                )
            })
            .unwrap();

        let id = response.id.clone();
        (query_manager, temp_dir, id)
    }

    #[test]
    fn info_reports_stored_size_and_content_type() {
        let (qm, _tmp, id) = seed(Some(b"hello world"));
        let info = FileResponseBodyStore::new(&qm).info(&id).unwrap();
        assert_eq!(info.content_length, 11);
        assert_eq!(info.content_type.as_deref(), Some("application/json; charset=utf-8"));
    }

    #[test]
    fn chunks_cover_the_body_and_stop_short_at_the_end() {
        let (qm, _tmp, id) = seed(Some(b"hello world"));
        let store = FileResponseBodyStore::new(&qm);
        assert_eq!(store.read_chunk(&id, 0, 5).unwrap(), b"hello");
        assert_eq!(store.read_chunk(&id, 6, 100).unwrap(), b"world");
        assert!(store.read_chunk(&id, 11, 100).unwrap().is_empty());
        // Reading the same window twice gives the same bytes; nothing is consumed.
        assert_eq!(store.read_chunk(&id, 0, 5).unwrap(), b"hello");
    }

    #[test]
    fn a_response_with_no_body_is_empty_not_an_error() {
        let (qm, _tmp, id) = seed(None);
        let store = FileResponseBodyStore::new(&qm);
        assert_eq!(store.info(&id).unwrap().content_length, 0);
        assert!(store.read_chunk(&id, 0, 100).unwrap().is_empty());
    }

    #[test]
    fn complete_tracks_whether_the_response_has_closed() {
        let (qm, _tmp, id) = seed(Some(b"partial"));
        // Seeded responses default to Initialized: still arriving.
        assert!(!FileResponseBodyStore::new(&qm).info(&id).unwrap().complete);

        let mut response = qm.connect().get_http_response(&id).unwrap();
        response.state = HttpResponseState::Closed;
        qm.with_tx(|tx| tx.update_http_response_if_id(&response, &UpdateSource::Sync)).unwrap();

        assert!(FileResponseBodyStore::new(&qm).info(&id).unwrap().complete);
    }

    #[test]
    fn an_unknown_response_fails() {
        let (qm, _tmp, _id) = seed(Some(b"hi"));
        assert!(FileResponseBodyStore::new(&qm).info("rs_nope").is_err());
    }

    #[test]
    fn an_unsaved_response_is_not_reachable_by_id() {
        // Its bytes rode back with the send; there is nothing here to find, and
        // guessing at a file named for the id is exactly what this must not do.
        let (qm, tmp, _id) = seed(Some(b"hi"));
        std::fs::write(tmp.path().join("rs_ephemeral1"), b"access_token=abc").unwrap();

        assert!(FileResponseBodyStore::new(&qm).info("rs_ephemeral1").is_err());
    }

    #[test]
    fn read_all_bytes_reads_bodies_larger_than_max_chunk_bytes() {
        let len = MAX_CHUNK_BYTES as usize + 4096;
        let payload: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        let (qm, _tmp, id) = seed(Some(&payload));
        let store = FileResponseBodyStore::new(&qm);
        assert!(store.has_stored_body(&id).unwrap());
        let actual = read_all_bytes(&store, &id).unwrap();
        assert_eq!(actual.len(), payload.len());
        assert_eq!(actual, payload);
    }

    #[test]
    fn storage_response_body_store_reads_blob_uris_in_windows() {
        let temp_dir = TempDir::new().unwrap();
        let (qm, bm, _rx) = yaak_models::init_standalone(
            &temp_dir.path().join("db.sqlite"),
            &temp_dir.path().join("blobs.sqlite"),
        )
        .unwrap();
        let response = qm
            .with_tx(|tx| {
                let wk = tx.upsert_workspace(&Workspace::default(), &UpdateSource::Sync)?;
                let req = tx.upsert_http_request(
                    &HttpRequest { workspace_id: wk.id.clone(), ..Default::default() },
                    &UpdateSource::Sync,
                )?;
                tx.upsert_http_response(
                    &HttpResponse {
                        workspace_id: wk.id,
                        request_id: req.id,
                        body_path: Some("blob://rs_blob_unit".to_string()),
                        state: HttpResponseState::Closed,
                        headers: vec![HttpResponseHeader {
                            name: "Content-Type".to_string(),
                            value: "application/octet-stream".to_string(),
                        }],
                        ..Default::default()
                    },
                    &UpdateSource::Sync,
                    &bm,
                )
            })
            .unwrap();
        bm.with_tx(|b| {
            b.insert_chunk(&yaak_models::blob_manager::BodyChunk::new(
                "rs_blob_unit",
                0,
                b"hello ".to_vec(),
            ))?;
            b.insert_chunk(&yaak_models::blob_manager::BodyChunk::new(
                "rs_blob_unit",
                1,
                b"postgres".to_vec(),
            ))
        })
        .unwrap();

        let store = StorageResponseBodyStore::new(&qm, &bm);
        assert!(store.has_stored_body(&response.id).unwrap());
        let info = store.info(&response.id).unwrap();
        assert_eq!(info.content_length, 14);
        assert!(info.complete);
        assert_eq!(info.content_type.as_deref(), Some("application/octet-stream"));
        assert_eq!(store.read_chunk(&response.id, 3, 6).unwrap(), b"lo pos");
        assert_eq!(read_all_bytes(&store, &response.id).unwrap(), b"hello postgres");
    }
}
