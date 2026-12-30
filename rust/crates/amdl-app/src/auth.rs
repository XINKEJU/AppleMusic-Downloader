//! Apple ID sign-in via a dedicated webview window and Netscape cookies file.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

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
/// rename) and return how many rows were written. Fails instead of writing a
/// file that lacks `media-user-token`, which would be useless downstream.
pub fn write_session_cookies_to(
    target: &Path,
    cookies: &[amdl_core::cookies::Cookie],
) -> Result<usize, String> {
    let text = amdl_core::cookies::to_netscape(cookies);
    let parsed = amdl_core::cookies::parse_netscape(&text);
    if amdl_core::cookies::find_apple_cookie(&parsed, "media-user-token").is_none() {
        return Err("未捕获到 media-user-token Cookie".into());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("无法创建数据目录：{e}"))?;
    }
    // Unique temporary name avoids concurrent sign-in/replace collisions.
    let tmp = target.with_extension(format!("txt.{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| format!("无法写入 Cookie：{e}"))?;
    let result = std::fs::rename(&tmp, target);
    #[cfg(target_os = "windows")]
    let result = result.or_else(|_| {
        // Windows `rename` fails when the destination exists.
        std::fs::remove_file(target).and_then(|_| std::fs::rename(&tmp, target))
    });
    if let Err(err) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("无法保存 Cookie：{err}"));
    }
    Ok(parsed.len())
}

/// Start (or focus) Apple's web sign-in page and wait until the
/// `media-user-token` cookie appears. Closing the window cancels the wait.
#[tauri::command]
pub async fn apple_login(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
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
                .map_err(|e| format!("登录地址无效：{e}"))?;
            WebviewWindowBuilder::new(&app, APPLE_LOGIN_LABEL, WebviewUrl::External(url))
                .title("Sign in with Apple ID")
                .inner_size(460.0, 720.0)
                .min_inner_size(380.0, 560.0)
                .user_agent(SAFARI_USER_AGENT)
                .center()
                .build()
                .map_err(|e| format!("无法打开登录窗口：{e}"))?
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
                    .map_err(|e| format!("无法保存 cookies 路径：{e}"))?;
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
pub async fn apple_logout(app: tauri::AppHandle) -> Result<(), String> {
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

#[cfg(test)]
mod tests {
    use super::*;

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

        // Atomic replacement of an existing file, no leftover temp files.
        let replacement = vec![amdl_core::cookies::Cookie {
            value: "TOKEN789".into(),
            ..with_token[0].clone()
        }];
        write_session_cookies_to(&target, &replacement).unwrap();
        let parsed = amdl_core::cookies::load_file(&target).unwrap();
        assert_eq!(
            amdl_core::cookies::find_apple_cookie(&parsed, "media-user-token").as_deref(),
            Some("TOKEN789")
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }
}
