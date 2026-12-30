//! macOS native-lite status and connectivity probe.
//!
//! Read-only diagnostics: never sends credentials or key material, only reports
//! whether the local native backend is running, signed in and capable of
//! serving FairPlay AES-128-CBC keys.

use axum::{extract::State, Json};
use serde::Serialize;
use serde_json::{json, Value};

use amdl_core::native_lite::NativeLiteClient;
use amdl_core::settings::{self, NativeLiteConfig};

use crate::AppState;

#[derive(Debug, Serialize)]
pub struct NativeStatus {
    pub configured: bool,
    pub enabled: bool,
    pub endpoint: String,
    pub reachable: bool,
    pub authenticated: bool,
    pub key_capable: bool,
    pub key_formats: Vec<String>,
    pub regions: Vec<String>,
    pub apple_id: Option<String>,
    pub message: String,
}

fn base_status(cfg: &NativeLiteConfig) -> NativeStatus {
    NativeStatus {
        configured: cfg.is_ready(),
        enabled: cfg.enabled,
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
    let mut status = base_status(&cfg);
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
        format!("未检测到 macOS 原生服务（{}）；请运行一键安装脚本", cfg.url)
    } else {
        probed.message
    };
    status
}

pub async fn native_status() -> Json<Value> {
    let status = probe(settings::native_lite_config()).await;
    Json(serde_json::to_value(status).unwrap_or_else(|_| json!({})))
}

pub async fn native_test(
    State(_state): State<AppState>,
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
    let status = probe(settings::native_lite_config_from(&doc)).await;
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
