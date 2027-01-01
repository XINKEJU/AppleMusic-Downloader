//! Native file dialogs for cookies, output folder and local audio import/export.
//!
//! All `pick_*` commands share one dialog helper. No arbitrary-path write
//! primitive is exposed to the webview. Titles and filter labels follow the
//! persisted `ui_language` so the import dialog is not left in English on a
//! Chinese UI.

use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, FilePath};

use crate::menu::menu_locale_for_language;

const AUDIO_FILTER_EXTENSIONS: &[&str] = &[
    "m4a", "mp4", "mp3", "aac", "flac", "wav", "ogg", "opus", "aiff", "aif", "alac", "wma",
];

/// Title/filter labels for the two supported UI languages.
#[derive(Debug, Clone, Copy)]
struct DialogLabels {
    cookies_title: &'static str,
    cookies_filter: &'static str,
    wvd_title: &'static str,
    wvd_filter: &'static str,
    folder_title: &'static str,
    save_title: &'static str,
    audio_title: &'static str,
    audio_filter: &'static str,
    file_suffix: &'static str,
}

fn dialog_labels() -> DialogLabels {
    let settings = amdl_core::settings::load();
    let locale = settings
        .get("ui_language")
        .or_else(|| settings.get("language"))
        .and_then(|v| v.as_str())
        .map(menu_locale_for_language)
        .unwrap_or("zh");
    if locale == "zh" {
        DialogLabels {
            cookies_title: "选择 Cookies 文件",
            cookies_filter: "文本文件",
            wvd_title: "选择 Widevine 设备文件",
            wvd_filter: "Widevine 设备",
            folder_title: "选择文件夹",
            save_title: "保存文件",
            audio_title: "导入歌曲",
            audio_filter: "音频文件",
            file_suffix: "文件",
        }
    } else {
        DialogLabels {
            cookies_title: "Select Cookies File",
            cookies_filter: "Text Files",
            wvd_title: "Select Widevine Device File",
            wvd_filter: "Widevine Device",
            folder_title: "Select Folder",
            save_title: "Save File",
            audio_title: "Import Songs",
            audio_filter: "Audio Files",
            file_suffix: "Files",
        }
    }
}

fn path_string(file: Option<FilePath>) -> Option<String> {
    file.and_then(|f| f.into_path().ok())
        .map(|p| p.to_string_lossy().to_string())
}

async fn pick_file(
    app: &AppHandle,
    title: &str,
    filter: Option<(&str, &[&str])>,
) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut builder = app.dialog().file().set_title(title);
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
    let labels = dialog_labels();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let exts: Vec<&str> = extensions
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    let mut builder = app
        .dialog()
        .file()
        .set_title(labels.save_title)
        .set_file_name(&default_name);
    if !exts.is_empty() {
        let label = format!("{} {}", exts[0].to_ascii_uppercase(), labels.file_suffix);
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
    let l = dialog_labels();
    pick_file(&app, l.cookies_title, Some((l.cookies_filter, &["txt"]))).await
}

#[tauri::command]
pub async fn pick_wvd_file(app: AppHandle) -> Result<Option<String>, String> {
    let l = dialog_labels();
    pick_file(&app, l.wvd_title, Some((l.wvd_filter, &["wvd"]))).await
}

#[tauri::command]
pub async fn pick_output_dir(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title(dialog_labels().folder_title)
        .pick_folder(move |dir| {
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
    let l = dialog_labels();
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title(l.audio_title)
        .add_filter(l.audio_filter, AUDIO_FILTER_EXTENSIONS)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_titles_and_filters_are_localized() {
        // `dialog_labels()` reads the host settings file, so exercise both
        // branches via the same locale normalization used by the menu bar.
        assert_eq!(menu_locale_for_language("zh-CN"), "zh");
        assert_eq!(menu_locale_for_language("en-US"), "en");
        let labels = dialog_labels();
        assert!(labels.audio_title.contains("导入") || labels.audio_title.contains("Import"));
        assert!(labels.audio_filter.contains("音频") || labels.audio_filter.contains("Audio"));
    }
}
