//! Full-length playback endpoints.
//!
//! `POST /api/playback/prepare` stages a decrypted audio file for one catalog
//! song in the shared playback cache (reusing the download pipeline), and
//! `GET /api/playback/audio/{id}` streams that file with HTTP Range support so
//! the webview's `<audio>` element can seek inside the whole track.

use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use axum::body::Body;
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use amdl_core::error::ApiError;
use amdl_core::playback;

use crate::AppState;

#[derive(Deserialize, Default)]
pub struct PrepareRequest {
    pub id: Option<String>,
}

/// POST /api/playback/prepare — ensure the full decrypted audio for `id` is
/// cached; returns the streaming URL. First call downloads + decrypts (several
/// seconds), later calls return immediately with `cached: true`.
pub async fn prepare_playback(
    State(state): State<AppState>,
    Json(req): Json<PrepareRequest>,
) -> Response {
    let id = req.id.unwrap_or_default().trim().to_string();
    if !playback::valid_playback_id(&id) {
        return declined(StatusCode::UNPROCESSABLE_ENTITY, "invalid_playback_id");
    }
    // Reuse the cached authenticated catalog client when available so each
    // song does not pay the developer-token scrape again.
    let result = match crate::library::catalog_api(&state).await {
        Ok(api) if api.media_user_token.is_some() => {
            playback::prepare_song_audio_with_api(&id, &api).await
        }
        _ => playback::prepare_song_audio(&id).await,
    };
    match result {
        Ok((path, cached)) => {
            let meta = tokio::fs::metadata(&path).await.ok();
            let bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let version = meta
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            Json(json!({
                "id": id,
                "url": format!("/api/playback/audio/{id}?v={version}"),
                "cached": cached,
                "bytes": bytes,
            }))
            .into_response()
        }
        Err(err) => {
            let status = match &err {
                ApiError::Invalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
                _ => StatusCode::BAD_GATEWAY,
            };
            declined(status, &err.to_string())
        }
    }
}

fn declined(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

/// GET /api/playback/audio/{id} — stream a prepared file (Range aware).
pub async fn playback_audio(AxumPath(id): AxumPath<String>, req: Request) -> Response {
    if !playback::valid_playback_id(&id) {
        return declined(StatusCode::NOT_FOUND, "not_found");
    }
    let Some(path) = playback::cached_audio(&id) else {
        return declined(StatusCode::NOT_FOUND, "not_prepared");
    };
    serve_audio_path(path, req).await
}

/// Serve one local audio file through `ServeFile` (Range / HEAD / ETag).
async fn serve_audio_path(path: PathBuf, req: Request) -> Response {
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
                    header::HeaderValue::from_static("audio/mp4"),
                );
            }
            Response::from_parts(parts, Body::new(body))
        }
        Err(err) => declined(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("failed to serve audio: {err}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    fn temp_file(label: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("amdl-{label}-{}.m4a", uuid::Uuid::new_v4()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[tokio::test]
    async fn serve_audio_path_supports_range_requests() {
        let path = temp_file("playback-range", &vec![7u8; 1000]);
        let req = Request::builder()
            .uri("/api/playback/audio/1")
            .header(header::RANGE, "bytes=0-99")
            .body(Body::empty())
            .unwrap();
        let resp = serve_audio_path(path.clone(), req).await;
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        let content_range = resp
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        assert_eq!(content_range, "bytes 0-99/1000");
        let body = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        assert_eq!(body.len(), 100);
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn serve_audio_path_sets_audio_content_type() {
        let path = temp_file("playback-type", b"fake-audio");
        let req = Request::builder()
            .uri("/api/playback/audio/1")
            .body(Body::empty())
            .unwrap();
        let resp = serve_audio_path(path.clone(), req).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let ctype = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        assert!(ctype.starts_with("audio/") || ctype.contains("mp4"), "unexpected: {ctype}");
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn prepare_rejects_non_numeric_ids() {
        let state = crate::AppState::new(std::sync::Arc::new(amdl_core::task::StubExecutor));
        for raw in ["", "abc", "i.abc", "12/../../x", "123?x=1"] {
            let resp = prepare_playback(
                State(state.clone()),
                Json(PrepareRequest {
                    id: Some(raw.to_string()),
                }),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY, "{raw}");
        }
    }

    #[tokio::test]
    async fn audio_rejects_malformed_id() {
        let req = Request::builder()
            .uri("/api/playback/audio/not-a-song")
            .body(Body::empty())
            .unwrap();
        let resp = playback_audio(AxumPath("not-a-song".into()), req).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }
}
