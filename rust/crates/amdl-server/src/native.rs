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

pub async fn native_status(State(state): State<AppState>) -> Json<Value> {
    let status = effective_status(&state, true).await;
    Json(serde_json::to_value(status).unwrap_or_else(|_| json!({})))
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
        Ok(value) => Json(value).into_response(),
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
        Ok(value) => Json(value).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"detail": err, "message": err})),
        )
            .into_response(),
    }
}

pub async fn native_logout(State(state): State<AppState>) -> Json<Value> {
    state.native.logout().await;
    let status = effective_status(&state, false).await;
    Json(serde_json::to_value(status).unwrap_or_else(|_| json!({})))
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
}
