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
}
