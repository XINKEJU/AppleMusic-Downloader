//! Native file dialogs for cookies, output folder and local audio import/export.
//!
//! All `pick_*` commands share one dialog helper. No arbitrary-path write
//! primitive is exposed to the webview.

use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, FilePath};

const AUDIO_FILTER_EXTENSIONS: &[&str] = &[
    "m4a", "mp4", "mp3", "aac", "flac", "wav", "ogg", "opus", "aiff", "aif", "alac", "wma",
];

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
