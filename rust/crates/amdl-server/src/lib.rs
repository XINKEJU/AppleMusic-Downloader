//! HTTP + WebSocket API server (axum). Routes and payloads mirror the legacy
//! FastAPI implementation in `src/amdl/server.py`.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path as AxumPath, Query, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tower_http::services::{ServeDir, ServeFile};

use amdl_core::db::Store;
use amdl_core::enums::SongCodec;
use amdl_core::options::DownloadOptions;
use amdl_core::paths;
use amdl_core::settings;
use amdl_core::task::{DownloadExecutor, TaskManager, TaskStatus};
use amdl_core::{deps, ApiInfo, VERSION};

pub mod library;
pub mod local_library;
pub mod playback;
pub mod native;
pub mod native_embedded;
pub mod session_sync;
pub mod wrapper;

/// Tasks are serialised at the manager level: `options.max_concurrent_downloads`
/// controls track-level concurrency *within* one submission, while running two
/// submissions at once would contend for the same Apple session and temp dir.
const SERIAL_TASK_CONCURRENCY: usize = 1;

#[derive(Clone)]
pub struct AppState {
    pub tasks: Arc<TaskManager>,
    pub api_token: String,
    pub frontend_dir: Option<PathBuf>,
    /// Cached account / library responses shared by the account endpoints.
    pub caches: library::Caches,
    /// Local SQLite store shared by search, library, and lyrics endpoints.
    pub db: Arc<Store>,
    /// When set (desktop embedded server), only requests targeting this exact
    /// Host / Origin are accepted. Blocks DNS rebinding against loopback.
    pub allowed_host: Option<String>,
    /// Lifecycle manager for the bundled macOS arm64 native-lite runtime.
    pub native: Arc<native_embedded::NativeSupervisor>,
}

fn open_default_store() -> Store {
    // Unit tests must never touch the real user data directory.
    #[cfg(test)]
    {
        Store::open_in_memory().expect("in-memory sqlite store")
    }
    #[cfg(not(test))]
    {
        let path = paths::data_dir().join(amdl_core::db::DB_FILE_NAME);
        match Store::open(&path) {
            Ok(store) => store,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "failed to open SQLite store, using in-memory store");
                Store::open_in_memory().expect("in-memory sqlite store")
            }
        }
    }
}

impl AppState {
    pub fn new(executor: Arc<dyn DownloadExecutor>) -> Self {
        Self::with_store(executor, Arc::new(open_default_store()))
    }

    /// Build state with an explicit SQLite store (used by tests and embedders
    /// that need an isolated in-memory database).
    pub fn with_store(executor: Arc<dyn DownloadExecutor>, db: Arc<Store>) -> Self {
        Self {
            tasks: Arc::new(TaskManager::new(SERIAL_TASK_CONCURRENCY, executor)),
            api_token: std::env::var("AMDL_API_TOKEN").unwrap_or_default().trim().to_string(),
            frontend_dir: default_frontend_dir(),
            caches: library::Caches::default(),
            db,
            allowed_host: None,
            native: Arc::new(native_embedded::NativeSupervisor::new()),
        }
    }
}

fn default_frontend_dir() -> Option<PathBuf> {
    let candidates = [
        std::env::var("AMDL_FRONTEND_DIR").ok().map(PathBuf::from),
        Some(paths::data_dir().join("src").join("frontend").join("out")),
        std::env::current_dir().ok().map(|d| d.join("src").join("frontend").join("out")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|dir| dir.join("index.html").is_file())
}

fn is_loopback(ip: Option<IpAddr>) -> bool {
    match ip {
        Some(IpAddr::V4(v4)) => v4.is_loopback(),
        Some(IpAddr::V6(v6)) => v6.is_loopback(),
        None => true, // in-process callers / tests
    }
}

fn header_matches_token(headers: &axum::http::HeaderMap, query: &str, token: &str) -> bool {
    if let Some(v) = headers.get("x-amdl-token").and_then(|v| v.to_str().ok()) {
        if v == token {
            return true;
        }
    }
    if let Some(v) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        let v = v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")).unwrap_or(v);
        if v == token {
            return true;
        }
    }
    // ?token=... fallback for browser downloads
    query.split('&').any(|pair| {
        let mut it = pair.splitn(2, '=');
        matches!((it.next(), it.next()), (Some("token"), Some(v)) if v == token)
    })
}

/// Enforce the same access rules as the Python server, plus desktop hardening:
/// - `/api/health` is public
/// - with `api_token` set, every other `/api/*` call must present it
/// - without a token only loopback clients may call `/api/*`
/// - when `allowed_host` is set, Host and Origin must match it (anti DNS-rebinding)
/// - non-API paths (static assets) are always served
async fn auth_middleware(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if !path.starts_with("/api/") {
        return next.run(req).await;
    }

    if let Some(expected) = &state.allowed_host {
        let host_ok = req
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|h| h.eq_ignore_ascii_case(expected));
        let origin_ok = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .is_none_or(|o| {
                o.strip_prefix("http://")
                    .or_else(|| o.strip_prefix("https://"))
                    .is_some_and(|rest| {
                        rest.split('/').next().is_some_and(|h| h.eq_ignore_ascii_case(expected))
                    })
            });
        if !host_ok || !origin_ok {
            return (StatusCode::FORBIDDEN, Json(json!({"detail": "Forbidden"}))).into_response();
        }
    }

    if path == "/api/health" {
        return next.run(req).await;
    }

    let ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());

    let allowed = if state.api_token.is_empty() {
        is_loopback(ip)
    } else {
        header_matches_token(
            req.headers(),
            req.uri().query().unwrap_or(""),
            &state.api_token,
        )
    };

    if !allowed {
        return (StatusCode::UNAUTHORIZED, Json(json!({"detail": "Unauthorized"}))).into_response();
    }

    next.run(req).await
}

/// Optional CORS layer driven by `AMDL_CORS_ORIGINS` (comma-separated
/// origins, or `*`). Absent/empty keeps the hardened default: no CORS headers
/// at all, which is what the embedded desktop webview needs (same-origin).
fn cors_from_env() -> Option<tower_http::cors::CorsLayer> {
    let raw = std::env::var("AMDL_CORS_ORIGINS").ok()?;
    let entries: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .collect();
    if entries.is_empty() {
        return None;
    }
    let allow_headers = [
        header::CONTENT_TYPE,
        header::AUTHORIZATION,
        axum::http::HeaderName::from_static("x-amdl-token"),
    ];
    let methods = [
        Method::GET,
        Method::POST,
        Method::DELETE,
        Method::OPTIONS,
    ];
    let layer = if entries.iter().any(|entry| *entry == "*") {
        tower_http::cors::CorsLayer::new()
            .allow_origin(tower_http::cors::Any)
            .allow_methods(methods)
            .allow_headers(allow_headers)
    } else {
        let mut origins: Vec<axum::http::HeaderValue> = Vec::new();
        for entry in entries {
            match entry.parse::<axum::http::HeaderValue>() {
                Ok(value) => origins.push(value),
                Err(_) => tracing::warn!(
                    origin = entry,
                    "ignoring invalid AMDL_CORS_ORIGINS entry"
                ),
            }
        }
        if origins.is_empty() {
            return None;
        }
        tower_http::cors::CorsLayer::new()
            .allow_origin(origins)
            .allow_methods(methods)
            .allow_headers(allow_headers)
    };
    Some(layer)
}

/// Unmatched `/api/*` routes must return a JSON 404, never the SPA shell.
async fn api_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"detail": "Not Found"})),
    )
        .into_response()
}

// ── API documentation (`/docs`, `/redoc`, `/openapi.json`) ─────────────
//
// The OpenAPI document lives in `openapi.json` next to `Cargo.toml` and is
// embedded at compile time. Route parity (no missing or invented operations)
// and `info.version == VERSION` are enforced by unit tests.

const OPENAPI_JSON: &str = include_str!("../openapi.json");

async fn openapi_document() -> Response {
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        OPENAPI_JSON,
    )
        .into_response()
}

const SWAGGER_UI_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1"/>
<title>AMDL API - Swagger UI</title>
<link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui.css"/>
<style>body{margin:0;background:#fafafa}</style>
</head>
<body>
<div id="swagger-ui"></div>
<script src="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui-bundle.js" crossorigin></script>
<script>
window.onload = function () {
  window.ui = SwaggerUIBundle({
    url: "/openapi.json",
    dom_id: "#swagger-ui",
    deepLinking: true,
    presets: [SwaggerUIBundle.presets.apis],
    layout: "BaseLayout"
  });
};
</script>
<noscript>See <a href="/openapi.json">/openapi.json</a> for the raw OpenAPI document.</noscript>
</body>
</html>
"##;

const REDOC_UI_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1"/>
<title>AMDL API - ReDoc</title>
<style>body{margin:0;padding:0}</style>
</head>
<body>
<redoc spec-url="/openapi.json"></redoc>
<script src="https://cdn.jsdelivr.net/npm/redoc@next/bundles/redoc.standalone.js"></script>
<noscript>See <a href="/openapi.json">/openapi.json</a> for the raw OpenAPI document.</noscript>
</body>
</html>
"##;

async fn swagger_ui() -> Response {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        SWAGGER_UI_HTML,
    )
        .into_response()
}

async fn redoc_ui() -> Response {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        REDOC_UI_HTML,
    )
        .into_response()
}

pub fn build_router(state: AppState) -> Router {
    let api = Router::new()
        .route("/api/health", get(health))
        .route("/api/info", get(info))
        .route("/api/settings", get(get_settings).post(save_settings))
        .route("/api/native/status", get(native::native_status))
        .route("/api/native/mode", post(native::native_mode))
        .route("/api/native/test", post(native::native_test))
        .route("/api/native/login", post(native::native_login))
        .route("/api/native/login/2fa", post(native::native_login_2fa))
        .route("/api/native/logout", post(native::native_logout))
        .route("/api/native/sync-session", post(native::native_sync_session))
        .route("/api/wrapper/status", get(wrapper::wrapper_status))
        .route("/api/wrapper/test", post(wrapper::wrapper_test))
        .route("/api/account", get(library::account_status))
        .route("/api/account/logout", post(library::logout))
        .route("/api/library/songs", get(library::library_songs))
        .route("/api/library/export", post(library::export_library))
        .route("/api/catalog/search", get(library::catalog_search))
        .route(
            "/api/catalog/search/history",
            get(library::catalog_search_history).delete(library::clear_catalog_search_history),
        )
        .route("/api/lyrics", get(library::lyrics_for_song))
        .route("/api/playback/prepare", post(playback::prepare_playback))
        .route("/api/playback/audio/{id}", get(playback::playback_audio))
        .route("/api/local/tracks", get(local_library::list_tracks))
        .route("/api/local/tracks/{id}", delete(local_library::remove_track))
        .route("/api/local/import", post(local_library::import_tracks))
        .route("/api/local/export", post(local_library::export_tracks))
        .route("/api/local/audio/{id}", get(local_library::local_audio))
        .route("/api/local/lyrics/{id}", get(local_library::local_lyrics))
        .route("/api/local/artwork/{id}", get(local_library::local_artwork))
        .route("/api/dependencies", get(check_dependencies))
        .route("/api/dependencies/download-progress", get(dep_progress))
        .route("/api/system/check-update", get(check_update))
        .route("/api/temp", delete(clean_temp))
        .route("/api/tasks", post(submit_task).get(list_tasks).delete(clear_tasks))
        .route("/api/tasks/{task_id}", get(get_task).delete(cancel_task))
        .route("/api/ws/{task_id}", get(task_ws))
        // Catch-all so unknown API paths return JSON 404 instead of falling
        // through to the SPA index.html fallback below.
        .route("/api/{*rest}", any(api_not_found))
        // Interactive API docs (mirrors FastAPI's docs_url / redoc_url).
        .route("/docs", get(swagger_ui))
        .route("/redoc", get(redoc_ui))
        .route("/openapi.json", get(openapi_document))
        .with_state(state.clone());

    let router = api.layer(middleware::from_fn_with_state(state.clone(), auth_middleware));
    // Outermost so preflight OPTIONS is answered before auth middleware.
    let router = match cors_from_env() {
        Some(cors) => router.layer(cors),
        None => router,
    };

    if let Some(dir) = &state.frontend_dir {
        // SPA fallback: unknown non-API paths serve index.html so deep links
        // survive a reload (mirrors src/amdl/server.py).
        // `.fallback` (not `.not_found_service`) keeps the file's 200 status.
        let serve = ServeDir::new(dir)
            .append_index_html_on_directories(true)
            .fallback(ServeFile::new(dir.join("index.html")));
        router.fallback_service(serve)
    } else {
        router.fallback(|| async { (StatusCode::NOT_FOUND, "frontend build not found") })
    }
}

/// Serve the router on an already-bound listener with connect info attached
/// (needed for loopback checks). Used by the Tauri desktop shell to start on
/// an ephemeral loopback port before creating the webview.
pub async fn serve_listener(
    state: AppState,
    listener: tokio::net::TcpListener,
) -> anyhow::Result<()> {
    // Check (and, on Windows/Linux, auto-download) external binaries in the
    // background, matching the legacy server's startup behaviour.
    deps::ensure_dependencies_async();
    {
        let warm = state.clone();
        tokio::spawn(async move { library::warm_account(&warm).await; });
        // Catalog client is built lazily on first search/lyrics request instead
        // of scraping a developer token on every launch.
        let warm = state.clone();
        let native = state.native.clone();
        tokio::spawn(async move {
            match native.ensure_running().await {
                Ok(url) => {
                    if session_sync::should_sync_on_startup() {
                        if let Err(err) = session_sync::sync_from_native(&url, &warm.caches).await {
                            tracing::debug!(error = %err, "native web session sync skipped");
                        }
                    }
                }
                Err(err) => tracing::debug!(error = %err, "bundled native runtime not ready yet"),
            }
        });
    }
    let app = build_router(state.clone());
    let result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await;
    state.native.shutdown().await;
    result?;
    Ok(())
}

/// Bind `addr` and serve the router.
pub async fn serve(state: AppState, addr: SocketAddr) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    serve_listener(state, listener).await
}

// ── Handlers ────────────────────────────────────────────────────────────

async fn health() -> Json<Value> {
    Json(json!({"status": "ok", "version": VERSION}))
}

async fn info() -> Json<ApiInfo> {
    Json(ApiInfo::current())
}

async fn get_settings() -> Json<Value> {
    Json(settings::load())
}

async fn save_settings(State(state): State<AppState>, Json(payload): Json<Value>) -> Response {
    if !payload.is_object() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"detail": "settings payload must be an object"})),
        )
            .into_response();
    }
    // When the bundled helper is running, its ephemeral loopback URL is the
    // source of truth; never let a stale settings form overwrite it.
    let mut patch = payload;
    // If the user points cookies_path at a custom file, drop the native-sync
    // marker so logout never deletes their imported cookies.
    if let Some(obj) = patch.as_object_mut() {
        if let Some(cookies) = obj.get("cookies_path").and_then(Value::as_str) {
            let managed = library::session_cookies_path().to_string_lossy().to_string();
            if cookies.trim() != managed {
                obj.insert("cookies_source".into(), json!(""));
            }
        }
    }
    if native_embedded::NativeSupervisor::embedded_allowed() {
        if let Some(url) = state.native.running_url().await {
            if let Some(obj) = patch.as_object_mut() {
                obj.insert("native_lite_url".into(), json!(url));
                obj.insert("native_lite_embedded".into(), json!(true));
            }
        }
    }
    match settings::merge_and_save(&patch) {
        Ok(_) => {
            // Account/library caches are keyed by cookies_path; any settings
            // change may switch the active account, so drop both.
            state.caches.clear();
            // Re-warm the catalog client in the background so the next
            // search/lyrics call does not pay the developer-token scrape.
            let warm = state.clone();
            tokio::spawn(async move { library::warm_account(&warm).await; });
            let warm = state.clone();
            tokio::spawn(async move { library::warm_catalog_api(&warm).await; });
            Json(json!({"status": "ok"})).into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"detail": err.to_string()})),
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize, Default)]
struct DepQuery {
    ffmpeg_path: Option<String>,
    nm3u8dlre_path: Option<String>,
    mp4box_path: Option<String>,
    ffprobe_path: Option<String>,
}

async fn check_dependencies(Query(q): Query<DepQuery>) -> Json<Value> {
    let specs = [
        ("ffmpeg", q.ffmpeg_path.as_deref()),
        ("ffprobe", q.ffprobe_path.as_deref()),
        ("MP4Box", q.mp4box_path.as_deref()),
        ("N_m3u8DL-RE", q.nm3u8dlre_path.as_deref()),
    ];
    let mut deps = Vec::new();
    let mut all_ok = true;
    for (name, explicit) in specs {
        let item = deps::find_executable(name, explicit).await;
        all_ok &= item.found;
        deps.push(item);
    }
    Json(json!({"all_ok": all_ok, "dependencies": deps}))
}

async fn dep_progress() -> Json<Value> {
    let mut progress = deps::get_progress();
    for name in ["ffmpeg", "ffprobe", "MP4Box", "N_m3u8DL-RE"] {
        if deps::is_binary_available(name, None) {
            progress.insert(
                name.to_string(),
                deps::DepProgress {
                    status: "ok".into(),
                    progress: 100.0,
                    error: String::new(),
                },
            );
        }
    }
    Json(json!({"dependencies": progress}))
}

// ── Update check (frontend settings page) ──────────────────────────────

const UPDATE_URL: &str =
    "https://api.github.com/repos/wenfeng110402/AppleMusic-Downloader/releases/latest";
const UPDATE_CACHE_TTL: Duration = Duration::from_secs(600);

#[derive(serde::Deserialize, Default)]
struct UpdateQuery {
    force: Option<bool>,
}

fn parse_version(ver: &str) -> Vec<u64> {
    let clean: String = ver
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    clean
        .split('.')
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}

fn default_update_payload() -> Value {
    json!({
        "has_update": false,
        "current_version": VERSION,
        "latest_version": VERSION,
        "release_notes": "",
        "release_url": "https://github.com/wenfeng110402/AppleMusic-Downloader/releases",
    })
}

fn update_cache() -> &'static std::sync::Mutex<Option<(std::time::Instant, Value)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(std::time::Instant, Value)>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

async fn check_update(Query(q): Query<UpdateQuery>) -> Json<Value> {
    let now = std::time::Instant::now();
    if !q.force.unwrap_or(false) {
        if let Ok(cache) = update_cache().lock() {
            if let Some((ts, data)) = cache.as_ref() {
                if now.duration_since(*ts) < UPDATE_CACHE_TTL {
                    return Json(data.clone());
                }
            }
        }
    }

    let mut payload = default_update_payload();
    if let Ok(client) = reqwest::Client::builder()
        .user_agent(format!("AppleMusicDownloader/{VERSION}"))
        .timeout(Duration::from_secs(6))
        .build()
    {
        if let Ok(resp) = client
            .get(UPDATE_URL)
            .header("Accept", "application/vnd.github.v3+json")
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(data) = resp.json::<Value>().await {
                    let tag = data
                        .get("tag_name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim_start_matches('v');
                    let latest = if tag.is_empty() {
                        VERSION.to_string()
                    } else {
                        tag.to_string()
                    };
                    payload = json!({
                        "has_update": parse_version(&latest) > parse_version(VERSION),
                        "current_version": VERSION,
                        "latest_version": latest,
                        "release_notes": data.get("body").and_then(|v| v.as_str()).unwrap_or(""),
                        "release_url": data.get("html_url").and_then(|v| v.as_str())
                            .unwrap_or("https://github.com/wenfeng110402/AppleMusic-Downloader/releases"),
                    });
                }
            }
        }
    }
    if let Ok(mut cache) = update_cache().lock() {
        *cache = Some((now, payload.clone()));
    }
    Json(payload)
}

async fn clean_temp() -> Json<Value> {
    let count = tokio::task::spawn_blocking(|| {
        let dir = paths::temp_dir();
        let mut count = 0u32;
        if dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let ok = if path.is_dir() {
                        std::fs::remove_dir_all(&path).is_ok()
                    } else {
                        std::fs::remove_file(&path).is_ok()
                    };
                    if ok {
                        count += 1;
                    }
                }
            }
        }
        count + amdl_core::playback::clear_cache()
    })
    .await
    .unwrap_or(0);
    Json(json!({"message": format!("Cleaned {count} items from temp directory")}))
}

async fn submit_task(
    State(state): State<AppState>,
    Json(mut options): Json<DownloadOptions>,
) -> Response {
    // Always download the highest quality Apple offers for the track. Legacy
    // `codec_song` values in settings.json (e.g. "aac-web") must never cap the
    // quality of new downloads; the engine steps down only when a tier is not
    // available or cannot be decrypted.
    options.codec_song = SongCodec::Ask;
    options.normalise();
    if let Err(err) = options.validate() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"detail": err.to_string()})),
        )
            .into_response();
    }
    match state.tasks.submit(options).await {
        Ok(task_id) => Json(json!({
            "task_id": task_id,
            "status": "pending",
            "message": "任务已提交",
        }))
        .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"detail": err})),
        )
            .into_response(),
    }
}

async fn list_tasks(
    State(state): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Json<Value> {
    let include_logs = q
        .get("include_logs")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);
    let tasks = state.tasks.list(include_logs).await;
    let total = tasks.len();
    Json(json!({"tasks": tasks, "total": total}))
}

async fn get_task(State(state): State<AppState>, AxumPath(task_id): AxumPath<String>) -> Response {
    match state.tasks.get(&task_id).await {
        Some(info) => Json(info).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"detail": format!("Task not found: {task_id}")})),
        )
            .into_response(),
    }
}

async fn cancel_task(
    State(state): State<AppState>,
    AxumPath(task_id): AxumPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let delete = q.get("delete").map(|v| v == "true" || v == "1").unwrap_or(false);
    if state.tasks.cancel(&task_id, delete).await {
        Json(json!({"message": "Task cancelled"})).into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"detail": format!("Task not found or finished: {task_id}")})),
        )
            .into_response()
    }
}

async fn clear_tasks(State(state): State<AppState>) -> Json<Value> {
    let removed = state.tasks.clear_finished().await;
    Json(json!({"message": format!("Cleared {removed} finished tasks")}))
}

// ── WebSocket ───────────────────────────────────────────────────────────

async fn task_ws(
    State(state): State<AppState>,
    AxumPath(task_id): AxumPath<String>,
    ws: WebSocketUpgrade,
) -> Response {
    let receiver = match state.tasks.subscribe(&task_id).await {
        Some(rx) => rx,
        None => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"detail": format!("Task not found: {task_id}")})),
            )
                .into_response();
        }
    };
    let snapshot = state.tasks.get(&task_id).await;
    ws.on_upgrade(move |socket| handle_ws(socket, receiver, snapshot))
}

async fn handle_ws(
    socket: WebSocket,
    mut receiver: broadcast::Receiver<Value>,
    snapshot: Option<amdl_core::task::TaskInfo>,
) {
    let (mut sender, mut inbound) = socket.split();

    let subscribed = json!({
        "type": "subscribed",
        "task_id": snapshot.as_ref().map(|t| t.id.clone()),
        "status": snapshot.as_ref().map(|t| t.status),
    });
    if sender.send(Message::Text(subscribed.to_string().into())).await.is_err() {
        return;
    }
    if let Some(info) = &snapshot {
        let payload = json!({
            "type": "status",
            "task_id": info.id,
            "status": info.status,
            "progress": info.progress,
            "error_count": info.error_count,
            "message": info.message,
            "parsing": info.parsing,
            "output_dir": info.output_dir,
            "updated_at": info.updated_at,
        });
        if sender.send(Message::Text(payload.to_string().into())).await.is_err() {
            return;
        }
    }

    loop {
        tokio::select! {
            msg = receiver.recv() => {
                match msg {
                    Ok(value) => {
                        if sender.send(Message::Text(value.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            inbound_msg = inbound.next() => {
                match inbound_msg {
                    Some(Ok(Message::Text(text))) => {
                        if text == "ping" {
                            let _ = sender.send(Message::Text(json!({"type": "pong"}).to_string().into())).await;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}

/// Re-exported so callers can check a task's status without depending on core.
pub use amdl_core::task::TaskInfo as PublicTaskInfo;

#[allow(dead_code)]
fn _unused(_: TaskStatus, _: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;
    use amdl_core::task::StubExecutor;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use tower::ServiceExt;

    fn test_state(token: &str) -> AppState {
        let mut st = AppState::new(Arc::new(StubExecutor));
        st.api_token = token.to_string();
        st.frontend_dir = None;
        st
    }

    async fn body_json(resp: Response) -> Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn health_is_public() {
        let app = build_router(test_state("secret"));
        let resp = app
            .oneshot(HttpRequest::get("/api/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["status"], "ok");
    }

    #[tokio::test]
    async fn info_lists_supported_drm_and_unsupported_capabilities() {
        let app = build_router(test_state("secret"));
        let resp = app
            .oneshot(
                HttpRequest::get("/api/info")
                    .header("authorization", "Bearer secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["supported_drm_backends"][0]["value"], "widevine");
        assert_eq!(
            body["supported_drm_backends"].as_array().map(Vec::len),
            Some(1)
        );
        let ids: Vec<&str> = body["unsupported_capabilities"]
            .as_array()
            .expect("unsupported_capabilities array")
            .iter()
            .map(|item| item["id"].as_str().expect("id"))
            .collect();
        assert!(ids.contains(&"playready"), "{ids:?}");
        // G-15/G-16 implemented post and artist pages, so they must no longer
        // be advertised as unsupported.
        assert!(!ids.contains(&"post") && !ids.contains(&"artist"), "{ids:?}");
    }

    #[tokio::test]
    async fn token_is_enforced() {
        let app = build_router(test_state("secret"));
        let resp = app
            .clone()
            .oneshot(HttpRequest::get("/api/info").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        let resp = app
            .oneshot(
                HttpRequest::get("/api/info")
                    .header("authorization", "Bearer secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    /// `(METHOD, path)` pairs collected from `.route(...)` calls inside
    /// `build_router` (the catch-all `/api/{*rest}` is excluded).
    fn router_operations_from_source() -> std::collections::BTreeSet<(String, String)> {
        let source = include_str!("lib.rs");
        let start = source.find("pub fn build_router").expect("build_router");
        let tail = &source[start..];
        let end_rel = tail.find("let router = api.layer").expect("router end");
        let body = &tail[..end_rel];
        let mut ops = std::collections::BTreeSet::new();
        let mut cursor = 0;
        while let Some(found) = body[cursor..].find(".route(") {
            let args_start = cursor + found + ".route(".len();
            let bytes = body.as_bytes();
            let mut i = args_start;
            let mut depth = 1i32;
            let mut in_string = false;
            let mut args = String::new();
            while i < bytes.len() && depth > 0 {
                let byte = bytes[i];
                if byte == b'"' {
                    in_string = !in_string;
                    args.push('"');
                } else if in_string {
                    args.push(byte as char);
                } else if byte == b'(' {
                    depth += 1;
                    args.push('(');
                } else if byte == b')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    args.push(')');
                } else {
                    args.push(byte as char);
                }
                i += 1;
            }
            cursor = i + 1;

            let mut parts = args.splitn(2, ',');
            let path = parts
                .next()
                .unwrap_or_default()
                .trim()
                .trim_matches('"')
                .to_string();
            let expr = parts.next().unwrap_or_default();
            if path.is_empty() || path.contains("{*") {
                continue;
            }
            let mut expr_depth = 0i32;
            let mut word = String::new();
            for ch in expr.chars() {
                if ch == '(' {
                    let method = match word.trim() {
                        "get" => Some("GET"),
                        "post" => Some("POST"),
                        "put" => Some("PUT"),
                        "patch" => Some("PATCH"),
                        "delete" => Some("DELETE"),
                        _ => None,
                    };
                    if expr_depth == 0 {
                        if let Some(method) = method {
                            ops.insert((method.to_string(), path.clone()));
                        }
                    }
                    expr_depth += 1;
                    word.clear();
                } else if ch == ')' {
                    expr_depth -= 1;
                    word.clear();
                } else if ch.is_ascii_alphanumeric() || ch == '_' {
                    word.push(ch);
                } else {
                    word.clear();
                }
            }
        }
        ops
    }

    #[test]
    fn openapi_document_matches_router_routes() {
        let actual = router_operations_from_source();
        let doc: Value = serde_json::from_str(OPENAPI_JSON).expect("openapi.json must be valid JSON");
        let mut documented = std::collections::BTreeSet::new();
        for (path, item) in doc["paths"].as_object().expect("paths object") {
            for method in item.as_object().expect("path item").keys() {
                let upper = method.to_ascii_uppercase();
                if ["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&upper.as_str()) {
                    documented.insert((upper, path.clone()));
                }
            }
        }
        assert_eq!(
            documented, actual,
            "openapi.json and build_router() are out of sync"
        );
        assert_eq!(
            doc["info"]["version"].as_str().unwrap_or_default(),
            VERSION,
            "openapi.json info.version must match VERSION"
        );
    }

    #[tokio::test]
    async fn docs_endpoints_serve_ui_and_spec() {
        let app = build_router(test_state("secret"));

        let resp = app
            .clone()
            .oneshot(HttpRequest::get("/docs").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/html"));
        let html = String::from_utf8(
            axum::body::to_bytes(resp.into_body(), 1 << 20)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("Swagger UI"));
        assert!(html.contains("/openapi.json"));

        let resp = app
            .clone()
            .oneshot(HttpRequest::get("/redoc").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let html = String::from_utf8(
            axum::body::to_bytes(resp.into_body(), 1 << 20)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("ReDoc"));
        assert!(html.contains(r#"spec-url="/openapi.json""#));

        // Spec and UI stay reachable even when AMDL_API_TOKEN protects /api/*.
        let resp = app
            .oneshot(HttpRequest::get("/openapi.json").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("application/json"));
        let doc = body_json(resp).await;
        assert_eq!(doc["openapi"], "3.0.3");
        assert_eq!(doc["info"]["title"], "AMDL API");
        assert_eq!(doc["info"]["version"], VERSION);
        assert!(doc["paths"]["/api/health"]["get"].is_object());
        assert!(doc["paths"]["/api/ws/{task_id}"]["get"].is_object());
        assert_eq!(doc["paths"]["/api/health"]["get"]["security"], json!([]));
    }

    #[tokio::test]
    async fn docs_routes_win_over_spa_fallback_and_keep_api_404() {
        let dir = std::env::temp_dir().join(format!("amdl-docs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<html>app-shell</html>").unwrap();
        let mut st = test_state("");
        st.frontend_dir = Some(dir.clone());
        let app = build_router(st);

        let resp = app
            .clone()
            .oneshot(HttpRequest::get("/docs").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let html = String::from_utf8(
            axum::body::to_bytes(resp.into_body(), 1 << 20)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("Swagger UI"));
        assert!(!html.contains("app-shell"));

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get("/library/albums/123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        assert_eq!(&body[..], b"<html>app-shell</html>");

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get("/openapi.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(body_json(resp).await["openapi"], "3.0.3");

        let resp = app
            .oneshot(
                HttpRequest::get("/api/does-not-exist")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(body_json(resp).await["detail"], "Not Found");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn allowed_host_blocks_foreign_host_and_origin() {
        let mut st = test_state("secret");
        st.allowed_host = Some("127.0.0.1:9123".into());
        let app = build_router(st);
        let auth = "authorization";
        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get("/api/info")
                    .header("host", "127.0.0.1:9123")
                    .header(auth, "Bearer secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get("/api/info")
                    .header("host", "evil.example:9123")
                    .header(auth, "Bearer secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get("/api/info")
                    .header("host", "127.0.0.1:9123")
                    .header("origin", "http://evil.example")
                    .header(auth, "Bearer secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // Host/Origin guard applies to `/api/health` too when desktop sets it.
        let resp = app
            .oneshot(
                HttpRequest::get("/api/health")
                    .header("host", "evil.example:9123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn settings_merge_roundtrip() {
        let dir = std::env::temp_dir().join(format!("amdl-srv-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let guard = EnvVar::set("AMDL_DATA_DIR", dir.to_str().unwrap());
        let app = build_router(test_state(""));

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::post("/api/settings")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"theme":"dark"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let resp = app
            .oneshot(HttpRequest::get("/api/settings").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let body = body_json(resp).await;
        assert_eq!(body["theme"], "dark");
        drop(guard);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn submit_rejects_invalid_options() {
        let app = build_router(test_state(""));
        let resp = app
            .oneshot(
                HttpRequest::post("/api/tasks")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"urls":[],"cookies_path":""}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn dependencies_endpoint_reports_four_items() {
        let app = build_router(test_state(""));
        let resp = app
            .oneshot(HttpRequest::get("/api/dependencies").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        let items = body["dependencies"].as_array().unwrap();
        assert_eq!(items.len(), 4);
        let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["ffmpeg", "ffprobe", "MP4Box", "N_m3u8DL-RE"]);
        for item in items {
            assert!(item["found"].is_boolean());
            assert!(item.get("version").is_some());
        }
    }

    #[tokio::test]
    async fn spa_fallback_serves_index_but_unknown_api_stays_json_404() {
        let dir = std::env::temp_dir().join(format!("amdl-spa-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("index.html"),
            "<!doctype html><html><body>app-shell</body></html>",
        )
        .unwrap();
        let mut st = test_state("");
        st.frontend_dir = Some(dir.clone());
        let app = build_router(st);

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get("/library/albums/123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let body = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
        assert_eq!(
            status,
            StatusCode::OK,
            "body={}",
            String::from_utf8_lossy(&body)
        );
        assert!(String::from_utf8_lossy(&body).contains("app-shell"));

        let resp = app
            .oneshot(
                HttpRequest::get("/api/does-not-exist")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = body_json(resp).await;
        assert_eq!(body["detail"], "Not Found");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn cors_is_off_by_default_and_honours_the_allowlist() {
        let previous = std::env::var_os("AMDL_CORS_ORIGINS");
        let restore = EnvVar {
            key: "AMDL_CORS_ORIGINS",
            old: previous.clone(),
        };
        std::env::remove_var("AMDL_CORS_ORIGINS");

        // Default: no CORS headers at all.
        let app = build_router(test_state(""));
        let resp = app
            .oneshot(
                HttpRequest::get("/api/health")
                    .header("origin", "http://evil.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(resp.headers().get("access-control-allow-origin").is_none());

        // Allowlisted origin gets the header; other origins do not.
        std::env::set_var("AMDL_CORS_ORIGINS", "http://allowed.test:3000");
        let app = build_router(test_state(""));
        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get("/api/health")
                    .header("origin", "http://allowed.test:3000")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("http://allowed.test:3000")
        );

        let resp = app
            .clone()
            .oneshot(
                HttpRequest::get("/api/health")
                    .header("origin", "http://evil.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(resp.headers().get("access-control-allow-origin").is_none());

        // Preflight is answered by the CORS layer before auth middleware.
        let resp = app
            .oneshot(
                HttpRequest::builder()
                    .method("OPTIONS")
                    .uri("/api/tasks")
                    .header("origin", "http://allowed.test:3000")
                    .header("access-control-request-method", "POST")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers().get("access-control-allow-origin").is_some());

        drop(restore);
        if let Some(old) = previous {
            std::env::set_var("AMDL_CORS_ORIGINS", old);
        }
    }

    #[test]
    fn update_version_comparison_matches_legacy() {
        assert_eq!(parse_version("v2.5.2"), vec![2, 5, 2]);
        assert_eq!(parse_version("3.0.0-beta.1"), vec![3, 0, 0, 1]);
        assert!(parse_version("v3.0.0") > parse_version(VERSION));
        assert!(!(parse_version("v2.5.1") > parse_version(VERSION)));
        let fallback = default_update_payload();
        assert_eq!(fallback["current_version"], VERSION);
        assert_eq!(fallback["has_update"], false);
    }

    struct EnvVar {
        key: &'static str,
        old: Option<std::ffi::OsString>,
    }
    impl EnvVar {
        fn set(key: &'static str, value: &str) -> Self {
            let old = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, old }
        }
    }
    impl Drop for EnvVar {
        fn drop(&mut self) {
            match self.old.take() {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }
}
