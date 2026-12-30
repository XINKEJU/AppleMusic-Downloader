//! macOS native-lite backend client (`AMDL-Web/native-lite`, CLI protocol v2).
//!
//! Unlike wrapper-v2, `native-lite` loads Apple Music's Android arm64 libraries
//! directly inside a macOS host process — no Docker, Linux VM, QEMU or chroot.
//! It serves wrapper-lite's loopback HTTP API, most importantly
//! `GET /key?adamId=&uri=&format=aes128cbc`, which returns a cryptographically
//! self-verified AES-128-CBC `(key, iv)` pair for a FairPlay `skd://` key URI.
//! With that pair the downloader can decrypt dual-key Atmos/ALAC streams locally
//! using hardware AES instead of round-tripping every sample over TCP.

use std::time::Duration;

use base64::Engine;
use serde_json::Value;

use crate::error::ApiError;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct NativeLiteClient {
    pub base_url: String,
    client: reqwest::Client,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeAesKey {
    pub key: [u8; 16],
    pub iv: [u8; 16],
}

#[derive(Debug, Clone)]
pub struct NativeStatus {
    pub reachable: bool,
    pub authenticated: bool,
    pub key_capable: bool,
    pub key_formats: Vec<String>,
    pub regions: Vec<String>,
    pub apple_id: Option<String>,
    pub endpoint: String,
    pub message: String,
}

impl NativeLiteClient {
    pub fn new(base_url: &str) -> Self {
        let client = reqwest::Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .connect_timeout(PROBE_TIMEOUT)
            .build()
            .expect("failed to build native-lite HTTP client");
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            client,
        }
    }

    /// Confirm the native backend is reachable and ready to serve FairPlay keys.
    /// Returns `None` when it is absent, logged out, or incapable so callers can
    /// transparently fall back to wrapper-v2 / AAC.
    pub async fn connect(base_url: &str) -> Option<Self> {
        let client = Self::new(base_url);
        let status = client.probe().await.ok()?;
        if status.authenticated && status.key_capable {
            Some(client)
        } else {
            None
        }
    }

    fn unwrap_envelope(resp: Value) -> Result<Value, ApiError> {
        let code = resp.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
        if code == 0 {
            return Ok(resp
                .get("data")
                .cloned()
                .unwrap_or_else(|| Value::Object(serde_json::Map::new())));
        }
        let msg = resp
            .get("msg")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown native-lite error");
        Err(ApiError::Response(format!("native-lite: {msg} (code {code})")))
    }

    async fn get_data(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, ApiError> {
        let resp = self
            .client
            .get(format!("{}{}", self.base_url, path))
            .query(query)
            .send()
            .await
            .map_err(|e| ApiError::Response(format!("native-lite request failed: {e}")))?;
        let status = resp.status().as_u16();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| ApiError::Response(format!("native-lite invalid JSON: {e}")))?;
        if !body.is_object() {
            return Err(ApiError::Status {
                status,
                message: "native-lite returned a non-object response".into(),
            });
        }
        Self::unwrap_envelope(body)
    }

    pub async fn status(&self) -> Result<Value, ApiError> {
        self.get_data("/status", &[]).await
    }

    pub async fn token(&self) -> Result<Value, ApiError> {
        self.get_data("/token", &[]).await
    }

    pub async fn probe(&self) -> Result<NativeStatus, ApiError> {
        let status = match self.status().await {
            Ok(v) => v,
            Err(e) => {
                return Ok(NativeStatus {
                    reachable: false,
                    authenticated: false,
                    key_capable: false,
                    key_formats: Vec::new(),
                    regions: Vec::new(),
                    apple_id: None,
                    endpoint: self.base_url.clone(),
                    message: format!("无法连接原生服务：{e}"),
                });
            }
        };
        let caps = status.get("capabilities");
        let key_capable = caps
            .and_then(|c| c.get("key"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let key_formats = caps
            .and_then(|c| c.get("keyFormats"))
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let regions: Vec<String> = status
            .get("regions")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let apple_id = status
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let authenticated = self
            .token()
            .await
            .map(|t| {
                t.get("music_token")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.is_empty())
            })
            .unwrap_or(false);

        let message = if !authenticated {
            "原生服务已启动，但 Apple ID 尚未登录".to_string()
        } else if !key_capable {
            "原生服务未启用 FairPlay 密钥导出".to_string()
        } else {
            format!("macOS 原生 Atmos 已就绪（区域 {}）", regions.join(","))
        };

        Ok(NativeStatus {
            reachable: true,
            authenticated,
            key_capable,
            key_formats,
            regions,
            apple_id,
            endpoint: self.base_url.clone(),
            message,
        })
    }

    /// Fetch the self-verified AES-128-CBC content key for a FairPlay `skd://` URI.
    pub async fn key(&self, adam_id: &str, uri: &str) -> Result<NativeAesKey, ApiError> {
        let data = self
            .get_data(
                "/key",
                &[
                    ("adamId", adam_id),
                    ("uri", uri),
                    ("format", "aes128cbc"),
                ],
            )
            .await?;
        let key_b64 = data
            .get("key")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::Invalid("native-lite /key missing key".into()))?;
        let iv_b64 = data
            .get("iv")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::Invalid("native-lite /key missing iv".into()))?;
        let key = decode_16(key_b64, "key")?;
        let iv = decode_16(iv_b64, "iv")?;
        Ok(NativeAesKey { key, iv })
    }

    /// Signed device HLS master URL for a catalog track.
    pub async fn m3u8(&self, adam_id: &str) -> Result<String, ApiError> {
        let data = self.get_data("/m3u8", &[("adamId", adam_id)]).await?;
        data.get("m3u8")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| ApiError::Invalid("native-lite /m3u8 missing m3u8 URL".into()))
    }
}

fn decode_16(b64: &str, label: &str) -> Result<[u8; 16], ApiError> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| ApiError::Invalid(format!("native-lite invalid {label} base64: {e}")))?;
    let arr: [u8; 16] = raw
        .try_into()
        .map_err(|_| ApiError::Invalid(format!("native-lite {label} must be 16 bytes")))?;
    Ok(arr)
}

pub fn hex(bytes: &[u8; 16]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(32);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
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
                let mut buf = [0u8; 4096];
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
    async fn fetches_compact_aes128cbc_key() {
        let key = base64::engine::general_purpose::STANDARD.encode([0x2bu8; 16]);
        let iv = base64::engine::general_purpose::STANDARD.encode([0x07u8; 16]);
        let body = format!(
            "{{\"code\":0,\"msg\":\"SUCCESS\",\"data\":{{\"arch\":\"aes128cbc\",\"key\":\"{key}\",\"iv\":\"{iv}\"}}}}"
        );
        let base = spawn_mock(body).await;
        let client = NativeLiteClient::new(&base);
        let aes = client.key("123", "skd://itunes.apple.com/p1/c6").await.unwrap();
        assert_eq!(aes.key, [0x2bu8; 16]);
        assert_eq!(aes.iv, [0x07u8; 16]);
        assert_eq!(hex(&aes.key), "2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b");
    }

    #[tokio::test]
    async fn rejects_short_key() {
        let key = base64::engine::general_purpose::STANDARD.encode([0x2bu8; 8]);
        let iv = base64::engine::general_purpose::STANDARD.encode([0x07u8; 16]);
        let body = format!(
            "{{\"code\":0,\"msg\":\"SUCCESS\",\"data\":{{\"key\":\"{key}\",\"iv\":\"{iv}\"}}}}"
        );
        let base = spawn_mock(body).await;
        let err = NativeLiteClient::new(&base)
            .key("123", "skd://x")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("16 bytes"));
    }

    #[tokio::test]
    async fn probe_reports_unauthenticated() {
        let body = r#"{"code":0,"msg":"SUCCESS","data":{"regions":["cn"],"name":"","capabilities":{"key":true,"keyFormats":["aes128cbc"]}}}"#;
        let base = spawn_mock(body.into()).await;
        let status = NativeLiteClient::new(&base).probe().await.unwrap();
        assert!(status.reachable);
        assert!(status.key_capable);
        // /token returns the same envelope without music_token -> treated as logged out
        assert!(!status.authenticated);
    }
}
