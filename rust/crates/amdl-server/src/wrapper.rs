//! Wrapper-v2 (0.0.2) configuration status and connectivity probe.
//!
//! Read-only diagnostics: never sends credentials, never mutates the wrapper
//! session, and only reports non-sensitive status fields.

use std::time::Duration;

use axum::{extract::State, Json};
use serde::Serialize;
use serde_json::{json, Value};

use amdl_core::settings::{self, WrapperConfig};
use amdl_core::wrapper::TARGET_WRAPPER_API_VERSION;

use crate::AppState;

#[derive(Debug, Serialize)]
pub struct WrapperStatus {
    pub configured: bool,
    pub enabled: bool,
    pub url: Option<String>,
    pub decrypt_host: String,
    pub decrypt_port: u16,
    pub reachable: bool,
    pub version: Option<String>,
    pub api_compatible: bool,
    pub auth_state: Option<String>,
    pub playback_ready: Option<bool>,
    pub message: String,
}

fn base_status(cfg: &WrapperConfig) -> WrapperStatus {
    WrapperStatus {
        configured: cfg.is_ready(),
        enabled: cfg.enabled,
        url: cfg.url.clone(),
        decrypt_host: cfg.decrypt_host.clone(),
        decrypt_port: cfg.decrypt_port,
        reachable: false,
        version: None,
        api_compatible: false,
        auth_state: None,
        playback_ready: None,
        message: String::new(),
    }
}

pub async fn probe(cfg: WrapperConfig) -> WrapperStatus {
    let mut status = base_status(&cfg);
    if !cfg.enabled {
        status.message = "Wrapper v2 已在设置中关闭；Atmos 将回退到 AAC (web)".into();
        return status;
    }
    let Some(url) = cfg.url.as_deref() else {
        status.message = "未配置 Wrapper 地址；Atmos 将回退到 AAC (web)".into();
        return status;
    };

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .connect_timeout(Duration::from_secs(3))
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            status.message = format!("无法创建 HTTP 客户端：{err}");
            return status;
        }
    };

    let resp = match client.get(format!("{}/me", url.trim_end_matches('/'))).send().await {
        Ok(resp) => resp,
        Err(err) => {
            status.message = format!("无法连接 {url}，请确认 wrapper-v2 0.0.2 容器已启动：{err}");
            return status;
        }
    };
    if !resp.status().is_success() {
        status.message = format!("Wrapper 返回 HTTP {}，请检查服务是否完整启动", resp.status());
        return status;
    }
    let Ok(me) = resp.json::<Value>().await else {
        status.message = "Wrapper /me 返回的不是合法 JSON（版本不匹配？）".into();
        return status;
    };

    status.reachable = true;
    status.version = me.get("version").and_then(|v| v.as_str()).map(str::to_string);
    status.api_compatible = status.version.as_deref() == Some(TARGET_WRAPPER_API_VERSION);
    status.auth_state = me
        .get("auth")
        .and_then(|a| a.get("state"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    status.playback_ready = me
        .get("runtime")
        .and_then(|r| r.get("playback_ready"))
        .and_then(|v| v.as_bool());

    status.message = if !status.api_compatible {
        format!(
            "版本不兼容：需要 wrapper-v2 {}，当前为 {}",
            TARGET_WRAPPER_API_VERSION,
            status.version.as_deref().unwrap_or("未知")
        )
    } else if status.auth_state.as_deref() != Some("authenticated")
        && status.auth_state.as_deref() != Some("logged_in")
    {
        "已连接 wrapper-v2，但尚未登录 Apple ID；请先完成 wrapper 登录".into()
    } else if status.playback_ready == Some(false) {
        "已登录，但 FairPlay 运行时未就绪；请查看 wrapper 容器日志".into()
    } else {
        "就绪：Dolby Atmos / ALAC 双密钥解密可用".into()
    };
    status
}

pub async fn wrapper_status() -> Json<Value> {
    let status = probe(settings::wrapper_config()).await;
    Json(serde_json::to_value(status).unwrap_or_else(|_| json!({})))
}

pub async fn wrapper_test(
    State(_state): State<AppState>,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let mut doc = settings::load();
    if let (Some(target), Some(patch)) = (doc.as_object_mut(), payload.as_object()) {
        for (key, value) in patch {
            if key.starts_with("wrapper_") {
                target.insert(key.clone(), value.clone());
            }
        }
    }
    let status = probe(settings::wrapper_config_from(&doc)).await;
    Json(serde_json::to_value(status).unwrap_or_else(|_| json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_me(body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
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

    fn cfg(url: String) -> WrapperConfig {
        WrapperConfig {
            enabled: true,
            url: Some(url),
            decrypt_host: "127.0.0.1".into(),
            decrypt_port: 10020,
        }
    }

    #[tokio::test]
    async fn probe_reports_ready_wrapper() {
        let url = spawn_me(
            r#"{"version":"0.0.2","runtime":{"playback_ready":true},"auth":{"state":"authenticated"}}"#,
        )
        .await;
        let status = probe(cfg(url)).await;
        assert!(status.reachable);
        assert!(status.api_compatible);
        assert_eq!(status.auth_state.as_deref(), Some("authenticated"));
        assert_eq!(status.playback_ready, Some(true));
        assert!(status.message.contains("就绪"));
    }

    #[tokio::test]
    async fn probe_reports_version_mismatch() {
        let url = spawn_me(r#"{"version":"1.0.1","runtime":{"playback_ready":true},"auth":{"state":"authenticated"}}"#).await;
        let status = probe(cfg(url)).await;
        assert!(status.reachable);
        assert!(!status.api_compatible);
        assert!(status.message.contains("版本不兼容"));
    }
}
