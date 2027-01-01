//! `settings.json` persistence — atomic merge-on-write, same semantics as the
//! Python server: a POST merges top-level keys into the existing document.

use std::path::Path;

use serde_json::{Map, Value};

use crate::paths;

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid settings json: {0}")]
    Json(#[from] serde_json::Error),
}

/// Read the settings document; returns an empty object when missing or corrupt.
pub fn load() -> Value {
    load_from(&paths::settings_file())
}

pub fn load_from(path: &Path) -> Value {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|_| Value::Object(Map::new())),
        Err(_) => Value::Object(Map::new()),
    }
}

/// Merge `patch` into the stored settings and persist atomically.
pub fn merge_and_save(patch: &Value) -> Result<Value, SettingsError> {
    save_to(&paths::settings_file(), patch)
}

/// Resolved wrapper-v2 connection settings.
///
/// Settings persisted in `settings.json` take precedence over process
/// environment variables. This is essential on macOS: a `.app` launched from
/// Finder / Dock does not inherit shell exports, so `AMDL_WRAPPER_URL` set in
/// `.zshrc` would otherwise never reach the embedded server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapperConfig {
    pub enabled: bool,
    pub url: Option<String>,
    pub decrypt_host: String,
    pub decrypt_port: u16,
}

impl WrapperConfig {
    pub fn is_ready(&self) -> bool {
        self.enabled && self.url.is_some()
    }
}

pub fn wrapper_config() -> WrapperConfig {
    wrapper_config_from(&load())
}

pub fn wrapper_config_from(doc: &Value) -> WrapperConfig {
    fn clean(value: Option<&str>) -> Option<String> {
        value
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }
    fn setting(doc: &Value, key: &str) -> Option<String> {
        clean(
            doc.get(key)
                .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_number().map(|n| n.to_string())))
                .as_deref(),
        )
    }
    fn env(key: &str) -> Option<String> {
        clean(std::env::var(key).ok().as_deref())
    }

    let enabled = doc
        .get("wrapper_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or_else(|| {
            env("AMDL_WRAPPER_ENABLED")
                .map(|v| !matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off"))
                .unwrap_or(false)
        });
    let url = setting(doc, "wrapper_url").or_else(|| env("AMDL_WRAPPER_URL"));
    let decrypt_host = setting(doc, "wrapper_decrypt_host")
        .or_else(|| env("AMDL_WRAPPER_DECRYPT_HOST"))
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let decrypt_port = setting(doc, "wrapper_decrypt_port")
        .or_else(|| env("AMDL_WRAPPER_DECRYPT_PORT"))
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(10020);

    WrapperConfig {
        enabled,
        url,
        decrypt_host,
        decrypt_port,
    }
}

/// Resolved macOS native-lite backend settings.
///
/// `native-lite` runs Apple Music's Android arm64 libraries directly inside a
/// macOS host process (no Docker, Linux VM, QEMU or chroot). It serves the
/// wrapper-lite HTTP API on loopback, including `/key?format=aes128cbc` which
/// yields a self-verified AES-128-CBC `(key, iv)` pair for FairPlay streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeLiteConfig {
    pub enabled: bool,
    pub url: String,
}

impl NativeLiteConfig {
    pub fn is_ready(&self) -> bool {
        self.enabled && !self.url.trim().is_empty()
    }
}

pub fn native_lite_config() -> NativeLiteConfig {
    native_lite_config_from(&load())
}

pub fn native_lite_config_from(doc: &Value) -> NativeLiteConfig {
    fn clean(value: Option<&str>) -> Option<String> {
        value
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }
    fn setting(doc: &Value, key: &str) -> Option<String> {
        clean(
            doc.get(key)
                .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_number().map(|n| n.to_string())))
                .as_deref(),
        )
    }
    fn env(key: &str) -> Option<String> {
        clean(std::env::var(key).ok().as_deref())
    }

    let enabled = doc
        .get("native_lite_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or_else(|| {
            env("AMDL_NATIVE_LITE_ENABLED")
                .map(|v| !matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off"))
                .unwrap_or(true)
        });
    let url = setting(doc, "native_lite_url")
        .or_else(|| env("AMDL_NATIVE_LITE_URL"))
        .unwrap_or_else(|| "http://127.0.0.1:12340".to_string());
    NativeLiteConfig { enabled, url }
}

pub fn save_to(path: &Path, patch: &Value) -> Result<Value, SettingsError> {
    let mut existing = load_from(path);
    if let (Some(target), Some(source)) = (existing.as_object_mut(), patch.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    } else if patch.is_object() {
        existing = patch.clone();
    }

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    let text = serde_json::to_string_pretty(&existing)?;
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(existing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merge_keeps_unknown_keys() {
        let dir = std::env::temp_dir().join(format!("amdl-settings-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        std::fs::write(&file, r#"{"cookies_path":"/a.txt","theme":"light"}"#).unwrap();

        let merged = save_to(&file, &json!({"theme": "dark"})).unwrap();
        assert_eq!(merged["cookies_path"], json!("/a.txt"));
        assert_eq!(merged["theme"], json!("dark"));
        let reread = load_from(&file);
        assert_eq!(reread["theme"], json!("dark"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_file_falls_back_to_empty() {
        let dir = std::env::temp_dir().join(format!("amdl-settings-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        std::fs::write(&file, "{not json").unwrap();
        assert_eq!(load_from(&file), json!({}));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Serialises tests that read or mutate the `AMDL_WRAPPER_*` environment
    /// variables: they share process-wide state and would race otherwise.
    static WRAPPER_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn lock_wrapper_env() -> std::sync::MutexGuard<'static, ()> {
        WRAPPER_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    struct EnvGuard(&'static str, Option<std::ffi::OsString>);
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match self.1.take() {
                Some(v) => std::env::set_var(self.0, v),
                None => std::env::remove_var(self.0),
            }
        }
    }

    #[test]
    fn wrapper_config_prefers_persisted_settings_over_env() {
        let _env = lock_wrapper_env();
        let guard = EnvGuard(
            "AMDL_WRAPPER_URL",
            std::env::var_os("AMDL_WRAPPER_URL"),
        );
        std::env::set_var("AMDL_WRAPPER_URL", "http://127.0.0.1:9999");
        let cfg = wrapper_config_from(&json!({
            "wrapper_enabled": true,
            "wrapper_url": "http://127.0.0.1:8080",
            "wrapper_decrypt_host": "192.168.1.9",
            "wrapper_decrypt_port": "11020"
        }));
        assert_eq!(cfg.url.as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(cfg.decrypt_host, "192.168.1.9");
        assert_eq!(cfg.decrypt_port, 11020);
        assert!(cfg.is_ready());
        drop(guard);
    }

    #[test]
    fn wrapper_config_falls_back_to_env() {
        let _env = lock_wrapper_env();
        let guard = (
            EnvGuard("AMDL_WRAPPER_URL", std::env::var_os("AMDL_WRAPPER_URL")),
            EnvGuard("AMDL_WRAPPER_ENABLED", std::env::var_os("AMDL_WRAPPER_ENABLED")),
        );
        std::env::set_var("AMDL_WRAPPER_URL", "http://127.0.0.1:10080");
        std::env::set_var("AMDL_WRAPPER_ENABLED", "1");
        let cfg = wrapper_config_from(&json!({}));
        assert_eq!(cfg.url.as_deref(), Some("http://127.0.0.1:10080"));
        assert!(cfg.is_ready());
        drop(guard);
    }

    #[test]
    fn wrapper_config_disabled_and_defaults() {
        let _env = lock_wrapper_env();
        // Bundled native engine is the default; wrapper-v2 is opt-in only.
        let cfg = wrapper_config_from(&json!({}));
        assert!(!cfg.is_ready());
        let cfg = wrapper_config_from(&json!({"wrapper_enabled": false}));
        assert!(!cfg.is_ready());
        let cfg = wrapper_config_from(&json!({
            "wrapper_enabled": true,
            "wrapper_url": "http://127.0.0.1:8080",
            "wrapper_decrypt_port": "not-a-port"
        }));
        assert_eq!(cfg.decrypt_host, "127.0.0.1");
        assert_eq!(cfg.decrypt_port, 10020);
    }

    #[test]
    fn native_lite_config_defaults_and_overrides() {
        let guard = EnvGuard(
            "AMDL_NATIVE_LITE_URL",
            std::env::var_os("AMDL_NATIVE_LITE_URL"),
        );
        std::env::set_var("AMDL_NATIVE_LITE_URL", "http://127.0.0.1:19999");
        let cfg = native_lite_config_from(&json!({}));
        assert!(cfg.is_ready());
        assert_eq!(cfg.url, "http://127.0.0.1:19999");
        let cfg = native_lite_config_from(&json!({"native_lite_url": "http://127.0.0.1:12345"}));
        assert_eq!(cfg.url, "http://127.0.0.1:12345");
        let cfg = native_lite_config_from(&json!({"native_lite_enabled": false}));
        assert!(!cfg.is_ready());
        drop(guard);
    }
}
