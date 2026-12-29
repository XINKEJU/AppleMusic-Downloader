//! Account status, Apple Music library browsing and export endpoints.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use amdl_core::apple_music::AppleMusicApi;
use amdl_core::error::ApiError;
use amdl_core::library::{
    export_songs, fetch_all_library_songs, search_catalog_songs, song_lyrics as extract_song_lyrics,
    songs_for_export, ExportFormat, LibrarySong,
};
use amdl_core::{paths, settings};

use crate::AppState;

/// File name (inside `data_dir`) holding cookies captured by the in-app
/// Apple ID sign-in window.
pub const SESSION_COOKIES_FILE: &str = "apple-cookies.txt";
/// Account info (storefront/subscription) rarely changes; login/logout and
/// settings updates clear it explicitly. Kept long so page remounts never
/// stall on re-scraping the developer token.
const ACCOUNT_TTL: Duration = Duration::from_secs(600);
const LIBRARY_TTL: Duration = Duration::from_secs(1800);
/// How long an anonymous/cookie-backed catalog client (developer token) is
/// reused. Scraping a fresh developer token takes several seconds, so keep it
/// for hours: an expired-but-valid client is far cheaper than a rebuild.
const CATALOG_API_TTL: Duration = Duration::from_secs(6 * 3600);
const LYRICS_TTL: Duration = Duration::from_secs(3600);
/// Prepared lyrics on disk survive restarts and app upgrades.
const LYRICS_DISK_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
/// Storefront used for anonymous catalog calls when no account is signed in.
const FALLBACK_STOREFRONT: &str = "cn";

pub fn session_cookies_path() -> PathBuf {
    paths::data_dir().join(SESSION_COOKIES_FILE)
}

#[derive(Debug, Clone)]
pub struct LibraryCache {
    pub fetched_at: Instant,
    pub cookies_path: String,
    pub storefront: String,
    pub songs: Vec<LibrarySong>,
}

/// Shared in-memory caches. Cheap to clone (Arc inside).
#[derive(Clone, Default)]
pub struct Caches {
    pub account: Arc<Mutex<Option<(Instant, String, Value)>>>,
    pub library: Arc<Mutex<Option<LibraryCache>>>,
    /// Serializes full library fetches so concurrent callers do not hammer AMP.
    pub fetch_lock: Arc<tokio::sync::Mutex<()>>,
    /// Reusable catalog client for search / lyrics (avoids re-scraping the
    /// developer token on every keystroke).
    pub catalog_api: Arc<tokio::sync::Mutex<Option<(Instant, AppleMusicApi)>>>,
    /// Lyrics responses keyed by catalog song id.
    pub lyrics: Arc<Mutex<HashMap<String, (Instant, Value)>>>,
}

impl Caches {
    pub fn clear(&self) {
        if let Ok(mut guard) = self.account.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.library.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.lyrics.lock() {
            guard.clear();
        }
        if let Ok(mut guard) = self.catalog_api.try_lock() {
            *guard = None;
        }
    }
}

/// Clear the app-managed session: drop cached account/library data, remove the
/// managed cookies file and blank `cookies_path` in settings. A user-imported
/// cookies file at a custom path is left on disk untouched.
pub fn clear_session(caches: &Caches) {
    caches.clear();
    clear_session_files();
}

/// Filesystem/settings half of [`clear_session`], callable from the Tauri
/// shell after it has also wiped the webview cookie store.
pub fn clear_session_files() {
    let managed = session_cookies_path();
    if managed.is_file() {
        let _ = std::fs::remove_file(&managed);
    }
    let current = settings::load();
    let current_cookies = current
        .get("cookies_path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let points_at_managed = paths::resolve_existing_file(&current_cookies)
        .map(|p| p == managed)
        .unwrap_or(false);
    if current_cookies.is_empty() || points_at_managed {
        let _ = settings::merge_and_save(&json!({ "cookies_path": "" }));
    }
}

fn cookies_from_settings() -> (String, Option<PathBuf>) {
    let settings = settings::load();
    let raw = settings
        .get("cookies_path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let resolved = paths::resolve_existing_file(&raw);
    (raw, resolved)
}

fn upstream_status(err: &ApiError) -> StatusCode {
    match err {
        ApiError::Status { status, .. } if *status == 429 => StatusCode::TOO_MANY_REQUESTS,
        ApiError::Status { status, .. } if *status == 401 || *status == 403 => {
            StatusCode::UNAUTHORIZED
        }
        ApiError::Invalid(_) => StatusCode::UNAUTHORIZED,
        _ => StatusCode::BAD_GATEWAY,
    }
}

fn declined(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

// ── GET /api/account ────────────────────────────────────────────────────

pub async fn account_status(State(state): State<AppState>) -> Response {
    let (raw, path) = cookies_from_settings();
    let Some(path) = path else {
        let reason = if raw.is_empty() {
            "not_configured"
        } else {
            "cookies_missing"
        };
        return Json(json!({
            "logged_in": false,
            "reason": reason,
            "cookies_path": raw,
        }))
        .into_response();
    };
    let key = path.to_string_lossy().to_string();

    if let Ok(guard) = state.caches.account.lock() {
        if let Some((ts, cached_key, data)) = guard.as_ref() {
            if *cached_key == key && ts.elapsed() < ACCOUNT_TTL {
                return Json(data.clone()).into_response();
            }
        }
    }

    match AppleMusicApi::create_from_netscape_cookies(&path, None, "zh-CN").await {
        Ok(api) => {
            let payload = json!({
                "logged_in": true,
                "storefront": api.storefront,
                "subscription_active": api.active_subscription(),
                "cookies_path": key,
            });
            if let Ok(mut guard) = state.caches.account.lock() {
                *guard = Some((Instant::now(), key, payload.clone()));
            }
            Json(payload).into_response()
        }
        Err(err) => Json(json!({
            "logged_in": false,
            "reason": "invalid_cookies",
            "cookies_path": key,
            "detail": err.to_string(),
        }))
        .into_response(),
    }
}

// ── POST /api/account/logout ────────────────────────────────────────────

pub async fn logout(State(state): State<AppState>) -> Json<Value> {
    clear_session(&state.caches);
    Json(json!({ "ok": true }))
}

// ── GET /api/library/songs ──────────────────────────────────────────────

#[derive(Deserialize, Default)]
pub struct LibraryQuery {
    refresh: Option<bool>,
}

struct LoadedLibrary {
    storefront: String,
    songs: Vec<LibrarySong>,
    cached: bool,
}

async fn load_library(state: &AppState, refresh: bool) -> Result<LoadedLibrary, Response> {
    if !refresh {
        if let Ok(guard) = state.caches.library.lock() {
            if let Some(cache) = guard.as_ref() {
                if cache.fetched_at.elapsed() < LIBRARY_TTL {
                    return Ok(LoadedLibrary {
                        storefront: cache.storefront.clone(),
                        songs: cache.songs.clone(),
                        cached: true,
                    });
                }
            }
        }
    }

    let (raw, path) = cookies_from_settings();
    let Some(path) = path else {
        let detail = if raw.is_empty() {
            "no_cookies"
        } else {
            "cookies_missing"
        };
        return Err(declined(StatusCode::BAD_REQUEST, detail));
    };
    let key = path.to_string_lossy().to_string();

    let _guard = state.caches.fetch_lock.lock().await;
    if !refresh {
        if let Ok(guard) = state.caches.library.lock() {
            if let Some(cache) = guard.as_ref() {
                if cache.fetched_at.elapsed() < LIBRARY_TTL && cache.cookies_path == key {
                    return Ok(LoadedLibrary {
                        storefront: cache.storefront.clone(),
                        songs: cache.songs.clone(),
                        cached: true,
                    });
                }
            }
        }
    }

    let api = AppleMusicApi::create_from_netscape_cookies(&path, None, "zh-CN")
        .await
        .map_err(|err| declined(upstream_status(&err), &err.to_string()))?;
    let songs = fetch_all_library_songs(&api)
        .await
        .map_err(|err| declined(upstream_status(&err), &err.to_string()))?;
    let storefront = api.storefront.clone();

    if let Ok(mut guard) = state.caches.library.lock() {
        *guard = Some(LibraryCache {
            fetched_at: Instant::now(),
            cookies_path: key,
            storefront: storefront.clone(),
            songs: songs.clone(),
        });
    }
    Ok(LoadedLibrary {
        storefront,
        songs,
        cached: false,
    })
}

pub async fn library_songs(
    State(state): State<AppState>,
    Query(q): Query<LibraryQuery>,
) -> Response {
    match load_library(&state, q.refresh.unwrap_or(false)).await {
        Ok(loaded) => Json(json!({
            "songs": loaded.songs,
            "total": loaded.songs.len(),
            "storefront": loaded.storefront,
            "cached": loaded.cached,
        }))
        .into_response(),
        Err(resp) => resp,
    }
}

// ── Catalog search / lyrics ─────────────────────────────────────────────

/// Candidate storefront when building an anonymous catalog client.
fn fallback_storefront(state: &AppState) -> String {
    if let Ok(guard) = state.caches.library.lock() {
        if let Some(cache) = guard.as_ref() {
            if !cache.storefront.is_empty() {
                return cache.storefront.clone();
            }
        }
    }
    if let Ok(guard) = state.caches.account.lock() {
        if let Some((_, _, data)) = guard.as_ref() {
            if let Some(sf) = data.get("storefront").and_then(Value::as_str) {
                if !sf.is_empty() {
                    return sf.to_string();
                }
            }
        }
    }
    FALLBACK_STOREFRONT.to_string()
}

/// Catalog API for search/lyrics: prefers the signed-in session (so the
/// storefront matches the account) and falls back to an anonymous client so
/// browsing the catalog works even before signing in.
pub(crate) async fn catalog_api(state: &AppState) -> Result<AppleMusicApi, ApiError> {
    if let Ok(guard) = state.caches.catalog_api.try_lock() {
        if let Some((ts, api)) = guard.as_ref() {
            if ts.elapsed() < CATALOG_API_TTL {
                return Ok(api.clone());
            }
        }
    }

    let (_raw, path) = cookies_from_settings();
    let api = match path {
        Some(path) => match AppleMusicApi::create_from_netscape_cookies(&path, None, "zh-CN").await
        {
            Ok(api) => api,
            Err(_) => {
                let storefront = fallback_storefront(state);
                AppleMusicApi::create(Some(&storefront), "zh-CN", None, None).await?
            }
        },
        None => {
            let storefront = fallback_storefront(state);
            AppleMusicApi::create(Some(&storefront), "zh-CN", None, None).await?
        }
    };
    let mut guard = state.caches.catalog_api.lock().await;
    *guard = Some((Instant::now(), api.clone()));
    Ok(api)
}

/// Best-effort background warm-up: build the catalog client (developer token)
/// ahead of the first search/lyrics request so it does not pay the multi-second
/// scrape cost on the user's critical path.
pub async fn warm_catalog_api(state: &AppState) {
    let _ = catalog_api(state).await;
}

#[derive(Deserialize, Default)]
pub struct CatalogSearchQuery {
    term: Option<String>,
    limit: Option<u32>,
}

/// GET /api/catalog/search?term=&limit= — search the whole Apple Music
/// catalog (not just the user's library) for songs.
pub async fn catalog_search(
    State(state): State<AppState>,
    Query(q): Query<CatalogSearchQuery>,
) -> Response {
    let term = q.term.unwrap_or_default().trim().to_string();
    if term.is_empty() {
        return Json(json!({"term": "", "storefront": "", "songs": [], "total": 0}))
            .into_response();
    }
    let limit = q.limit.unwrap_or(25).clamp(1, 50);
    let api = match catalog_api(&state).await {
        Ok(api) => api,
        Err(err) => return declined(upstream_status(&err), &err.to_string()),
    };
    match search_catalog_songs(&api, &term, limit).await {
        Ok(songs) => Json(json!({
            "term": term,
            "storefront": api.storefront,
            "total": songs.len(),
            "songs": songs,
        }))
        .into_response(),
        Err(err) => declined(upstream_status(&err), &err.to_string()),
    }
}

#[derive(Deserialize, Default)]
pub struct LyricsQuery {
    id: Option<String>,
}

fn valid_catalog_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit())
}

fn lyrics_cache_dir() -> PathBuf {
    paths::data_dir().join("lyrics-cache")
}

/// Read a previously persisted positive lyrics payload (`None` when missing,
/// stale or empty).
fn read_disk_lyrics_in(dir: &std::path::Path, id: &str) -> Option<Value> {
    let path = dir.join(format!("{id}.json"));
    let meta = std::fs::metadata(&path).ok()?;
    let modified = meta.modified().ok()?;
    if modified.elapsed().ok()? > LYRICS_DISK_TTL {
        return None;
    }
    let raw = std::fs::read_to_string(&path).ok()?;
    let payload: Value = serde_json::from_str(&raw).ok()?;
    if payload.get("has_lyrics").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    Some(payload)
}

fn write_disk_lyrics_in(dir: &std::path::Path, id: &str, payload: &Value) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    if let Ok(raw) = serde_json::to_vec(payload) {
        let _ = std::fs::write(dir.join(format!("{id}.json")), raw);
    }
}

/// GET /api/lyrics?id=<catalogSongId> — lyrics for the player/lyrics panel.
/// `plain` is stanza text, `synced` is LRC; both `null` when the song has none.
///
/// Lookup order: in-memory cache -> on-disk cache -> upstream (lyrics-only
/// fetch). Positive answers are written back to both caches.
pub async fn lyrics_for_song(
    State(state): State<AppState>,
    Query(q): Query<LyricsQuery>,
) -> Response {
    let id = q.id.unwrap_or_default().trim().to_string();
    if !valid_catalog_id(&id) {
        return declined(StatusCode::UNPROCESSABLE_ENTITY, "invalid_song_id");
    }
    if let Ok(guard) = state.caches.lyrics.lock() {
        if let Some((ts, payload)) = guard.get(&id) {
            if ts.elapsed() < LYRICS_TTL {
                return Json(payload.clone()).into_response();
            }
        }
    }
    let disk_dir = lyrics_cache_dir();
    if let Some(payload) = read_disk_lyrics_in(&disk_dir, &id) {
        if let Ok(mut guard) = state.caches.lyrics.lock() {
            guard.insert(id, (Instant::now(), payload.clone()));
        }
        return Json(payload).into_response();
    }
    let api = match catalog_api(&state).await {
        Ok(api) => api,
        Err(err) => return declined(upstream_status(&err), &err.to_string()),
    };
    match api.get_song_lyrics(&id).await {
        Ok(song) => {
            let lyrics = extract_song_lyrics(&song);
            let has_lyrics = !lyrics.is_empty();
            let payload = json!({
                "id": id,
                "plain": lyrics.plain,
                "synced": lyrics.synced,
                "has_lyrics": has_lyrics,
            });
            // Only cache positive answers: an empty payload is usually a
            // transient upstream miss and should not stick for the whole TTL.
            if has_lyrics {
                write_disk_lyrics_in(&disk_dir, &id, &payload);
                if let Ok(mut guard) = state.caches.lyrics.lock() {
                    guard.insert(id, (Instant::now(), payload.clone()));
                }
            }
            Json(payload).into_response()
        }
        Err(err) => declined(upstream_status(&err), &err.to_string()),
    }
}

// ── POST /api/library/export ────────────────────────────────────────────

#[derive(Deserialize)]
pub struct ExportRequest {
    format: String,
    path: String,
    /// When present, only these library ids are exported (in library order).
    ids: Option<Vec<String>>,
}

pub async fn export_library(
    State(state): State<AppState>,
    Json(req): Json<ExportRequest>,
) -> Response {
    let Some(format) = ExportFormat::parse(&req.format) else {
        return declined(StatusCode::UNPROCESSABLE_ENTITY, "unsupported_export_format");
    };
    let raw_path = req.path.trim();
    if raw_path.is_empty() {
        return declined(StatusCode::UNPROCESSABLE_ENTITY, "empty_export_path");
    }
    let loaded = match load_library(&state, false).await {
        Ok(loaded) => loaded,
        Err(resp) => return resp,
    };
    let selected = songs_for_export(&loaded.songs, req.ids.as_deref());
    let content = export_songs(&selected, format);

    let target = if std::path::Path::new(raw_path).is_absolute() {
        PathBuf::from(raw_path)
    } else {
        paths::data_dir().join(raw_path)
    };
    if let Some(parent) = target.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            return declined(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("failed to create export directory: {err}"),
            );
        }
    }
    if let Err(err) = std::fs::write(&target, content.as_bytes()) {
        return declined(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("failed to write export file: {err}"),
        );
    }

    let exported_rows = match format {
        ExportFormat::Csv => selected.len(),
        ExportFormat::M3u8 => selected.iter().filter(|s| s.downloadable()).count(),
    };
    Json(json!({
        "path": target.to_string_lossy(),
        "count": exported_rows,
        "bytes": content.len(),
        "format": format.extension(),
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use amdl_core::task::StubExecutor;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use tower::ServiceExt;

    fn test_state() -> AppState {
        let mut st = AppState::new(Arc::new(StubExecutor));
        st.api_token = String::new();
        st.frontend_dir = None;
        st
    }

    fn sample_song() -> LibrarySong {
        LibrarySong {
            id: "i.DEMO".into(),
            catalog_id: Some("123".into()),
            title: "晴天".into(),
            artist: "周杰伦".into(),
            album: "叶惠美".into(),
            duration_ms: 269_000,
            artwork_url: None,
            preview_url: None,
            url: Some("https://music.apple.com/cn/song/123".into()),
            has_lyrics: true,
        }
    }

    fn seed_library(state: &AppState) {
        *state.caches.library.lock().unwrap() = Some(LibraryCache {
            fetched_at: Instant::now(),
            cookies_path: "/tmp/unused".into(),
            storefront: "cn".into(),
            songs: vec![sample_song()],
        });
    }

    async fn body_json(resp: Response) -> Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn account_reports_not_configured_without_touching_network() {
        let app = crate::build_router(test_state());
        let resp = app
            .oneshot(HttpRequest::get("/api/account").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["logged_in"], json!(false));
    }

    #[tokio::test]
    async fn library_returns_cached_songs() {
        let state = test_state();
        seed_library(&state);
        let app = crate::build_router(state);
        let resp = app
            .oneshot(
                HttpRequest::get("/api/library/songs")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["total"], json!(1));
        assert_eq!(body["songs"][0]["title"], json!("晴天"));
        assert_eq!(body["cached"], json!(true));
    }

    #[tokio::test]
    async fn export_writes_selected_csv_and_m3u8() {
        let state = test_state();
        seed_library(&state);
        let dir = std::env::temp_dir().join(format!("amdl-export-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let app = crate::build_router(state.clone());
        let csv_path = dir.join("lib.csv");
        let resp = app
            .clone()
            .oneshot(
                HttpRequest::post("/api/library/export")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"format": "csv", "path": csv_path, "ids": ["i.DEMO"]}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["count"], json!(1));
        let csv = std::fs::read_to_string(&csv_path).unwrap();
        assert!(csv.contains("晴天"));
        assert!(csv.contains("https://music.apple.com/cn/song/123"));

        let m3u_path = dir.join("lib.m3u8");
        let resp = app
            .oneshot(
                HttpRequest::post("/api/library/export")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"format": "m3u8", "path": m3u_path}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let m3u = std::fs::read_to_string(&m3u_path).unwrap();
        assert!(m3u.starts_with("#EXTM3U"));
        assert!(m3u.contains("#EXTINF:269,周杰伦 - 晴天"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn catalog_search_blank_term_returns_empty_without_network() {
        let app = crate::build_router(test_state());
        let resp = app
            .oneshot(
                HttpRequest::get("/api/catalog/search?term=%20%20")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["songs"], json!([]));
        assert_eq!(body["total"], json!(0));
        assert_eq!(body["term"], json!(""));
    }

    #[tokio::test]
    async fn lyrics_rejects_non_numeric_song_id() {
        let app = crate::build_router(test_state());
        for target in ["/api/lyrics", "/api/lyrics?id=", "/api/lyrics?id=abc", "/api/lyrics?id=1;drop"] {
            let resp = app
                .clone()
                .oneshot(HttpRequest::get(target).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY, "{target}");
            let body = body_json(resp).await;
            assert_eq!(body["detail"], json!("invalid_song_id"));
        }
    }

    #[tokio::test]
    async fn lyrics_returns_cached_payload_without_network() {
        let state = test_state();
        state.caches.lyrics.lock().unwrap().insert(
            "1440871420".into(),
            (
                Instant::now(),
                json!({"id": "1440871420", "plain": "Hello\nWorld", "synced": "[00:00.00] Hello", "has_lyrics": true}),
            ),
        );
        let app = crate::build_router(state);
        let resp = app
            .oneshot(
                HttpRequest::get("/api/lyrics?id=1440871420")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["has_lyrics"], json!(true));
        assert_eq!(body["plain"], json!("Hello\nWorld"));
        assert_eq!(body["synced"], json!("[00:00.00] Hello"));
    }

    #[tokio::test]
    async fn export_rejects_unknown_format() {
        let state = test_state();
        seed_library(&state);
        let app = crate::build_router(state);
        let resp = app
            .oneshot(
                HttpRequest::post("/api/library/export")
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"format": "pdf", "path": "/tmp/x.pdf"}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[test]
    fn disk_lyrics_roundtrip_and_validation() {
        let dir = std::env::temp_dir().join(format!("amdl-lyrics-{}", uuid::Uuid::new_v4()));
        assert!(read_disk_lyrics_in(&dir, "123").is_none());

        let positive = json!({"id": "123", "plain": "a", "synced": null, "has_lyrics": true});
        write_disk_lyrics_in(&dir, "123", &positive);
        assert_eq!(read_disk_lyrics_in(&dir, "123"), Some(positive));

        // Empty answers are never served from disk.
        write_disk_lyrics_in(
            &dir,
            "456",
            &json!({"id": "456", "plain": null, "synced": null, "has_lyrics": false}),
        );
        assert!(read_disk_lyrics_in(&dir, "456").is_none());

        std::fs::write(dir.join("789.json"), b"not-json").unwrap();
        assert!(read_disk_lyrics_in(&dir, "789").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
