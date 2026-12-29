//! HTTP + WebSocket API server (axum). Routes and payloads mirror the legacy
//! FastAPI implementation in `src/amdl/server.py`.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path as AxumPath, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::broadcast;

use amdl_core::options::DownloadOptions;
use amdl_core::paths;
use amdl_core::settings;
use amdl_core::task::{DownloadExecutor, TaskManager, TaskStatus};
use amdl_core::{ApiInfo, VERSION};

#[derive(Clone)]
pub struct AppState {
    pub tasks: Arc<TaskManager>,
    pub api_token: String,
    pub frontend_dir: Option<PathBuf>,
}

impl AppState {
    pub fn new(executor: Arc<dyn DownloadExecutor>) -> Self {
        Self {
            tasks: Arc::new(TaskManager::new(1, executor)),
            api_token: std::env::var("AMDL_API_TOKEN").unwrap_or_default().trim().to_string(),
            frontend_dir: default_frontend_dir(),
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

/// Enforce the same access rules as the Python server:
/// - `/api/health` is public
/// - with `AMDL_API_TOKEN` set, every other `/api/*` call must present it
/// - without a token only loopback clients may call `/api/*`
/// - non-API paths (static assets) are always served
async fn auth_middleware(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if !path.starts_with("/api/") || path == "/api/health" {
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

    // WebSocket cross-origin guard: browsers always send Origin; if present it
    // must match the Host header (blocks malicious pages from driving the API).
    if req.headers().contains_key(header::UPGRADE) {
        if let Some(origin) = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok());
            let origin_host = origin
                .split("://")
                .nth(1)
                .map(|rest| rest.split('/').next().unwrap_or(rest));
            if let (Some(oh), Some(h)) = (origin_host, host) {
                if !oh.eq_ignore_ascii_case(h) {
                    return (StatusCode::FORBIDDEN, Json(json!({"detail": "Forbidden"}))).into_response();
                }
            }
        }
    }

    next.run(req).await
}

pub fn build_router(state: AppState) -> Router {
    let api = Router::new()
        .route("/api/health", get(health))
        .route("/api/info", get(info))
        .route("/api/settings", get(get_settings).post(save_settings))
        .route("/api/dependencies", get(check_dependencies))
        .route("/api/dependencies/download-progress", get(dep_progress))
        .route("/api/temp", delete(clean_temp))
        .route("/api/tasks", post(submit_task).get(list_tasks).delete(clear_tasks))
        .route("/api/tasks/{task_id}", get(get_task).delete(cancel_task))
        .route("/api/ws/{task_id}", get(task_ws))
        .with_state(state.clone());

    let router = api.layer(middleware::from_fn_with_state(state.clone(), auth_middleware));

    if let Some(dir) = &state.frontend_dir {
        let serve = tower_http::services::ServeDir::new(dir)
            .append_index_html_on_directories(true);
        router.fallback_service(serve)
    } else {
        router.fallback(|| async { (StatusCode::NOT_FOUND, "frontend build not found") })
    }
}

/// Serve the router with connect info attached (needed for loopback checks).
pub async fn serve(state: AppState, addr: SocketAddr) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let app = build_router(state);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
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

async fn save_settings(Json(payload): Json<Value>) -> Response {
    if !payload.is_object() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"detail": "settings payload must be an object"})),
        )
            .into_response();
    }
    match settings::merge_and_save(&payload) {
        Ok(_) => Json(json!({"status": "ok"})).into_response(),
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

fn find_executable(name: &str, explicit: Option<&str>) -> (bool, Option<String>) {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = explicit.filter(|s| !s.trim().is_empty()) {
        candidates.push(PathBuf::from(p));
    }
    candidates.push(paths::bin_dir().join(name));
    candidates.push(PathBuf::from(name));

    for candidate in candidates {
        if candidate.is_file() {
            return (true, Some(candidate.to_string_lossy().to_string()));
        }
        // Bare names: search PATH.
        if candidate.components().count() == 1 {
            if let Some(found) = search_path(&candidate.to_string_lossy()) {
                return (true, Some(found.to_string_lossy().to_string()));
            }
        }
    }
    (false, None)
}

fn search_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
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
        let (found, path) = find_executable(name, explicit);
        all_ok &= found;
        deps.push(json!({"name": name, "found": found, "path": path, "version": Value::Null}));
    }
    Json(json!({"all_ok": all_ok, "dependencies": deps}))
}

async fn dep_progress() -> Json<Value> {
    let names = ["ffmpeg", "ffprobe", "MP4Box", "N_m3u8DL-RE"];
    let mut deps = serde_json::Map::new();
    for name in names {
        let (found, _) = find_executable(name, None);
        if found {
            deps.insert(
                name.to_string(),
                json!({"status": "ok", "progress": 100, "error": ""}),
            );
        }
    }
    Json(json!({"dependencies": deps}))
}

async fn clean_temp() -> Json<Value> {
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
    Json(json!({"message": format!("Cleaned {count} items from temp directory")}))
}

async fn submit_task(
    State(state): State<AppState>,
    Json(mut options): Json<DownloadOptions>,
) -> Response {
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
            "logs": info.logs,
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
