//! Bundled macOS arm64 `native-lite` supervisor.
//!
//! The verified native-lite runtime is shipped inside the application bundle
//! (`Contents/Resources/native-lite`). This module owns its whole lifecycle:
//! locate the bundled executable, run Apple ID / 2FA sign-in, start a loopback
//! helper on an ephemeral port once a session exists, persist its URL to
//! settings so the download engine can use it, and terminate it on exit.
//!
//! There is no external script, launchd agent, or Docker dependency in this
//! path; a user-supplied remote `native_lite_url` still takes precedence when
//! `native_lite_embedded` is false or the configured host is not loopback.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::Mutex;

use amdl_core::paths;
use amdl_core::settings;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(120);
const AUTH_TIMEOUT: Duration = Duration::from_secs(200);

struct ServiceSlot {
    child: Child,
    port: u16,
}

pub struct AuthSession {
    child: Child,
    stdout: BufReader<ChildStdout>,
    created_at: Instant,
}

pub struct NativeSupervisor {
    service: Arc<Mutex<Option<ServiceSlot>>>,
    auth: Arc<Mutex<Option<AuthSession>>>,
    start_gate: Arc<Mutex<()>>,
    http: reqwest::Client,
}

impl Default for NativeSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeSupervisor {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            service: Arc::new(Mutex::new(None)),
            auth: Arc::new(Mutex::new(None)),
            start_gate: Arc::new(Mutex::new(())),
            http,
        }
    }

    /// Locate the bundled `native-lite-server` executable.
    ///
    /// Resolution order: explicit `AMDL_NATIVE_RUNTIME_DIR` (directory or
    /// executable), the running `.app/Contents/Resources/native-lite`, and
    /// the source checkout resource directory. Both the flattened layout
    /// shipped by `bundle.resources` (`native-lite/native-lite-server`) and
    /// the upstream archive layout (`native-lite/native-runtime/native-lite-server`)
    /// are accepted.
    pub fn bundled_server() -> Option<PathBuf> {
        fn server_in(dir: &Path) -> Option<PathBuf> {
            for rel in [
                PathBuf::from("native-lite-server"),
                PathBuf::from("native-runtime").join("native-lite-server"),
            ] {
                let candidate = dir.join(rel);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            None
        }

        if let Ok(explicit) = std::env::var("AMDL_NATIVE_RUNTIME_DIR") {
            let p = PathBuf::from(explicit.trim());
            if p.file_name().and_then(|s| s.to_str()) == Some("native-lite-server") {
                if p.is_file() {
                    return Some(p);
                }
            } else if let Some(candidate) = server_in(&p) {
                return Some(candidate);
            }
        }
        let exe = std::env::current_exe().ok()?;
        for ancestor in exe.ancestors().take(5) {
            let base = ancestor
                .join("Contents")
                .join("Resources")
                .join("native-lite");
            if let Some(candidate) = server_in(&base) {
                return Some(candidate);
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            for ancestor in cwd.ancestors().take(5) {
                let base = ancestor
                    .join("rust")
                    .join("crates")
                    .join("amdl-app")
                    .join("resources")
                    .join("native-lite");
                if let Some(candidate) = server_in(&base) {
                    return Some(candidate);
                }
            }
        }
        None
    }

    /// Writable session directory for the bundled runtime.
    pub fn session_dir() -> PathBuf {
        paths::data_dir().join("native-session")
    }

    /// Whether the bundled helper should be used instead of an external service.
    pub fn embedded_allowed() -> bool {
        if std::env::var("AMDL_NATIVE_EXTERNAL")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false)
        {
            return false;
        }
        let doc = settings::load();
        if doc.get("native_lite_embedded").and_then(|v| v.as_bool()) == Some(false) {
            return false;
        }
        let cfg = settings::native_lite_config_from(&doc);
        let host = cfg
            .url
            .split("://")
            .nth(1)
            .unwrap_or(&cfg.url)
            .split('/')
            .next()
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("");
        host.is_empty()
            || matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
    }

    fn log_file() -> PathBuf {
        Self::session_dir().join("native-lite.log")
    }

    fn open_log() -> Stdio {
        let path = Self::log_file();
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")));
        match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            Ok(file) => Stdio::from(file),
            Err(_) => Stdio::null(),
        }
    }

    fn log_tail(limit: usize) -> String {
        std::fs::read_to_string(Self::log_file())
            .map(|text| {
                text.lines()
                    .rev()
                    .take(limit)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    }

    fn prepare_session() -> Result<PathBuf, String> {
        let dir = Self::session_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("无法创建原生会话目录 {}: {e}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(dir)
    }

    async fn free_loopback_port() -> Result<u16, String> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("无法分配本机端口：{e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("无法分配本机端口：{e}"))?
            .port();
        drop(listener);
        Ok(port)
    }

    async fn status_json(&self, port: u16) -> Option<Value> {
        let resp = self
            .http
            .get(format!("http://127.0.0.1:{port}/status"))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.json::<Value>().await.ok()
    }

    /// Return the URL of an already-running, healthy bundled helper.
    pub async fn running_url(&self) -> Option<String> {
        let slot = self.service.lock().await;
        let slot = slot.as_ref()?;
        slot.child.id()?;
        let status = self.status_json(slot.port).await?;
        if status.get("code").and_then(|v| v.as_i64()) != Some(0) {
            return None;
        }
        Some(format!("http://127.0.0.1:{}", slot.port))
    }

    async fn stop_service(&self) {
        let mut slot = self.service.lock().await;
        if let Some(mut service) = slot.take() {
            let _ = service.child.kill().await;
            let _ = service.child.wait().await;
        }
    }

    async fn stop_auth(&self) {
        let mut auth = self.auth.lock().await;
        if let Some(mut session) = auth.take() {
            let _ = session.child.kill().await;
            let _ = session.child.wait().await;
        }
    }

    /// Whether a resumed Apple ID session exists on disk.
    pub fn has_cached_account() -> bool {
        let dir = Self::session_dir();
        dir.join("APPLE_ID").is_file() || dir.join("MUSIC_TOKEN").is_file()
    }

    /// Ensure the bundled helper is running with a valid Apple ID session.
    /// Errors include the helper's own log tail for actionable diagnostics.
    pub async fn ensure_running(&self) -> Result<String, String> {
        if !Self::embedded_allowed() {
            return Err("已配置为使用外部原生服务".into());
        }
        if !Self::has_cached_account() {
            return Err("内置原生引擎尚未登录 Apple ID，请在设置页登录".into());
        }
        let _gate = self.start_gate.lock().await;
        if let Some(url) = self.running_url().await {
            return Ok(url);
        }
        self.stop_service().await;

        let server = Self::bundled_server()
            .ok_or_else(|| "未找到内置原生运行时（Contents/Resources/native-lite）".to_string())?;
        let runtime_dir = server
            .parent()
            .ok_or_else(|| "无法确定内置原生运行时目录".to_string())?;
        let session_dir = Self::prepare_session()?;
        let port = Self::free_loopback_port().await?;

        let mut child = Command::new(&server)
            .arg("--runtime-dir")
            .arg(runtime_dir)
            .arg("--base-dir")
            .arg(&session_dir)
            .arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Self::open_log())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("启动内置原生服务失败：{e}"))?;

        let deadline = Instant::now() + STARTUP_TIMEOUT;
        let mut last_status: Option<Value> = None;
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                let tail = Self::log_tail(12);
                return Err(if tail.contains("no cached account") || tail.contains("APPLE_ID") {
                    "内置原生引擎尚未登录 Apple ID，请在「设置 → Dolby Atmos 原版 · macOS 原生」登录".into()
                } else {
                    format!("内置原生服务提前退出：{}", tail)
                });
            }
            if let Some(status) = self.status_json(port).await {
                last_status = Some(status.clone());
                if status.get("code").and_then(|v| v.as_i64()) == Some(0) {
                    let authed = status
                        .get("data")
                        .and_then(|d| d.get("regions"))
                        .is_some_and(|r| !r.is_array() || !r.as_array().unwrap().is_empty());
                    if !authed {
                        let _ = child.kill().await;
                        return Err("内置原生引擎尚未登录 Apple ID，请在设置页登录".into());
                    }
                    let url = format!("http://127.0.0.1:{port}");
                    *self.service.lock().await = Some(ServiceSlot { child, port });
                    let _ = settings::merge_and_save(&json!({
                        "native_lite_enabled": true,
                        "native_lite_embedded": true,
                        "native_lite_url": url,
                    }));
                    return Ok(url);
                }
            }
            if Instant::now() >= deadline {
                let _ = child.kill().await;
                let tail = Self::log_tail(12);
                let hint = last_status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "无响应".into());
                return Err(format!("内置原生服务启动超时（{hint}）：{tail}"));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// Start `--authenticate` and feed Apple ID credentials.
    /// Returns `requires_2fa: true` when a 2FA code is needed, in which case
    /// the process stays alive for [`Self::login_2fa`].
    pub async fn login(&self, username: &str, password: &str) -> Result<Value, String> {
        if !Self::embedded_allowed() {
            return Err("当前使用外部原生服务，无法在应用内登录".into());
        }
        let username = username.trim();
        if username.is_empty() || password.is_empty() {
            return Err("请输入 Apple ID 与密码".into());
        }
        let server = Self::bundled_server()
            .ok_or_else(|| "未找到内置原生运行时".to_string())?;
        let runtime_dir = server.parent().unwrap_or(Path::new("."));
        let session_dir = Self::prepare_session()?;

        let _gate = self.start_gate.lock().await;
        self.stop_service().await;
        self.stop_auth().await;

        let mut child = Command::new(&server)
            .arg("--runtime-dir")
            .arg(runtime_dir)
            .arg("--base-dir")
            .arg(&session_dir)
            .arg("--authenticate")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Self::open_log())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("无法启动登录进程：{e}"))?;

        let mut stdin = child.stdin.take().ok_or("无法写入登录凭据")?;
        let credentials = serde_json::to_string(&json!({"username": username, "password": password}))
            .map_err(|e| e.to_string())?;
        stdin
            .write_all(format!("{credentials}\n").as_bytes())
            .await
            .map_err(|e| format!("无法写入登录凭据：{e}"))?;
        stdin.shutdown().await.ok();
        drop(stdin);

        let stdout = child.stdout.take().ok_or("无法读取登录响应")?;
        let mut reader = BufReader::new(stdout);
        let line = read_auth_line(&mut reader, AUTH_TIMEOUT).await?;
        let event: Value = serde_json::from_str(&line)
            .map_err(|_| format!("无法解析登录响应：{}", Self::log_tail(8)))?;

        match event.get("event").and_then(|v| v.as_str()) {
            Some("twoFactorRequired") => {
                *self.auth.lock().await = Some(AuthSession {
                    child,
                    stdout: reader,
                    created_at: Instant::now(),
                });
                Ok(json!({
                    "requires_2fa": true,
                    "challenge": event.get("challenge").and_then(|v| v.as_str()).unwrap_or(""),
                }))
            }
            Some("authResult") => {
                drop(reader);
                let _ = child.wait().await;
                if event.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                    drop(_gate);
                    let url = self.ensure_running().await?;
                    Ok(json!({"ok": true, "account": event.get("account"), "url": url}))
                } else {
                    let reason = event
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Apple ID 登录失败");
                    Err(reason.to_string())
                }
            }
            _ => Err(format!("意外的登录响应：{line}")),
        }
    }

    /// Supply the 6-digit 2FA code for a pending [`Self::login`] session.
    pub async fn login_2fa(&self, code: &str) -> Result<Value, String> {
        let code = code.trim();
        if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            return Err("请输入 6 位数字验证码".into());
        }
        let mut guard = self.auth.lock().await;
        let mut session = guard.take().ok_or("没有待完成的 2FA 登录，请重新登录")?;
        if session.created_at.elapsed() > AUTH_TIMEOUT {
            let _ = session.child.kill().await;
            return Err("2FA 登录已超时，请重新开始".into());
        }
        let session_dir = Self::prepare_session()?;
        let code_file = session_dir.join("2fa.txt");
        std::fs::write(&code_file, code).map_err(|e| format!("无法写入验证码：{e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&code_file, std::fs::Permissions::from_mode(0o600));
        }

        let line = read_auth_line(&mut session.stdout, AUTH_TIMEOUT).await?;
        let event: Value = serde_json::from_str(&line)
            .map_err(|_| format!("无法解析 2FA 响应：{}", Self::log_tail(8)))?;
        drop(guard);
        drop(session.stdout);
        let _ = session.child.wait().await;

        if event.get("event").and_then(|v| v.as_str()) == Some("authResult")
            && event.get("ok").and_then(|v| v.as_bool()) == Some(true)
        {
            let url = self.ensure_running().await?;
            Ok(json!({"ok": true, "account": event.get("account"), "url": url}))
        } else {
            let reason = event
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("2FA 验证失败");
            Err(reason.to_string())
        }
    }

    /// Stop the bundled helper when switching to a remote backend, while
    /// keeping the cached Apple ID session so switching back to bundled mode
    /// can resume without signing in again.
    pub async fn pause(&self) {
        self.stop_service().await;
        self.stop_auth().await;
    }

    /// Forget the Apple ID session and stop the bundled helper.
    pub async fn logout(&self) {
        self.stop_service().await;
        self.stop_auth().await;
        let dir = Self::session_dir();
        if dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        let _ = std::fs::remove_dir_all(&path);
                    } else {
                        let _ = std::fs::remove_file(&path);
                    }
                }
            }
        }
    }

    /// Terminate all managed child processes (called on application exit).
    pub async fn shutdown(&self) {
        self.stop_service().await;
        self.stop_auth().await;
    }
}

async fn read_auth_line(reader: &mut BufReader<ChildStdout>, timeout: Duration) -> Result<String, String> {
    let mut line = String::new();
    let read = tokio::time::timeout(timeout, reader.read_line(&mut line)).await;
    match read {
        Ok(Ok(0)) => Err(format!("登录进程已退出：{}", NativeSupervisor::log_tail(10))),
        Ok(Ok(_)) => Ok(line.trim().to_string()),
        Ok(Err(e)) => Err(format!("读取登录响应失败：{e}")),
        Err(_) => Err("Apple ID 登录超时，请重试".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct EnvGuard(&'static str, Option<std::ffi::OsString>);
    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let old = std::env::var_os(key);
            std::env::set_var(key, value);
            Self(key, old)
        }
    }
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match self.1.take() {
                Some(v) => std::env::set_var(self.0, v),
                None => std::env::remove_var(self.0),
            }
        }
    }

    #[test]
    fn embedded_allowed_respects_external_url_and_flag() {
        let dir = std::env::temp_dir().join(format!("amdl-emb-cfg-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let guard = EnvGuard::set("AMDL_DATA_DIR", dir.to_str().unwrap());
        assert!(NativeSupervisor::embedded_allowed());
        settings::merge_and_save(&json!({"native_lite_url": "http://192.168.1.9:12340"})).unwrap();
        assert!(!NativeSupervisor::embedded_allowed());
        settings::merge_and_save(&json!({
            "native_lite_url": "http://127.0.0.1:12340",
            "native_lite_embedded": true
        }))
        .unwrap();
        assert!(NativeSupervisor::embedded_allowed());
        settings::merge_and_save(&json!({"native_lite_embedded": false})).unwrap();
        assert!(!NativeSupervisor::embedded_allowed());
        drop(guard);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn session_dir_is_inside_data_dir() {
        let dir = std::env::temp_dir().join(format!("amdl-emb-dir-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let guard = EnvGuard::set("AMDL_DATA_DIR", dir.to_str().unwrap());
        assert_eq!(NativeSupervisor::session_dir(), dir.join("native-session"));
        drop(guard);
        std::fs::remove_dir_all(&dir).ok();
    }
}
