//! Resolve output directories and reveal files/folders in the system file
//! manager. All path resolution delegates to `amdl_core::paths` so the download
//! engine, settings and Finder actions agree on a single absolute path.

use std::path::{Path, PathBuf};

use amdl_core::paths::{ensure_writable_dir, resolve_user_path};

/// Resolve `raw` (or the persisted `output_path` setting) against `base`.
fn resolve_output_dir_with(raw: Option<&str>, default_raw: &str, base: &Path) -> PathBuf {
    let chosen = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_raw.trim());
    resolve_user_path(chosen, base)
}

fn resolve_output_dir(raw: Option<&str>) -> PathBuf {
    let settings = amdl_core::settings::load();
    let default_output = settings
        .get("output_path")
        .and_then(|v| v.as_str())
        .unwrap_or("./Apple Music")
        .to_string();
    resolve_output_dir_with(raw, &default_output, &amdl_core::paths::data_dir())
}

fn launch_folder(dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("无法打开访达：{e}"))
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("无法打开文件资源管理器：{e}"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("无法打开文件管理器：{e}"))
    }
}

fn launch_reveal(target: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(target)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("无法在访达中显示文件：{e}"))
    }
    #[cfg(target_os = "windows")]
    {
        // Pass `/select,` as its own argument so Explorer's legacy parser does
        // not split paths containing spaces.
        std::process::Command::new("explorer")
            .arg("/select,")
            .arg(target)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("无法在资源管理器中显示文件：{e}"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        match target.parent().filter(|p| p.is_dir()) {
            Some(parent) => launch_folder(parent),
            None => Err(format!("找不到文件所在目录：{}", target.display())),
        }
    }
}

/// Open the downloads folder in Finder / Explorer. When `path` is omitted the
/// persisted `output_path` setting is used. Returns the absolute directory
/// actually opened so the UI can report an accurate location.
#[tauri::command]
pub async fn open_output_folder(path: Option<String>) -> Result<String, String> {
    let dir = resolve_output_dir(path.as_deref());
    let dir = tokio::task::spawn_blocking(move || -> Result<PathBuf, String> {
        ensure_writable_dir(&dir)
            .map_err(|e| format!("无法创建下载目录 {}：{e}", dir.display()))?;
        if !dir.is_dir() {
            return Err(format!("{} 不是文件夹", dir.display()));
        }
        launch_folder(&dir)?;
        Ok(dir)
    })
    .await
    .map_err(|e| format!("打开文件夹失败：{e}"))??;
    Ok(dir.to_string_lossy().to_string())
}

/// Reveal a file (or folder) in the system file manager. When the exact target
/// no longer exists, the closest existing ancestor folder is opened and
/// returned, so the toast always names the folder that was actually opened.
#[tauri::command]
pub async fn reveal_path(path: String) -> Result<String, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("路径为空".into());
    }
    let resolved = resolve_user_path(trimmed, &amdl_core::paths::data_dir());
    let shown = tokio::task::spawn_blocking(move || -> Result<PathBuf, String> {
        if resolved.is_dir() {
            launch_folder(&resolved)?;
            return Ok(resolved);
        }
        if resolved.exists() {
            launch_reveal(&resolved)?;
            return Ok(resolved);
        }
        if let Some(ancestor) = resolved.ancestors().skip(1).find(|p| p.is_dir()) {
            launch_folder(ancestor)?;
            return Ok(ancestor.to_path_buf());
        }
        Err(format!("路径不存在：{}", resolved.display()))
    })
    .await
    .map_err(|e| format!("显示文件失败：{e}"))??;
    Ok(shown.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_dir_resolution_handles_relative_absolute_and_defaults() {
        let base = Path::new("/tmp/amdl-base");
        assert_eq!(
            resolve_output_dir_with(None, "./Apple Music", base),
            base.join("Apple Music")
        );
        assert_eq!(
            resolve_output_dir_with(Some("./Downloads"), "./Apple Music", base),
            base.join("Downloads")
        );
        assert_eq!(
            resolve_output_dir_with(Some("  "), "/abs/Music", base),
            PathBuf::from("/abs/Music")
        );
        assert_eq!(
            resolve_output_dir_with(Some("/custom/out"), "./Apple Music", base),
            PathBuf::from("/custom/out")
        );
        assert_eq!(
            resolve_output_dir_with(Some(""), "", base),
            base.to_path_buf()
        );
        assert!(resolve_output_dir_with(Some("~/Music"), "", base).ends_with("Music"));
    }
}
