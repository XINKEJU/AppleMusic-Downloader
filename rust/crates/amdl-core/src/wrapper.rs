//! Wrapper v2 API client (`wrapper-v2` service, default `http://127.0.0.1:10020`).
//!
//! Mirrors `gamdl.api.wrapper.WrapperApi` — protocol version `0.0.2`.

use std::time::Duration;

use serde_json::{json, Value};

use crate::error::ApiError;

pub const TARGET_WRAPPER_API_VERSION: &str = "0.0.2";

/// Flatten a transport error and its source chain so connection failures keep
/// the underlying reason (connection refused, DNS, TLS, timeout) in the
/// message instead of reqwest's generic "error sending request".
fn describe_transport_error(err: &(dyn std::error::Error + 'static)) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

#[derive(Debug, Clone)]
pub struct WrapperApi {
    pub base_url: String,
    pub decrypt_host: String,
    pub decrypt_port: u16,
    pub me: Value,
    client: reqwest::Client,
}

impl WrapperApi {
    fn build_client() -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(600))
            .connect_timeout(Duration::from_secs(30))
            .build()
            .expect("failed to build HTTP client")
    }

    /// Create a client and verify the wrapper is reachable, version-compatible
    /// and authenticated. When `credentials` is supplied and the wrapper is
    /// logged out, a login (with optional 2FA code) is attempted.
    pub async fn create(
        base_url: &str,
        decrypt_host: &str,
        decrypt_port: u16,
        credentials: Option<(&str, &str)>,
        two_factor_code: Option<&str>,
    ) -> Result<Self, ApiError> {
        let base_url = base_url.trim_end_matches('/').to_string();
        let client = Self::build_client();

        let mut me = Self::get_me(&client, &base_url).await?;
        Self::validate_api_version(&me)?;

        let logged_out = me
            .get("auth")
            .and_then(|a| a.get("state"))
            .and_then(|s| s.as_str())
            == Some("logged_out");

        if logged_out {
            if let Some((username, password)) = credentials {
                Self::login(&client, &base_url, username, password, two_factor_code).await?;
                me = Self::get_me(&client, &base_url).await?;
                Self::validate_api_version(&me)?;
            }
        }

        if me
            .get("auth")
            .and_then(|a| a.get("state"))
            .and_then(|s| s.as_str())
            == Some("logged_out")
        {
            return Err(ApiError::Response(
                "Wrapper is not authenticated. Provide credentials or log in via the wrapper."
                    .into(),
            ));
        }

        Ok(Self {
            base_url,
            decrypt_host: decrypt_host.to_string(),
            decrypt_port,
            me,
            client,
        })
    }

    pub fn validate_api_version(me: &Value) -> Result<(), ApiError> {
        let version = me.get("version").and_then(|v| v.as_str()).unwrap_or("");
        if version == TARGET_WRAPPER_API_VERSION {
            Ok(())
        } else {
            Err(ApiError::Response(format!(
                "Unsupported wrapper-v2 API version. gamdl requires wrapper-v2 {TARGET_WRAPPER_API_VERSION}, got {version}"
            )))
        }
    }

    async fn get_me(client: &reqwest::Client, base_url: &str) -> Result<Value, ApiError> {
        let resp = client
            .get(format!("{base_url}/me"))
            .send()
            .await
            .map_err(|err| {
                ApiError::Response(format!(
                    "Error fetching wrapper account info from {base_url}/me: {}",
                    describe_transport_error(&err)
                ))
            })?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(ApiError::Status {
                status,
                message: format!("Error fetching wrapper account info: {text}"),
            });
        }
        Ok(resp.json().await?)
    }

    pub async fn login(
        client: &reqwest::Client,
        base_url: &str,
        username: &str,
        password: &str,
        two_factor_code: Option<&str>,
    ) -> Result<(), ApiError> {
        let resp = client
            .post(format!("{base_url}/login"))
            .json(&json!({"username": username, "password": password}))
            .send()
            .await?;
        match resp.status().as_u16() {
            200 => Ok(()),
            202 => {
                let Some(code) = two_factor_code else {
                    return Err(ApiError::Status {
                        status: 202,
                        message: "Wrapper login requires 2FA; provide a 2FA code".into(),
                    });
                };
                let tfa = client
                    .post(format!("{base_url}/login/2fa"))
                    .json(&json!({"code": code}))
                    .send()
                    .await?;
                if tfa.status().is_success() {
                    Ok(())
                } else {
                    Err(ApiError::Status {
                        status: tfa.status().as_u16(),
                        message: format!("Wrapper 2FA login failed: {}", tfa.text().await.unwrap_or_default()),
                    })
                }
            }
            status => Err(ApiError::Status {
                status,
                message: format!("Wrapper login failed: {}", resp.text().await.unwrap_or_default()),
            }),
        }
    }

    /// Fetch playback information for a catalog track.
    pub async fn get_playback(&self, media_id: &str) -> Result<Value, ApiError> {
        let resp = self
            .client
            .get(format!("{}/playback", self.base_url))
            .query(&[("adam_id", media_id)])
            .send()
            .await
            .map_err(|err| {
                ApiError::Response(format!(
                    "Error fetching wrapper playback from {}/playback (adam_id={media_id}): {}",
                    self.base_url,
                    describe_transport_error(&err)
                ))
            })?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(ApiError::Status {
                status,
                message: format!("Error fetching wrapper playback: {text}"),
            });
        }
        Ok(resp.json().await?)
    }

    /// Tokens exposed for `AppleMusicApi::create_from_wrapper`.
    pub fn music_user_token(&self) -> Option<&str> {
        self.me
            .get("auth")
            .and_then(|a| a.get("music_user_token"))
            .and_then(|v| v.as_str())
    }

    pub fn dev_token(&self) -> Option<&str> {
        self.me
            .get("auth")
            .and_then(|a| a.get("dev_token"))
            .and_then(|v| v.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock(responses: Vec<String>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for body in responses {
                let (mut socket, _) = match listener.accept().await {
                    Ok(v) => v,
                    Err(_) => break,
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
    async fn creates_when_authenticated() {
        let base = spawn_mock(vec![
            r#"{"version":"0.0.2","auth":{"state":"logged_in","music_user_token":"mut","dev_token":"dev"}}"#.into(),
        ])
        .await;
        let api = WrapperApi::create(&base, "127.0.0.1", 10020, None, None)
            .await
            .unwrap();
        assert_eq!(api.music_user_token(), Some("mut"));
        assert_eq!(api.dev_token(), Some("dev"));
    }

    #[tokio::test]
    async fn rejects_wrong_version() {
        let base = spawn_mock(vec![r#"{"version":"0.0.1","auth":{"state":"logged_in"}}"#.into()]).await;
        let err = WrapperApi::create(&base, "127.0.0.1", 10020, None, None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Unsupported wrapper-v2 API version"));
    }

    #[tokio::test]
    async fn rejects_logged_out_without_credentials() {
        let base = spawn_mock(vec![r#"{"version":"0.0.2","auth":{"state":"logged_out"}}"#.into()]).await;
        let err = WrapperApi::create(&base, "127.0.0.1", 10020, None, None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("not authenticated"));
    }

    #[tokio::test]
    async fn unreachable_wrapper_error_names_endpoint_and_reason() {
        // Reserve an ephemeral port, then release it so connecting is refused.
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let base = format!("http://{addr}");
        let err = WrapperApi::create(&base, "127.0.0.1", 10020, None, None)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("Error fetching wrapper account info"), "{err}");
        assert!(err.contains(&format!("{base}/me")), "{err}");
        // The underlying transport reason (refused / connect) must survive.
        assert!(
            err.to_lowercase().contains("connect") || err.to_lowercase().contains("refused"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn fetches_playback() {
        let base = spawn_mock(vec![
            r#"{"version":"0.0.2","auth":{"state":"logged_in"}}"#.into(),
            r#"{"songList":[{"songId":"123"}]}"#.into(),
        ])
        .await;
        let api = WrapperApi::create(&base, "127.0.0.1", 10020, None, None)
            .await
            .unwrap();
        let playback = api.get_playback("123").await.unwrap();
        assert_eq!(playback["songList"][0]["songId"], "123");
    }

    #[tokio::test]
    #[ignore = "requires AMDL_TEST_WRAPPER_URL pointing to a live wrapper-v2 0.0.2 service; /playback assertions require an authenticated session"]
    async fn live_wrapper_me_protocol() {
        let base = std::env::var("AMDL_TEST_WRAPPER_URL").expect("set AMDL_TEST_WRAPPER_URL");
        let client = WrapperApi::build_client();
        let me = WrapperApi::get_me(&client, &base).await.expect("live /me");
        WrapperApi::validate_api_version(&me).expect("wrapper-v2 0.0.2");
        assert_eq!(me.pointer("/runtime/playback_ready"), Some(&json!(true)));
        assert_eq!(me.pointer("/runtime/initialized"), Some(&json!(true)));
        assert_eq!(me.pointer("/runtime/loader_ok"), Some(&json!(true)));

        let state = me
            .pointer("/auth/state")
            .and_then(Value::as_str)
            .expect("auth.state");
        if state == "logged_out" {
            eprintln!("wrapper is protocol-compatible but logged_out — run login.sh to enable /playback checks");
            return;
        }
        let api = WrapperApi::create(&base, "127.0.0.1", 10020, None, None)
            .await
            .expect("authenticated wrapper");
        let adam_id =
            std::env::var("AMDL_TEST_ADAM_ID").unwrap_or_else(|_| "1440833098".into());
        let playback = api
            .get_playback(&adam_id)
            .await
            .expect("live /playback");
        assert!(
            playback.get("songList").is_some(),
            "live /playback must carry songList"
        );
    }
}
