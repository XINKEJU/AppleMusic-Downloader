//! Tauri 2 desktop shell for AMDL.
//!
//! The embedded axum server binds an ephemeral loopback port before the main
//! window is created, and the webview loads it directly (`http://127.0.0.1:<port>`).
//! That keeps all frontend `/api/*` and `/ws/*` requests same-origin, so the
//! Next.js static export works without any code changes or CORS/token shims.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const WINDOW_TITLE: &str = "Apple Music Downloader";
/// Default content size of the main window. The app has few screens, so a
/// compact window keeps the tool feeling light instead of a mostly-empty canvas.
pub const MAIN_WINDOW_WIDTH: f64 = 940.0;
pub const MAIN_WINDOW_HEIGHT: f64 = 660.0;
pub const MIN_WINDOW_WIDTH: f64 = 760.0;
pub const MIN_WINDOW_HEIGHT: f64 = 540.0;

/// Apple ID sign-in happens in a dedicated webview window pointed at Apple's
/// own login page; we only read back the cookies afterwards.
pub const APPLE_LOGIN_LABEL: &str = "apple-login";
pub const APPLE_LOGIN_URL: &str = "https://music.apple.com/login";
const APPLE_LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
/// A full Safari UA avoids Apple's "browser not supported" interstitial that a
/// bare WKWebView user agent can trigger on idmsa.apple.com.
const SAFARI_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15";

/// Guards against two concurrent sign-in poll loops sharing one window.
static LOGIN_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

struct LoginFlagGuard;

impl Drop for LoginFlagGuard {
    fn drop(&mut self) {
        LOGIN_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
}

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

fn build_app_state() -> amdl_server::AppState {
    let mut state = amdl_server::AppState::new(Arc::new(amdl_core::engine::NativeExecutor));
    state.frontend_dir = resolve_frontend_dir();
    state
}

/// Bind a non-blocking loopback listener synchronously, then hand it to the
/// server on the Tauri async runtime. Returns the chosen port.
pub fn start_embedded_server() -> Result<u16, String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("failed to bind loopback listener: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("failed to set nonblocking: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("failed to read local address: {e}"))?
        .port();
    let state = build_app_state();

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
    Ok(port)
}

fn path_string(file: Option<tauri_plugin_dialog::FilePath>) -> Option<String> {
    file.and_then(|f| f.into_path().ok())
        .map(|p| p.to_string_lossy().to_string())
}

#[tauri::command]
async fn pick_cookies_file(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Cookies", &["txt"])
        .pick_file(move |file| {
            let _ = tx.send(file);
        });
    let file = rx.await.map_err(|e| e.to_string())?;
    Ok(path_string(file))
}

#[tauri::command]
async fn pick_wvd_file(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Widevine Device", &["wvd"])
        .pick_file(move |file| {
            let _ = tx.send(file);
        });
    let file = rx.await.map_err(|e| e.to_string())?;
    Ok(path_string(file))
}

#[tauri::command]
async fn pick_output_dir(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |dir| {
        let _ = tx.send(dir);
    });
    let dir = rx.await.map_err(|e| e.to_string())?;
    Ok(path_string(dir))
}

#[tauri::command]
async fn pick_save_path(
    app: tauri::AppHandle,
    default_name: String,
    extensions: Vec<String>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let exts: Vec<&str> = extensions
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    let mut builder = app.dialog().file().set_file_name(&default_name);
    if !exts.is_empty() {
        let label = exts[0].to_ascii_uppercase();
        builder = builder.add_filter(label, &exts);
    }
    builder.save_file(move |file| {
        let _ = tx.send(file);
    });
    let file = rx.await.map_err(|e| e.to_string())?;
    Ok(path_string(file))
}

// ── Apple ID web sign-in ────────────────────────────────────────────────

/// Keep only Apple-domain cookies from the webview cookie store and convert
/// them into the Netscape row type used by `cookies.txt`.
pub fn apple_cookies_from_webview(
    cookies: &[tauri::webview::Cookie<'_>],
) -> Vec<amdl_core::cookies::Cookie> {
    cookies
        .iter()
        .filter_map(|c| {
            let raw_domain = c.domain().unwrap_or("").to_string();
            let bare = raw_domain.trim_start_matches('.').to_ascii_lowercase();
            if !(bare == "apple.com" || bare.ends_with(".apple.com")) {
                return None;
            }
            let expires = match c.expires() {
                Some(cookie::Expiration::DateTime(dt)) => dt.unix_timestamp().max(0) as u64,
                _ => 0,
            };
            Some(amdl_core::cookies::Cookie {
                // `cookie` strips the leading dot; Netscape files (and the
                // Python/gamdl tooling) expect `.domain` for shared cookies.
                domain: format!(".{bare}"),
                flag: true,
                path: c.path().unwrap_or("/").to_string(),
                secure: c.secure().unwrap_or(true),
                expires,
                name: c.name().to_string(),
                value: c.value().to_string(),
                http_only: c.http_only().unwrap_or(false),
            })
        })
        .collect()
}

/// Write Apple cookies as a Netscape `cookies.txt` at `target` (atomic
/// replace) and return how many rows were written. Fails instead of writing a
/// file that lacks `media-user-token`, which would be useless downstream.
pub fn write_session_cookies_to(
    target: &Path,
    cookies: &[amdl_core::cookies::Cookie],
) -> Result<usize, String> {
    let text = amdl_core::cookies::to_netscape(cookies);
    let parsed = amdl_core::cookies::parse_netscape(&text);
    if amdl_core::cookies::find_apple_cookie(&parsed, "media-user-token").is_none() {
        return Err("media-user-token cookie was not captured".into());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("failed to create data dir: {e}"))?;
    }
    let tmp = target.with_extension("txt.tmp");
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| format!("failed to write cookies: {e}"))?;
    if target.exists() {
        std::fs::remove_file(target).map_err(|e| format!("failed to replace cookies: {e}"))?;
    }
    std::fs::rename(&tmp, target).map_err(|e| format!("failed to store cookies: {e}"))?;
    Ok(parsed.len())
}

/// Start (or focus) Apple's web sign-in page and wait until the
/// `media-user-token` cookie appears. Closing the window cancels the wait.
#[tauri::command]
async fn apple_login(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    if LOGIN_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        return Err("login_in_progress".into());
    }
    let _guard = LoginFlagGuard;

    let window: WebviewWindow = match app.get_webview_window(APPLE_LOGIN_LABEL) {
        Some(existing) => {
            let _ = existing.set_focus();
            existing
        }
        None => {
            let url: tauri::Url = APPLE_LOGIN_URL
                .parse()
                .map_err(|e| format!("invalid login url: {e}"))?;
            WebviewWindowBuilder::new(&app, APPLE_LOGIN_LABEL, WebviewUrl::External(url))
                .title("Sign in with Apple ID")
                .inner_size(460.0, 720.0)
                .min_inner_size(380.0, 560.0)
                .user_agent(SAFARI_USER_AGENT)
                .center()
                .build()
                .map_err(|e| format!("failed to open sign-in window: {e}"))?
        }
    };

    let started = std::time::Instant::now();
    let mut last_log = std::time::Instant::now();
    loop {
        if app.get_webview_window(APPLE_LOGIN_LABEL).is_none() {
            return Err("cancelled".into());
        }
        match window.cookies() {
            Ok(cookies) => {
                let apple = apple_cookies_from_webview(&cookies);
                if amdl_core::cookies::find_apple_cookie(&apple, "media-user-token").is_some() {
                    let target = amdl_server::library::session_cookies_path();
                    let count = write_session_cookies_to(&target, &apple)?;
                    let target_string = target.to_string_lossy().to_string();
                    amdl_core::settings::merge_and_save(
                        &serde_json::json!({ "cookies_path": target_string }),
                    )
                    .map_err(|e| format!("failed to save cookies path: {e}"))?;
                    let _ = window.close();
                    return Ok(serde_json::json!({
                        "cookies_path": target_string,
                        "cookie_count": count,
                    }));
                }
            }
            Err(err) => tracing::warn!(error = %err, "failed to read webview cookies"),
        }
        if last_log.elapsed() >= Duration::from_secs(5) {
            last_log = std::time::Instant::now();
            let url = window.url().map(|u| u.to_string()).unwrap_or_default();
            tracing::info!(%url, "waiting for Apple ID sign-in");
        }
        if started.elapsed() >= APPLE_LOGIN_TIMEOUT {
            let _ = window.close();
            return Err("timeout".into());
        }
        tokio::time::sleep(Duration::from_millis(1000)).await;
    }
}

/// Clear Apple cookies from the webview store, close the sign-in window and
/// remove the managed session file. The frontend also calls
/// `POST /api/account/logout` to flush the embedded server's caches.
#[tauri::command]
async fn apple_logout(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(main) = app.get_webview_window("main") {
        if let Ok(cookies) = main.cookies() {
            for cookie in cookies {
                let domain = cookie
                    .domain()
                    .unwrap_or("")
                    .trim_start_matches('.')
                    .to_ascii_lowercase();
                if domain == "apple.com" || domain.ends_with(".apple.com") {
                    let _ = main.delete_cookie(cookie);
                }
            }
        }
    }
    if let Some(login) = app.get_webview_window(APPLE_LOGIN_LABEL) {
        let _ = login.close();
    }
    amdl_server::library::clear_session_files();
    Ok(())
}

/// Build and run the desktop application.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "amdl=info".into()),
        )
        .init();

    // Finder-launched .app bundles inherit `/` as CWD, which is a read-only
    // sealed volume on macOS. Anchor relative paths from settings.json
    // (e.g. "./Apple Music") to the writable user data directory.
    let data_dir = amdl_core::paths::data_dir();
    std::fs::create_dir_all(&data_dir)
        .map_err(|e| format!("failed to create data dir {}: {e}", data_dir.display()))?;
    std::env::set_current_dir(&data_dir)
        .map_err(|e| format!("failed to set working dir {}: {e}", data_dir.display()))?;

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            pick_cookies_file,
            pick_wvd_file,
            pick_output_dir,
            pick_save_path,
            apple_login,
            apple_logout
        ])
        .setup(|app| {
            let port = start_embedded_server()?;
            let url: tauri::Url = format!("http://127.0.0.1:{port}/").parse()?;
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title(WINDOW_TITLE)
                .inner_size(MAIN_WINDOW_WIDTH, MAIN_WINDOW_HEIGHT)
                .min_inner_size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)
                .center()
                .resizable(true)
                .on_navigation(move |target| is_local_url(target.as_str(), port))
                .build()?;
            Ok(())
        })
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
    fn finds_static_frontend_export() {
        let dir = resolve_frontend_dir().expect("src/frontend/out must exist");
        assert!(dir.join("index.html").is_file(), "{}", dir.display());
    }

    #[test]
    fn main_window_is_compact_and_resizable_above_a_floor() {
        let (w, h) = (MAIN_WINDOW_WIDTH, MAIN_WINDOW_HEIGHT);
        let (min_w, min_h) = (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT);
        assert!((900.0..=960.0).contains(&w), "unexpected default width: {w}");
        assert!(h <= 700.0, "unexpected default height: {h}");
        assert!(min_w < w && min_h < h, "min size must stay below default size");
    }

    fn web_cookie(name: &str, value: &str, domain: &str) -> tauri::webview::Cookie<'static> {
        let mut builder = cookie::CookieBuilder::new(name.to_string(), value.to_string());
        builder = builder
            .domain(domain.to_string())
            .path("/".to_string())
            .secure(true)
            .http_only(true);
        builder.build()
    }

    #[test]
    fn webview_cookies_keep_only_apple_domains_and_keep_http_only() {
        let cookies = vec![
            web_cookie("media-user-token", "TOKEN123", ".music.apple.com"),
            web_cookie("myacinfo", "ABC", ".apple.com"),
            web_cookie("session", "local", "127.0.0.1"),
            web_cookie("other", "x", "evil-apple.com"),
        ];
        let apple = apple_cookies_from_webview(&cookies);
        assert_eq!(apple.len(), 2);
        assert_eq!(apple[0].name, "media-user-token");
        assert_eq!(apple[0].domain, ".music.apple.com");
        assert!(apple[0].http_only);
        assert!(apple.iter().all(|c| c.name != "other" && c.name != "session"));
        assert_eq!(
            amdl_core::cookies::find_apple_cookie(&apple, "media-user-token").as_deref(),
            Some("TOKEN123")
        );
    }

    #[test]
    fn writes_session_cookies_and_rejects_missing_token() {
        let dir = std::env::temp_dir().join(format!("amdl-login-{}", uuid::Uuid::new_v4()));
        let target = dir.join("apple-cookies.txt");

        let without_token = vec![amdl_core::cookies::Cookie {
            domain: ".apple.com".into(),
            flag: true,
            path: "/".into(),
            secure: true,
            expires: 0,
            name: "myacinfo".into(),
            value: "x".into(),
            http_only: true,
        }];
        let err = write_session_cookies_to(&target, &without_token).unwrap_err();
        assert!(err.contains("media-user-token"), "unexpected error: {err}");
        assert!(!target.exists(), "must not leave a partial cookies file");

        let with_token = vec![amdl_core::cookies::Cookie {
            domain: ".music.apple.com".into(),
            flag: true,
            path: "/".into(),
            secure: true,
            expires: 0,
            name: "media-user-token".into(),
            value: "TOKEN456".into(),
            http_only: true,
        }];
        let count = write_session_cookies_to(&target, &with_token).unwrap();
        assert_eq!(count, 1);
        let parsed = amdl_core::cookies::load_file(&target).unwrap();
        assert_eq!(
            amdl_core::cookies::find_apple_cookie(&parsed, "media-user-token").as_deref(),
            Some("TOKEN456")
        );
        std::fs::remove_dir_all(&dir).ok();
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
        assert!(state.frontend_dir.is_some());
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

        let index = client.get(format!("http://{addr}/")).send().await.unwrap();
        assert_eq!(index.status(), 200);
        let html = index.text().await.unwrap();
        assert!(html.contains("<html"), "frontend index.html was not served");

        server.abort();
    }
}
