//! Local songs HTTP endpoints: list/sync, import, export, stream and artwork.
//!
//! Unlike `/api/playback/*`, which downloads and decrypts a catalog song on
//! demand, these endpoints serve the user's actual downloaded/imported audio
//! files from disk with HTTP Range support.

use std::path::PathBuf;

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use amdl_core::local_library;

use crate::AppState;

#[derive(Deserialize, Default)]
pub struct ListQuery {
    refresh: Option<bool>,
}

#[derive(Deserialize)]
pub struct ImportRequest {
    paths: Vec<String>,
}

#[derive(Deserialize)]
pub struct ExportRequest {
    ids: Option<Vec<String>>,
    directory: String,
}

fn declined(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

fn valid_id(id: &str) -> bool {
    id.len() == 24 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Extra scan roots from download tasks whose output path differed from the
/// current settings default.
async fn task_roots(state: &AppState) -> Vec<PathBuf> {
    state
        .tasks
        .list(false)
        .await
        .into_iter()
        .filter_map(|t| {
            let raw = t.output_dir.trim();
            if raw.is_empty() {
                None
            } else {
                Some(PathBuf::from(raw))
            }
        })
        .collect()
}

/// GET /api/local/tracks — reconcile disk with SQLite and return all songs.
pub async fn list_tracks(
    State(state): State<AppState>,
    Query(q): Query<ListQuery>,
) -> Response {
    let db = state.db.clone();
    let roots = task_roots(&state).await;
    let _ = q.refresh;
    let display_roots = local_library::configured_roots(&roots);
    let outcome = tokio::task::spawn_blocking(move || {
        // Incremental reconciliation is cheap and keeps newly finished
        // downloads visible without waiting for an explicit refresh.
        local_library::sync_tracks(&db, &roots)
    })
    .await;
    match outcome {
        Ok(tracks) => {
            Json(json!({
                "tracks": tracks,
                "total": tracks.len(),
                "roots": display_roots,
            }))
            .into_response()
        }
        Err(err) => declined(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

/// POST /api/local/import — register selected audio files or folders.
pub async fn import_tracks(
    State(state): State<AppState>,
    Json(req): Json<ImportRequest>,
) -> Response {
    if req.paths.is_empty() {
        return declined(StatusCode::UNPROCESSABLE_ENTITY, "empty_import_paths");
    }
    if req.paths.iter().any(|p| p.trim().is_empty()) {
        return declined(StatusCode::UNPROCESSABLE_ENTITY, "empty_import_path");
    }
    let db = state.db.clone();
    let paths = req.paths;
    let summary = tokio::task::spawn_blocking({
        let db = db.clone();
        move || local_library::import_paths(&db, &paths)
    })
        .await
        .unwrap_or_else(|err| local_library::ImportSummary {
            errors: vec![err.to_string()],
            ..Default::default()
        });
    let tracks = tokio::task::spawn_blocking(move || db.list_local_tracks())
        .await
        .unwrap_or_default();
    Json(json!({
        "added": summary.added,
        "updated": summary.updated,
        "skipped": summary.skipped,
        "total": summary.total,
        "errors": summary.errors,
        "tracks": tracks,
    }))
    .into_response()
}

/// DELETE /api/local/tracks/{id} — unregister a track (file stays on disk).
pub async fn remove_track(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !valid_id(&id) {
        return declined(StatusCode::UNPROCESSABLE_ENTITY, "invalid_track_id");
    }
    let db = state.db.clone();
    let removed = tokio::task::spawn_blocking(move || local_library::remove_track(&db, &id))
        .await
        .unwrap_or(false);
    if removed {
        Json(json!({ "ok": true })).into_response()
    } else {
        declined(StatusCode::NOT_FOUND, "track_not_found")
    }
}

/// POST /api/local/export — copy selected audio files into a chosen folder.
pub async fn export_tracks(
    State(state): State<AppState>,
    Json(req): Json<ExportRequest>,
) -> Response {
    let db = state.db.clone();
    let ids = req.ids;
    let directory = req.directory;
    let result = tokio::task::spawn_blocking(move || {
        local_library::export_tracks(&db, ids.as_deref(), &directory)
    })
    .await;
    match result {
        Ok(Ok(summary)) => Json(summary).into_response(),
        Ok(Err(err)) => declined(StatusCode::UNPROCESSABLE_ENTITY, &err),
        Err(err) => declined(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

/// GET /api/local/audio/{id} — Range-aware streaming of a real local file.
pub async fn local_audio(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    if !valid_id(&id) {
        return declined(StatusCode::NOT_FOUND, "not_found");
    }
    let Some((path, content_type)) = local_library::audio_file(&state.db, &id) else {
        return declined(StatusCode::NOT_FOUND, "local_audio_not_found");
    };
    serve_local_file(path, req, content_type).await
}

/// GET /api/local/lyrics/{id} — sidecar or embedded lyrics for a local song.
pub async fn local_lyrics(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !valid_id(&id) {
        return declined(StatusCode::NOT_FOUND, "not_found");
    }
    let db = state.db.clone();
    let lyrics = tokio::task::spawn_blocking({
        let id = id.clone();
        move || local_library::lyrics_for_track(&db, &id)
    })
    .await
    .unwrap_or(None);
    match lyrics {
        Some((synced, plain)) => Json(json!({
            "id": id,
            "synced": synced,
            "plain": plain,
            "has_lyrics": synced.is_some() || plain.is_some(),
        }))
        .into_response(),
        None => Json(json!({
            "id": id,
            "synced": null,
            "plain": null,
            "has_lyrics": false,
        }))
        .into_response(),
    }
}

/// GET /api/local/artwork/{id} — embedded or sidecar cover art.
pub async fn local_artwork(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    if !valid_id(&id) {
        return declined(StatusCode::NOT_FOUND, "not_found");
    }
    let Some((path, content_type)) = local_library::artwork_file(&state.db, &id) else {
        return declined(StatusCode::NOT_FOUND, "artwork_not_found");
    };
    serve_local_file(path, req, content_type).await
}

async fn serve_local_file(path: PathBuf, req: Request, content_type: &'static str) -> Response {
    match ServeFile::new(&path).oneshot(req).await {
        Ok(resp) => {
            let (mut parts, body) = resp.into_parts();
            let is_generic = parts
                .headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.starts_with("application/octet-stream") || v.is_empty())
                .unwrap_or(true);
            if is_generic {
                parts.headers.insert(
                    header::CONTENT_TYPE,
                    header::HeaderValue::from_static(content_type),
                );
            }
            Response::from_parts(parts, Body::new(body))
        }
        Err(err) => declined(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("failed to serve local file: {err}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use amdl_core::task::StubExecutor;
    use axum::body::Body as HttpBody;
    use axum::http::Request as HttpRequest;
    use serde_json::Value;
    use std::sync::Arc;

    fn test_state() -> AppState {
        let mut st = AppState::new(Arc::new(StubExecutor));
        st.api_token = String::new();
        st.frontend_dir = None;
        st
    }

    async fn body_json(resp: Response) -> Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn import_list_export_and_remove_via_http() {
        let state = test_state();
        let app = crate::build_router(state.clone());
        let dir = std::env::temp_dir().join(format!("amdl-http-local-{}", uuid::Uuid::new_v4()));
        let music = dir.join("周杰伦").join("叶惠美");
        let exported = dir.join("out");
        std::fs::create_dir_all(&music).unwrap();
        let audio = music.join("03 晴天.m4a");
        std::fs::write(&audio, b"fake-audio-bytes").unwrap();
        std::fs::write(
            music.join("03 晴天.lrc"),
            "[00:01.00]故事的小黄花\n",
        )
        .unwrap();

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::post("/api/local/import")
                    .header("content-type", "application/json")
                    .body(HttpBody::from(
                        json!({"paths": [audio.to_string_lossy()]}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["added"], json!(1));
        let id = body["tracks"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(body["tracks"][0]["title"], json!("晴天"));
        assert_eq!(body["tracks"][0]["has_lyrics"], json!(true));

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get(format!("/api/local/lyrics/{id}"))
                    .body(HttpBody::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["has_lyrics"], json!(true));
        assert_eq!(body["synced"], json!("[00:01.00]故事的小黄花\n"));

        let resp = app
            .clone()
            .oneshot(HttpRequest::get("/api/local/tracks").body(HttpBody::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["total"], json!(1));

        // Range request on the real file.
        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get(format!("/api/local/audio/{id}"))
                    .header(header::RANGE, "bytes=0-3")
                    .body(HttpBody::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        let ctype = resp.headers().get(header::CONTENT_TYPE).unwrap().to_str().unwrap();
        assert!(ctype.starts_with("audio/"), "unexpected content type: {ctype}");
        let data = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        assert_eq!(&data[..], b"fake");

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::post("/api/local/export")
                    .header("content-type", "application/json")
                    .body(HttpBody::from(
                        json!({"ids": [id], "directory": exported.to_string_lossy()}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["count"], json!(1));
        assert!(PathBuf::from(body["files"][0].as_str().unwrap()).is_file());

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::delete(format!("/api/local/tracks/{id}"))
                    .body(HttpBody::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(local_library::audio_file(&state.db, &id).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_malformed_ids_and_empty_paths() {
        let app = crate::build_router(test_state());
        for id in ["../etc/passwd", "not-hex-id", "123"] {
            let resp = app
                .clone()
                .oneshot(
                    HttpRequest::get(format!("/api/local/audio/{id}"))
                        .body(HttpBody::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{id}");
        }
        let resp = app
            .oneshot(
                HttpRequest::post("/api/local/import")
                    .header("content-type", "application/json")
                    .body(HttpBody::from(r#"{"paths":[]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
}
