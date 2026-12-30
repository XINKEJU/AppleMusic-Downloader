//! Share the bundled native engine's Apple ID session with the web API.
//!
//! `native-lite` authenticates Apple's Android client and exposes its
//! `music_token` on `GET /token`. `WrapperApi::music_user_token()` already
//! feeds that same Android music user token into `AppleMusicApi` as the
//! `media-user-token` cookie, so persisting it as the app-managed Netscape
//! cookies file lets the player and downloader reuse a single Apple ID
//! sign-in — no browser WebView sign-in or manual cookie import needed.

use std::path::PathBuf;

use amdl_core::apple_music::AppleMusicApi;
use amdl_core::cookies::{self, Cookie};
use amdl_core::native_lite::NativeLiteClient;
use amdl_core::{settings};
use serde_json::{json, Value};

use crate::library::{self, Caches};

const NATIVE_COOKIE_SOURCE: &str = "native";

#[derive(Debug, Clone)]
pub struct SyncResult {
    pub ok: bool,
    pub storefront: Option<String>,
    pub cookies_path: Option<String>,
    pub error: Option<String>,
}

impl SyncResult {
    pub fn to_json(&self) -> Value {
        json!({
            "ok": self.ok,
            "storefront": self.storefront,
            "cookies_path": self.cookies_path,
            "error": self.error,
        })
    }
}

/// Whether the active web cookie file was produced by the native engine.
pub fn cookies_self_synced() -> bool {
    settings::load()
        .get("cookies_source")
        .and_then(Value::as_str)
        == Some(NATIVE_COOKIE_SOURCE)
}

/// Restore the native-derived web session on startup only when the app owns
/// that session or no usable web cookies exist. A user-imported cookies file
/// is never overwritten silently.
pub fn should_sync_on_startup() -> bool {
    if cookies_self_synced() {
        return true;
    }
    let raw = settings::load()
        .get("cookies_path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    raw.is_empty() || amdl_core::paths::resolve_existing_file(&raw).is_none()
}

/// Fetch the Android music user token (and storefront region) from a running
/// native-lite endpoint.
pub async fn native_music_token(url: &str) -> Result<(String, String), String> {
    let data = NativeLiteClient::new(url)
        .token()
        .await
        .map_err(|e| format!("无法从原生服务获取登录 token：{e}"))?;
    let token = data
        .get("music_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "原生服务尚未登录 Apple ID，未返回 music_token".to_string())?;
    let region = data
        .get("region")
        .or_else(|| data.get("storefront"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 8)
        .unwrap_or("cn")
        .to_string();
    Ok((token.to_string(), region))
}

/// Render the app-managed `cookies.txt` containing `media-user-token`.
fn render_cookies(token: &str) -> String {
    cookies::to_netscape(&[Cookie {
        domain: ".music.apple.com".into(),
        flag: true,
        path: "/".into(),
        secure: true,
        expires: 0,
        name: "media-user-token".into(),
        value: token.to_string(),
        http_only: true,
    }])
}

/// Atomically write the managed Netscape cookies file with mode 0600.
pub fn write_web_cookies(token: &str) -> Result<PathBuf, String> {
    if token.is_empty() || token.contains(['\t', '\r', '\n']) {
        return Err("media-user-token 为空或含非法字符".into());
    }
    let target = library::session_cookies_path();
    let parent = target
        .parent()
        .ok_or_else(|| "无法确定 cookie 文件目录".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("无法创建会话目录 {}: {e}", parent.display()))?;
    let tmp = target.with_file_name(format!(
        "{}.{}.tmp",
        library::SESSION_COOKIES_FILE,
        std::process::id()
    ));
    std::fs::write(&tmp, render_cookies(token))
        .map_err(|e| format!("无法写入会话 cookie 文件：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &target)
        .map_err(|e| format!("无法替换会话 cookie 文件：{e}"))?;
    Ok(target)
}

/// Validate that a native music token works for `music.apple.com` requests.
/// Nothing on disk is changed when Apple rejects it.
async fn validate_web_token(token: &str, region: &str) -> Result<AppleMusicApi, String> {
    AppleMusicApi::create(Some(region), "en-US", None, Some(token.to_string()))
        .await
        .map_err(|e| format!("原生 token 未能通过 Apple Music 网页接口校验：{e}"))
}

/// Install `token` as the app's web session after validating it against the
/// Apple Music API, then point `settings.cookies_path` at the managed file
/// and invalidate cached account/library data.
pub async fn install_web_cookies(
    token: &str,
    region: &str,
    caches: &Caches,
) -> Result<SyncResult, String> {
    let api = validate_web_token(token, region).await?;
    let target = write_web_cookies(token)?;
    let path = target.to_string_lossy().to_string();
    settings::merge_and_save(&json!({
        "cookies_path": path,
        "cookies_source": NATIVE_COOKIE_SOURCE,
    }))
    .map_err(|e| format!("无法保存 cookies_path 设置：{e}"))?;
    caches.clear();
    Ok(SyncResult {
        ok: true,
        storefront: Some(api.storefront.clone()),
        cookies_path: Some(path),
        error: None,
    })
}

/// Pull the token from a running native-lite endpoint and install it as the
/// shared web session.
pub async fn sync_from_native(url: &str, caches: &Caches) -> Result<SyncResult, String> {
    let (token, region) = native_music_token(url).await?;
    install_web_cookies(&token, &region, caches).await
}

/// Forget the web session only when it was generated by the native engine;
/// user-imported cookies files are left untouched.
pub fn clear_synced_session(caches: &Caches) {
    if !cookies_self_synced() {
        return;
    }
    library::clear_session_files();
    caches.clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock(body: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn fetches_music_token_from_native_endpoint() {
        let base = spawn_mock(
            r#"{"code":0,"msg":"SUCCESS","data":{"region":"cn","music_token":"WEB_TOKEN_123"}}"#
                .into(),
        )
        .await;
        let (token, region) = native_music_token(&base).await.unwrap();
        assert_eq!(token, "WEB_TOKEN_123");
        assert_eq!(region, "cn");
    }

    #[tokio::test]
    async fn rejects_endpoint_without_music_token() {
        let base = spawn_mock(r#"{"code":0,"msg":"SUCCESS","data":{"region":"cn"}}"#.into()).await;
        let err = native_music_token(&base).await.unwrap_err();
        assert!(err.contains("music_token"));
    }

    #[test]
    fn writes_readable_netscape_cookie() {
        let dir = std::env::temp_dir().join(format!("amdl-sync-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("apple-cookies.txt");
        let text = render_cookies("MT_VALUE_1");
        std::fs::write(&file, &text).unwrap();
        assert_eq!(
            cookies::read_media_user_token(&file).unwrap(),
            "MT_VALUE_1"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_invalid_token() {
        assert!(write_web_cookies("").is_err());
        assert!(write_web_cookies("bad\ttoken").is_err());
    }
}
