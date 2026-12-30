//! Native file dialogs and link-list import/export.
//!
//! All `pick_*` commands share one dialog helper. Text export uses a single
//! `save_text_file` command (native save dialog + write) instead of exposing a
//! separate arbitrary-path `write_text_file` primitive to the webview.

use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, FilePath};

const MAX_IMPORT_FILE_BYTES: u64 = 8 * 1024 * 1024;
const AUDIO_FILTER_EXTENSIONS: &[&str] = &[
    "m4a", "mp4", "mp3", "aac", "flac", "wav", "ogg", "opus", "aiff", "aif", "alac", "wma",
];

#[derive(Debug, serde::Serialize)]
pub struct ImportedTextFile {
    pub path: String,
    pub content: String,
}

fn path_string(file: Option<FilePath>) -> Option<String> {
    file.and_then(|f| f.into_path().ok())
        .map(|p| p.to_string_lossy().to_string())
}

async fn pick_file(
    app: &AppHandle,
    filter: Option<(&str, &[&str])>,
) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut builder = app.dialog().file();
    if let Some((label, exts)) = filter {
        builder = builder.add_filter(label, exts);
    }
    builder.pick_file(move |file| {
        let _ = tx.send(file);
    });
    let file = rx.await.map_err(|e| format!("文件对话框已关闭：{e}"))?;
    Ok(path_string(file))
}

async fn pick_save_path_inner(
    app: &AppHandle,
    default_name: String,
    extensions: Vec<String>,
) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let exts: Vec<&str> = extensions
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    let mut builder = app.dialog().file().set_file_name(&default_name);
    if !exts.is_empty() {
        let label = exts[0].to_ascii_uppercase();
        builder = builder.add_filter(label, &exts);
    }
    builder.save_file(move |file| {
        let _ = tx.send(file);
    });
    let file = rx.await.map_err(|e| format!("保存对话框已关闭：{e}"))?;
    Ok(path_string(file))
}

fn write_text_file(path: &str, content: &str) -> Result<String, String> {
    let target = std::path::PathBuf::from(path.trim());
    if target.as_os_str().is_empty() {
        return Err("文件路径为空".into());
    }
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("无法创建目录 {}：{e}", parent.display()))?;
        }
    }
    std::fs::write(&target, content.as_bytes())
        .map_err(|e| format!("无法写入 {}：{e}", target.display()))?;
    Ok(target.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn pick_cookies_file(app: AppHandle) -> Result<Option<String>, String> {
    pick_file(&app, Some(("Cookies", &["txt"]))).await
}

#[tauri::command]
pub async fn pick_wvd_file(app: AppHandle) -> Result<Option<String>, String> {
    pick_file(&app, Some(("Widevine Device", &["wvd"]))).await
}

#[tauri::command]
pub async fn pick_output_dir(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |dir| {
        let _ = tx.send(dir);
    });
    let dir = rx.await.map_err(|e| format!("目录选择器已关闭：{e}"))?;
    Ok(path_string(dir))
}

#[tauri::command]
pub async fn pick_save_path(
    app: AppHandle,
    default_name: String,
    extensions: Vec<String>,
) -> Result<Option<String>, String> {
    pick_save_path_inner(&app, default_name, extensions).await
}

/// Pick a TXT / CSV / M3U playlist file and return its UTF-8 contents.
#[tauri::command]
pub async fn pick_import_file(app: AppHandle) -> Result<Option<ImportedTextFile>, String> {
    let Some(path) = pick_file(&app, Some(("Playlist & Text", &["txt", "csv", "m3u8", "m3u"]))).await?
    else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(path);
    let meta = std::fs::metadata(&path)
        .map_err(|e| format!("无法读取 {}：{e}", path.display()))?;
    if meta.len() > MAX_IMPORT_FILE_BYTES {
        return Err(format!(
            "文件过大（{} 字节，上限 {MAX_IMPORT_FILE_BYTES} 字节）",
            meta.len()
        ));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("无法读取 {}：{e}", path.display()))?;
    let content = String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .to_string();
    Ok(Some(ImportedTextFile {
        path: path.to_string_lossy().to_string(),
        content,
    }))
}

/// Pick one or more audio files to import into the local music library.
#[tauri::command]
pub async fn pick_audio_files(app: AppHandle) -> Result<Option<Vec<String>>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Audio", AUDIO_FILTER_EXTENSIONS)
        .pick_files(move |files| {
            let _ = tx.send(files);
        });
    let files = rx.await.map_err(|e| format!("文件对话框已关闭：{e}"))?;
    Ok(Some(
        files
            .unwrap_or_default()
            .into_iter()
            .filter_map(|file| file.into_path().ok())
            .map(|path| path.to_string_lossy().to_string())
            .collect(),
    ))
}

/// Show a native save dialog and write UTF-8 text to the chosen file.
/// Returns `Ok(None)` when the user cancels.
#[tauri::command]
pub async fn save_text_file(
    app: AppHandle,
    default_name: String,
    extensions: Vec<String>,
    content: String,
) -> Result<Option<String>, String> {
    let Some(target) = pick_save_path_inner(&app, default_name, extensions).await? else {
        return Ok(None);
    };
    let content = tokio::task::spawn_blocking(move || write_text_file(&target, &content))
        .await
        .map_err(|e| format!("保存文件失败：{e}"))??;
    Ok(Some(content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_text_file_creates_parent_and_writes_content() {
        let dir = std::env::temp_dir().join(format!("amdl-write-{}", uuid::Uuid::new_v4()));
        let target = dir.join("links.txt");
        let written = write_text_file(
            &target.to_string_lossy(),
            "https://music.apple.com/cn/song/1\n",
        )
        .unwrap();
        assert_eq!(std::path::PathBuf::from(written), target);
        let text = std::fs::read_to_string(&target).unwrap();
        assert_eq!(text, "https://music.apple.com/cn/song/1\n");
        std::fs::remove_dir_all(&dir).ok();
        assert!(write_text_file("   ", "x").is_err());
    }
}
