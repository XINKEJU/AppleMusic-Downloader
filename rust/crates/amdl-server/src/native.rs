//! macOS native-lite status, connectivity probe and embedded Apple ID sign-in.
//!
//! When the bundled runtime is in use, this module manages application sign-in
//! (`--authenticate` + 2FA) and starts the loopback helper automatically. When
//! an external service is configured instead, these endpoints stay read-only
//! diagnostics and never send credentials or key material.

use axum::{extract::State, Json};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{json, Value};

use amdl_core::native_lite::NativeLiteClient;
use amdl_core::settings::{self, NativeLiteConfig};

use crate::native_embedded::NativeSupervisor;
use crate::session_sync;
use crate::AppState;

#[derive(Debug, Serialize)]
pub struct NativeStatus {
    pub configured: bool,
    pub enabled: bool,
    pub bundled: bool,
    pub signed_in: bool,
    pub endpoint: String,
    pub reachable: bool,
    pub authenticated: bool,
    pub key_capable: bool,
    pub key_formats: Vec<String>,
    pub regions: Vec<String>,
    pub apple_id: Option<String>,
    pub message: String,
}

fn base_status(cfg: &NativeLiteConfig, bundled: bool, signed_in: bool) -> NativeStatus {
    NativeStatus {
        configured: cfg.is_ready(),
        enabled: cfg.enabled,
        bundled,
        signed_in,
        endpoint: cfg.url.clone(),
        reachable: false,
        authenticated: false,
        key_capable: false,
        key_formats: Vec::new(),
        regions: Vec::new(),
        apple_id: None,
        message: String::new(),
    }
}

pub async fn probe(cfg: NativeLiteConfig) -> NativeStatus {
    probe_with_context(cfg, false, true).await
}

async fn probe_with_context(
    cfg: NativeLiteConfig,
    bundled: bool,
    signed_in: bool,
) -> NativeStatus {
    let mut status = base_status(&cfg, bundled, signed_in);
    if !cfg.enabled {
        status.message = "原生 Atmos 已在设置中关闭；将回退到 wrapper-v2 或 AAC (web)".into();
        return status;
    }
    let probed = match NativeLiteClient::new(&cfg.url).probe().await {
        Ok(v) => v,
        Err(err) => {
            status.message = format!("原生服务探测失败：{err}");
            return status;
        }
    };
    status.reachable = probed.reachable;
    status.authenticated = probed.authenticated;
    status.key_capable = probed.key_capable;
    status.key_formats = probed.key_formats;
    status.regions = probed.regions;
    status.apple_id = probed.apple_id;
    status.message = if !probed.reachable {
        if bundled {
            "内置原生引擎未运行，请重新登录或检查设置".into()
        } else {
            format!("未检测到 macOS 原生服务（{}）；请检查外部服务", cfg.url)
        }
    } else {
        probed.message
    };
    status
}

async fn effective_status(state: &AppState, autostart: bool) -> NativeStatus {
    let bundled = NativeSupervisor::embedded_allowed() && NativeSupervisor::bundled_server().is_some();
    let signed_in = NativeSupervisor::has_cached_account();
    let mut cfg = settings::native_lite_config();
    if bundled && signed_in {
        if autostart {
            match state.native.ensure_running().await {
                Ok(url) => cfg.url = url,
                Err(err) => {
                    let mut status = base_status(&cfg, bundled, signed_in);
                    status.message = err;
                    return status;
                }
            }
        } else if let Some(url) = state.native.running_url().await {
            cfg.url = url;
        }
    }
    let mut status = probe_with_context(cfg, bundled, signed_in).await;
    if bundled && !signed_in {
        status.reachable = false;
        status.authenticated = false;
        status.key_capable = false;
        status.message = "内置原生引擎已随应用安装，请在下方登录 Apple ID".into();
    }
    status
}

/// Whether a URL points at an external (non-loopback) native service.
fn is_remote_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let host = trimmed
        .split("://")
        .nth(1)
        .unwrap_or(trimmed)
        .split('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    !matches!(host, "" | "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

/// Pure settings update for the one-click bundled ⇄ remote switch.
fn apply_mode(
    mut doc: Value,
    mode: &str,
    remote_url: Option<&str>,
    running_url: Option<&str>,
) -> Result<Value, &'static str> {
    let Some(obj) = doc.as_object_mut() else {
        return Err("settings document must be an object");
    };
    match mode {
        "bundled" => {
            // Remember an external native URL so switching back to remote
            // restores it instead of losing the user's configuration.
            if let Some(url) = remote_url.map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("native_lite_remote_url".into(), json!(url));
            } else if let Some(existing) = obj.get("native_lite_url").and_then(|v| v.as_str()) {
                if is_remote_url(existing) {
                    obj.insert("native_lite_remote_url".into(), json!(existing.trim()));
                }
            }
            obj.insert("native_lite_embedded".into(), json!(true));
            obj.insert("native_lite_enabled".into(), json!(true));
            obj.insert("wrapper_enabled".into(), json!(false));
            obj.insert("native_lite_url".into(), json!(running_url.unwrap_or("")));
        }
        "remote" => {
            let restored = remote_url
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    obj.get("native_lite_remote_url")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .or_else(|| {
                    obj.get("native_lite_url")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| is_remote_url(s))
                        .map(str::to_string)
                })
                .unwrap_or_default();
            if !restored.is_empty() {
                obj.insert("native_lite_remote_url".into(), json!(restored));
            }
            obj.insert("native_lite_embedded".into(), json!(false));
            obj.insert("native_lite_url".into(), json!(restored));
            obj.insert("native_lite_enabled".into(), json!(!restored.is_empty()));
            obj.insert("wrapper_enabled".into(), json!(true));
        }
        _ => return Err("mode must be 'bundled' or 'remote'"),
    }
    Ok(doc)
}

pub async fn native_status(State(state): State<AppState>) -> Json<Value> {
    let status = effective_status(&state, true).await;
    Json(serde_json::to_value(status).unwrap_or_else(|_| json!({})))
}

/// One-click switch between the bundled macOS native engine and an external
/// (remote native-lite / wrapper-v2) decryption service.
pub async fn native_mode(
    State(state): State<AppState>,
    Json(payload): Json<Value>,
) -> Response {
    let Some(mode) = payload.get("mode").and_then(|v| v.as_str()) else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"detail": "缺少 mode（bundled 或 remote）"})),
        )
            .into_response();
    };
    let remote_url = payload.get("remote_url").and_then(|v| v.as_str());
    let doc = settings::load();
    let running = state.native.running_url().await;
    let next = match apply_mode(doc, mode, remote_url, running.as_deref()) {
        Ok(doc) => doc,
        Err(err) => {
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"detail": err})),
            )
                .into_response()
        }
    };
    let saved = match settings::merge_and_save(&next) {
        Ok(saved) => saved,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"detail": err.to_string()})),
            )
                .into_response()
        }
    };
    if mode == "remote" {
        state.native.pause().await;
    }
    let status = effective_status(&state, mode == "bundled").await;
    Json(json!({"status": status, "settings": saved})).into_response()
}

pub async fn native_test(
    State(state): State<AppState>,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let mut doc = settings::load();
    if let (Some(target), Some(patch)) = (doc.as_object_mut(), payload.as_object()) {
        for (key, value) in patch {
            if key.starts_with("native_lite_") {
                target.insert(key.clone(), value.clone());
            }
        }
    }
    let cfg = settings::native_lite_config_from(&doc);
    let status = if NativeSupervisor::embedded_allowed()
        && NativeSupervisor::bundled_server().is_some()
        && NativeSupervisor::has_cached_account()
    {
        match state.native.ensure_running().await {
            Ok(url) => probe_with_context(
                NativeLiteConfig {
                    enabled: cfg.enabled,
                    url,
                },
                true,
                true,
            )
            .await,
            Err(err) => {
                let mut s = base_status(&cfg, true, true);
                s.message = err;
                s
            }
        }
    } else {
        probe_with_context(cfg, false, NativeSupervisor::has_cached_account()).await
    };
    Json(serde_json::to_value(status).unwrap_or_else(|_| json!({})))
}

fn field<'a>(payload: &'a Value, key: &str) -> Option<&'a str> {
    payload.get(key).and_then(|v| v.as_str()).map(str::trim)
}

/// Best-effort install of the native music token as the app's web session.
/// A sync failure never blocks Atmos sign-in; the reason is returned to the UI.
async fn with_cookie_sync(mut value: Value, state: &AppState, url: &str) -> Value {
    let sync = session_sync::sync_from_native(url, &state.caches)
        .await
        .unwrap_or_else(|err| session_sync::SyncResult {
            ok: false,
            storefront: None,
            cookies_path: None,
            error: Some(err),
        });
    if let Some(obj) = value.as_object_mut() {
        obj.insert("cookie_sync".into(), sync.to_json());
    }
    value
}

pub async fn native_login(
    State(state): State<AppState>,
    Json(payload): Json<Value>,
) -> Response {
    let Some(username) = field(&payload, "username") else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"detail": "缺少 Apple ID"})),
        )
            .into_response();
    };
    let Some(password) = payload.get("password").and_then(|v| v.as_str()) else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"detail": "缺少密码"})),
        )
            .into_response();
    };
    match state.native.login(username, password).await {
        Ok(value) => {
            let sync_url = value.get("url").and_then(Value::as_str).map(str::to_string);
            let value = if let Some(url) = sync_url {
                with_cookie_sync(value, &state, &url).await
            } else {
                value
            };
            Json(value).into_response()
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"detail": err, "message": err})),
        )
            .into_response(),
    }
}

pub async fn native_login_2fa(
    State(state): State<AppState>,
    Json(payload): Json<Value>,
) -> Response {
    let Some(code) = field(&payload, "code") else {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"detail": "缺少 6 位验证码"})),
        )
            .into_response();
    };
    match state.native.login_2fa(code).await {
        Ok(value) => {
            let sync_url = value.get("url").and_then(Value::as_str).map(str::to_string);
            let value = if let Some(url) = sync_url {
                with_cookie_sync(value, &state, &url).await
            } else {
                value
            };
            Json(value).into_response()
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"detail": err, "message": err})),
        )
            .into_response(),
    }
}

pub async fn native_logout(State(state): State<AppState>) -> Json<Value> {
    state.native.logout().await;
    session_sync::clear_synced_session(&state.caches);
    let status = effective_status(&state, false).await;
    Json(serde_json::to_value(status).unwrap_or_else(|_| json!({})))
}

/// Reinstall the app's web session from the current native-lite backend
/// (bundled helper or configured remote native-lite).
pub async fn native_sync_session(State(state): State<AppState>) -> Response {
    let url = if let Some(url) = state.native.running_url().await {
        Ok(url)
    } else if NativeSupervisor::embedded_allowed() {
        state.native.ensure_running().await
    } else {
        let cfg = settings::native_lite_config_from(&settings::load());
        if cfg.enabled {
            Ok(cfg.url)
        } else {
            Err("原生服务未启用，无法同步登录态".to_string())
        }
    };
    let url = match url {
        Ok(url) => url,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"ok": false, "detail": err, "error": err})),
            )
                .into_response()
        }
    };
    match session_sync::sync_from_native(&url, &state.caches).await {
        Ok(result) => Json(result.to_json()).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "detail": err, "error": err})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await;
                let req = String::from_utf8_lossy(&buf);
                let body = if req.starts_with("GET /token") {
                    r#"{"code":0,"msg":"SUCCESS","data":{"region":"cn","music_token":"mt"}}"#
                } else {
                    r#"{"code":0,"msg":"SUCCESS","data":{"regions":["cn"],"name":"me@example.com","capabilities":{"key":true,"keyFormats":["aes128cbc","arm64"]}}}"#
                };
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
    async fn probe_reports_ready_native_backend() {
        let url = spawn_mock().await;
        let status = probe(NativeLiteConfig {
            enabled: true,
            url,
        })
        .await;
        assert!(status.reachable);
        assert!(status.authenticated);
        assert!(status.key_capable);
        assert_eq!(status.apple_id.as_deref(), Some("me@example.com"));
        assert!(status.message.contains("已就绪"));
    }

    #[tokio::test]
    async fn probe_reports_disabled() {
        let status = probe(NativeLiteConfig {
            enabled: false,
            url: "http://127.0.0.1:12340".into(),
        })
        .await;
        assert!(!status.reachable);
        assert!(status.message.contains("关闭"));
    }

    #[test]
    fn mode_switch_is_one_click_and_restores_remote_url() {
        let bundled = apply_mode(json!({"wrapper_url": "http://10.0.0.8:8080"}), "bundled", None, Some("http://127.0.0.1:51234")).unwrap();
        assert_eq!(bundled["native_lite_embedded"], json!(true));
        assert_eq!(bundled["native_lite_enabled"], json!(true));
        assert_eq!(bundled["wrapper_enabled"], json!(false));
        assert_eq!(bundled["native_lite_url"], json!("http://127.0.0.1:51234"));

        let remote = apply_mode(bundled, "remote", None, None).unwrap();
        assert_eq!(remote["native_lite_embedded"], json!(false));
        assert_eq!(remote["wrapper_enabled"], json!(true));
        assert_eq!(remote["native_lite_url"], json!(""));
        assert_eq!(remote["native_lite_enabled"], json!(false));

        // Supplying an explicit remote native-lite URL persists it and uses it.
        let remote_with_url = apply_mode(remote, "remote", Some("http://192.168.1.9:12340"), None).unwrap();
        assert_eq!(remote_with_url["native_lite_url"], json!("http://192.168.1.9:12340"));
        assert_eq!(remote_with_url["native_lite_enabled"], json!(true));
        assert_eq!(remote_with_url["native_lite_remote_url"], json!("http://192.168.1.9:12340"));

        let back = apply_mode(remote_with_url, "bundled", None, None).unwrap();
        assert_eq!(back["native_lite_embedded"], json!(true));
        assert_eq!(back["native_lite_url"], json!(""));
        assert_eq!(back["wrapper_enabled"], json!(false));
        assert_eq!(back["native_lite_remote_url"], json!("http://192.168.1.9:12340"));

        let remote_again = apply_mode(back, "remote", None, None).unwrap();
        assert_eq!(remote_again["native_lite_url"], json!("http://192.168.1.9:12340"));
        assert_eq!(remote_again["native_lite_enabled"], json!(true));
    }

    #[test]
    fn mode_switch_rejects_unknown_mode() {
        assert!(apply_mode(json!({}), "unknown", None, None).is_err());
        assert!(is_remote_url("http://192.168.1.9:12340"));
        assert!(!is_remote_url("http://127.0.0.1:51234"));
        assert!(!is_remote_url(""));
    }
}
