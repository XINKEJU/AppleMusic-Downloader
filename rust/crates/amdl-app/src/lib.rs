//! Tauri 2 desktop shell for AMDL.
//!
//! The embedded axum server binds an ephemeral loopback port before the main
//! window is created, and the webview loads it directly (`http://127.0.0.1:<port>`).
//! That keeps all frontend `/api/*` and `/ws/*` requests same-origin, so the
//! Next.js static export works without any code changes or CORS shims.
//!
//! A per-launch random API token is injected into the webview via
//! `initialization_script` (never exposed in the URL or HTML), and the server
//! checks Host/Origin on every API call. See `menu`, `fs_ops`, `dialogs` and
//! `auth` for the individual feature modules.

mod auth;
mod dialogs;
mod fs_ops;
mod macos_integration;
mod menu;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

pub use auth::APPLE_LOGIN_LABEL;
pub use menu::MENU_ACTIONS;

pub const WINDOW_TITLE: &str = "Apple Music Downloader";
/// Default content size of the main window. The app has few screens, so a
/// compact window keeps the tool feeling light instead of a mostly-empty canvas.
pub const MAIN_WINDOW_WIDTH: f64 = 1180.0;
pub const MAIN_WINDOW_HEIGHT: f64 = 780.0;
pub const MIN_WINDOW_WIDTH: f64 = 900.0;
pub const MIN_WINDOW_HEIGHT: f64 = 620.0;

/// Locate the Next.js static export (`out/index.html`).
///
/// Order: `AMDL_FRONTEND_DIR`, sidecar resources next to the executable,
/// the source tree (development), then the current working directory.
pub fn resolve_frontend_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("AMDL_FRONTEND_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            // Windows/Linux sidecar resources and a next-to-executable copy.
            candidates.push(parent.join("resources").join("frontend"));
            candidates.push(parent.join("frontend"));
            // macOS .app bundle: Contents/MacOS/<bin> -> Contents/Resources/frontend.
            if let Some(contents) = parent.parent() {
                candidates.push(contents.join("Resources").join("frontend"));
                candidates.push(contents.join("Resources").join("resources").join("frontend"));
            }
        }
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../src/frontend/out"),
    );
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("src/frontend/out"));
    }
    candidates
        .into_iter()
        .find(|dir| dir.join("index.html").is_file())
}

/// Whether `url` targets the embedded server on `port` (and not a lookalike
/// such as `http://127.0.0.1:<port>.evil.example/`).
pub fn is_local_url(url: &str, port: u16) -> bool {
    let prefix = format!("http://127.0.0.1:{port}");
    match url.strip_prefix(&prefix) {
        Some(rest) => {
            rest.is_empty()
                || rest.starts_with('/')
                || rest.starts_with('?')
                || rest.starts_with('#')
        }
        None => false,
    }
}

fn build_app_state(token: String, host: String) -> amdl_server::AppState {
    let mut state = amdl_server::AppState::new(Arc::new(amdl_core::engine::NativeExecutor));
    state.frontend_dir = resolve_frontend_dir();
    state.api_token = token;
    state.allowed_host = Some(host);
    state
}

/// Bind a non-blocking loopback listener synchronously, then hand it to the
/// server on the Tauri async runtime. Returns `(port, random_api_token)`.
pub fn start_embedded_server() -> Result<(u16, String), String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("无法绑定本地端口：{e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("无法设置非阻塞监听：{e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("无法读取监听端口：{e}"))?
        .port();
    let token = uuid::Uuid::new_v4().to_string();
    let host = format!("127.0.0.1:{port}");
    let state = build_app_state(token.clone(), host);

    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(listener) {
            Ok(listener) => listener,
            Err(err) => {
                tracing::error!(error = %err, "failed to adopt embedded listener");
                return;
            }
        };
        if let Err(err) = amdl_server::serve_listener(state, listener).await {
            tracing::error!(error = %err, "embedded server stopped");
        }
    });
    Ok((port, token))
}

fn initial_menu_locale() -> &'static str {
    let settings = amdl_core::settings::load();
    // `ui_language` is the UI/menu setting; `language` is the Apple Music
    // metadata language and is only honoured as a one-time legacy fallback.
    settings
        .get("ui_language")
        .or_else(|| settings.get("language"))
        .and_then(|v| v.as_str())
        .map(menu::menu_locale_for_language)
        .unwrap_or("zh")
}

/// Loopback port used as the single-instance lock. Matches the legacy Python
/// `_LOCK_PORT` in `src/amdl/server.py`; a second launch fails to bind it and
/// exits instead of spawning duplicate windows / native-lite helpers.
const INSTANCE_LOCK_PORT: u16 = 51_999;

/// Held for the lifetime of `run()`; dropping it releases the lock.
struct InstanceLock {
    _listener: std::net::TcpListener,
}

impl InstanceLock {
    /// `None` means another AMDL desktop instance already holds the port.
    fn acquire(port: u16) -> Option<Self> {
        std::net::TcpListener::bind(("127.0.0.1", port))
            .ok()
            .map(|listener| Self {
                _listener: listener,
            })
    }
}

/// Build and run the desktop application.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "amdl=info".into()),
        )
        .init();

    // Single-instance guard: keep the lock alive for the whole run, including
    // while the webview and the embedded server are active.
    let _instance_lock = match InstanceLock::acquire(INSTANCE_LOCK_PORT) {
        Some(lock) => lock,
        None => {
            tracing::warn!(
                port = INSTANCE_LOCK_PORT,
                "another AMDL desktop instance is already running — exiting"
            );
            return Ok(());
        }
    };

    // Relative paths from settings.json (e.g. "./Apple Music") are anchored to
    // the writable user data directory by `amdl_core::paths`, so no process-wide
    // `set_current_dir` is needed.
    let data_dir = amdl_core::paths::data_dir();
    std::fs::create_dir_all(&data_dir)
        .map_err(|e| format!("无法创建数据目录 {}：{e}", data_dir.display()))?;

    let (port, token) = start_embedded_server()?;

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            dialogs::pick_cookies_file,
            dialogs::pick_wvd_file,
            dialogs::pick_output_dir,
            dialogs::pick_save_path,
            dialogs::pick_audio_files,
            auth::apple_login,
            auth::apple_logout,
            fs_ops::open_output_folder,
            fs_ops::reveal_path,
            menu::set_menu_locale,
            menu::set_menu_state,
            macos_integration::update_now_playing,
        ])
        .setup(move |app| {
            let url: tauri::Url = format!("http://127.0.0.1:{port}/").parse()?;

            let locale = initial_menu_locale();
            menu::initialise(locale);
            let menu = menu::build_app_menu(app.handle(), locale, Default::default())?;
            app.set_menu(menu)?;
            let tray = macos_integration::setup_tray(app.handle())?;
            app.manage(tray);

            // Inject the per-launch token into the webview only, so no other
            // local process can read it from the HTML or the URL bar.
            let token_script = format!(
                "window.__AMDL_TOKEN__ = {};",
                serde_json::to_string(&token)?
            );
            let mut builder =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                    .title(WINDOW_TITLE)
                    .inner_size(MAIN_WINDOW_WIDTH, MAIN_WINDOW_HEIGHT)
                    .min_inner_size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)
                    .center()
                    .resizable(true)
                    .initialization_script(token_script)
                    .on_navigation(move |target| is_local_url(target.as_str(), port));
            // Apple Music-style chrome: let the sidebar extend under the
            // traffic lights (the webview adds top padding + drag regions).
            #[cfg(target_os = "macos")]
            {
                builder = builder
                    .title_bar_style(tauri::TitleBarStyle::Overlay)
                    .hidden_title(true);
            }
            let window = builder.build()?;
            // Kill macOS WKWebView's whole-window rubber-band bounce so
            // scrolling a non-scrollable page (or past a panel's edge) behaves
            // like a native app instead of an elastic web view.
            macos_integration::disable_window_scroll_elasticity(&window);
            #[cfg(target_os = "macos")]
            {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                    let _ = handle.run_on_main_thread({
                        let handle = handle.clone();
                        move || {
                            if let Some(win) = handle.get_webview_window("main") {
                                macos_integration::disable_window_scroll_elasticity(&win);
                            }
                        }
                    });
                });
            }
            // Finder → app drag-and-drop: import audio files/folders directly.
            let handle_for_drop = app.handle().clone();
            window.on_window_event(move |event| {
                if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                    if macos_integration::has_importable_paths(paths) {
                        macos_integration::handle_dropped_files(&handle_for_drop, paths);
                    }
                }
            });
            // Opening an audio file from Finder via file association launches a
            // second invocation with the path in argv (macOS LaunchServices).
            let opened: Vec<PathBuf> = std::env::args()
                .skip(1)
                .map(PathBuf::from)
                .filter(|p| macos_integration::has_importable_paths(std::slice::from_ref(p)))
                .collect();
            if !opened.is_empty() {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                    macos_integration::handle_dropped_files(&handle, &opened);
                });
            }
            Ok(())
        })
        .on_menu_event(menu::dispatch_menu_event)
        .run(tauri::generate_context!())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    #[test]
    fn navigation_guard_accepts_only_the_embedded_server() {
        assert!(is_local_url("http://127.0.0.1:8123", 8123));
        assert!(is_local_url("http://127.0.0.1:8123/", 8123));
        assert!(is_local_url("http://127.0.0.1:8123/api/health?a=1", 8123));
        assert!(!is_local_url("http://127.0.0.1:8124/", 8123));
        assert!(!is_local_url("http://127.0.0.1:8123.evil.example/", 8123));
        assert!(!is_local_url("https://127.0.0.1:8123/", 8123));
        assert!(!is_local_url("http://localhost:8123/", 8123));
    }

    #[test]
    fn resolve_frontend_dir_only_returns_existing_exports() {
        if let Some(dir) = resolve_frontend_dir() {
            assert!(dir.join("index.html").is_file(), "{}", dir.display());
        }
        let guard = std::env::var_os("AMDL_FRONTEND_DIR");
        std::env::set_var("AMDL_FRONTEND_DIR", "/definitely/not/a/frontend");
        assert_ne!(
            resolve_frontend_dir(),
            Some(PathBuf::from("/definitely/not/a/frontend"))
        );
        match guard {
            Some(v) => std::env::set_var("AMDL_FRONTEND_DIR", v),
            None => std::env::remove_var("AMDL_FRONTEND_DIR"),
        }
    }

    #[test]
    fn instance_lock_is_exclusive_until_released() {
        let first = InstanceLock::acquire(0).expect("ephemeral bind");
        let port = first
            ._listener
            .local_addr()
            .expect("local addr")
            .port();
        // A second instance cannot take the same port…
        assert!(InstanceLock::acquire(port).is_none());
        // …and can once the owning instance exits.
        drop(first);
        assert!(InstanceLock::acquire(port).is_some());
    }

    #[test]
    fn main_window_is_compact_and_resizable_above_a_floor() {
        assert_eq!((MAIN_WINDOW_WIDTH, MAIN_WINDOW_HEIGHT), (1180.0, 780.0));
        assert_eq!((MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT), (900.0, 620.0));
        const { assert!(MIN_WINDOW_WIDTH < MAIN_WINDOW_WIDTH && MIN_WINDOW_HEIGHT < MAIN_WINDOW_HEIGHT) };
    }

    #[tokio::test]
    async fn embedded_server_serves_frontend_and_api_same_origin() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        let mut state = amdl_server::AppState::with_store(
            Arc::new(amdl_core::engine::NativeExecutor),
            Arc::new(amdl_core::db::Store::open_in_memory().unwrap()),
        );
        state.frontend_dir = resolve_frontend_dir();
        state.api_token = "test-token".into();
        state.allowed_host = Some(addr.to_string());
        let server = tokio::spawn(async move { amdl_server::serve_listener(state, listener).await });

        let client = reqwest::Client::new();
        let health = client
            .get(format!("http://{addr}/api/health"))
            .send()
            .await
            .unwrap();
        assert_eq!(health.status(), 200);
        let body: serde_json::Value = health.json().await.unwrap();
        assert_eq!(body["status"], "ok");
        assert_eq!(body["version"], amdl_core::VERSION);

        let unauthorized = client
            .get(format!("http://{addr}/api/settings"))
            .header("host", addr.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(unauthorized.status(), 401);

        let authorized = client
            .get(format!("http://{addr}/api/settings"))
            .header("host", addr.to_string())
            .header("x-amdl-token", "test-token")
            .send()
            .await
            .unwrap();
        assert_eq!(authorized.status(), 200);

        if resolve_frontend_dir().is_some() {
            let index = client.get(format!("http://{addr}/")).send().await.unwrap();
            assert_eq!(index.status(), 200);
            let html = index.text().await.unwrap();
            assert!(html.contains("<html"), "frontend index.html was not served");
        }

        server.abort();
    }
}
