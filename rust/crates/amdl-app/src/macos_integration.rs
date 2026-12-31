//! macOS desktop integration: Finder drag-and-drop import, a menu-bar tray
//! with playback controls, and system media keys / Now Playing metadata.
//!
//! All commands are also compiled on non-macOS targets as no-ops so the
//! frontend can call them unconditionally.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tauri::{AppHandle, Manager};

use crate::menu;

pub const TRAY_ID: &str = "amdl-tray";
const TRAY_TITLE_ID: &str = "tray_now_playing";
static LAST_TRAY_TITLE: Mutex<String> = Mutex::new(String::new());

/// Import audio files dropped onto the window (Finder → app), then tell the
/// webview to refresh its local library and play the first imported track.
pub fn handle_dropped_files(app: &AppHandle, paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    let raw: Vec<String> = paths.iter().filter_map(|p| p.to_str().map(str::to_owned)).collect();
    if raw.is_empty() {
        return;
    }
    let state = app.state::<amdl_server::AppState>();
    let summary = amdl_core::local_library::import_paths(&state.db, &raw);
    let json = serde_json::to_string(&serde_json::json!({
        "added": summary.added,
        "skipped": summary.skipped,
        "errors": summary.errors,
        "play": summary.added > 0,
    }))
    .unwrap_or_else(|_| "{}".to_string());
    if let Some(window) = app.get_webview_window("main") {
        let script = format!(
            "window.dispatchEvent(new CustomEvent('amdl-dropped-files', {{ detail: {json} }}));"
        );
        let _ = window.eval(script);
    }
    tracing::info!(added = summary.added, skipped = summary.skipped, "imported dropped files");
}

/// True when any dropped path is a supported audio file or a directory.
pub fn has_importable_paths(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| {
        if p.is_dir() {
            true
        } else {
            is_audio_drop(p)
        }
    })
}

/// Build the tray menu (kept small and Apple Music-like).
#[cfg(target_os = "macos")]
fn build_tray_menu(app: &AppHandle, title: &str) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{MenuBuilder, MenuItem};

    let header = MenuItem::with_id(app, TRAY_TITLE_ID, title, false, None::<&str>)?;
    let open = MenuItem::with_id(app, "tray_open", "显示主窗口", true, None::<&str>)?;
    let play_pause = MenuItem::with_id(app, menu::MENU_ACTION_PLAY_PAUSE, "播放 / 暂停", true, None::<&str>)?;
    let previous = MenuItem::with_id(app, menu::MENU_ACTION_PREVIOUS, "上一首", true, None::<&str>)?;
    let next = MenuItem::with_id(app, menu::MENU_ACTION_NEXT, "下一首", true, None::<&str>)?;
    let lyrics = MenuItem::with_id(app, menu::MENU_ACTION_TOGGLE_LYRICS, "显示 / 隐藏歌词", true, None::<&str>)?;
    let open_folder = MenuItem::with_id(app, menu::MENU_ACTION_OPEN_DOWNLOADS, "打开下载文件夹", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "tray_quit", "退出 Apple Music Downloader", true, None::<&str>)?;

    let menu = MenuBuilder::new(app)
        .item(&header)
        .separator()
        .item(&open)
        .item(&play_pause)
        .item(&previous)
        .item(&next)
        .item(&lyrics)
        .separator()
        .item(&open_folder)
        .separator()
        .item(&quit)
        .build()?;
    Ok(menu)
}

/// Install the macOS menu-bar tray icon. Returns the handle so the caller can
/// `app.manage(tray)` and keep it alive until app exit.
#[cfg(target_os = "macos")]
pub fn setup_tray(app: &AppHandle) -> tauri::Result<tauri::tray::TrayIcon<tauri::Wry>> {
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let menu = build_tray_menu(app, "Apple Music Downloader")?;
    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon_templated(tauri::image::Image::new(
            include_bytes!("../icons/tray-template.rgba"),
            36,
            36,
        ))
        .tooltip("Apple Music Downloader")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            match event.id().0.as_str() {
                "tray_open" => {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
                "tray_quit" => {
                    app.exit(0);
                }
                other => {
                    menu::dispatch_action(app, other);
                }
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(window) = app.get_webview_window("main") {
                    if window.is_visible().unwrap_or(false) {
                        let _ = window.hide();
                    } else {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
            }
        })
        .build(app)?;
    Ok(tray)
}

#[cfg(not(target_os = "macos"))]
pub fn setup_tray(_app: &AppHandle) -> tauri::Result<()> {
    Ok(())
}

/// Disable AppKit rubber-band scrolling on the WKWebView's backing NSScrollView.
///
/// macOS wraps the whole webview document in an NSScrollView whose elasticity
/// defaults to `.automatic`. Even on a page with nothing to scroll, a trackpad
/// gesture still bounces the entire window content, which makes the desktop
/// app feel like a web page. Turning elasticity off at the AppKit boundary
/// removes that whole-window bounce while leaving DOM scroll containers and
/// their custom scrollbars fully functional.
#[cfg(target_os = "macos")]
pub fn disable_window_scroll_elasticity(window: &tauri::WebviewWindow) {
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{NSScrollElasticity, NSScrollView, NSView, NSWindow};

    fn apply_to_subviews(view: &NSView, depth: usize) {
        if depth > 16 {
            return;
        }
        for child in view.subviews().iter() {
            let child: &NSView = &child;
            // NSView is an Objective-C object; reinterpret it as AnyObject so
            // `downcast_ref` can check its dynamic class safely.
            let obj: &AnyObject = unsafe { &*(child as *const NSView as *const AnyObject) };
            if let Some(scroll) = obj.downcast_ref::<NSScrollView>() {
                scroll.setVerticalScrollElasticity(NSScrollElasticity::None);
                scroll.setHorizontalScrollElasticity(NSScrollElasticity::None);
            }
            apply_to_subviews(child, depth + 1);
        }
    }

    let Ok(ptr) = window.ns_window() else {
        return;
    };
    let ns_window: &NSWindow = unsafe { &*(ptr as *const NSWindow) };
    if let Some(content) = ns_window.contentView() {
        apply_to_subviews(&content, 0);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn disable_window_scroll_elasticity(_window: &tauri::WebviewWindow) {}

/// Refresh the tray's "Now Playing" label; only rebuilds the menu when it
/// actually changes so playback progress updates stay cheap.
pub fn refresh_tray_title(app: &AppHandle, title: &str, artist: &str, playing: bool) {
    #[cfg(target_os = "macos")]
    {
        let label = if title.is_empty() {
            "Apple Music Downloader".to_string()
        } else {
            let prefix = if playing { "▶ " } else { "❚❚ " };
            let short: String = title.chars().take(26).collect();
            if artist.is_empty() {
                format!("{prefix}{short}")
            } else {
                let artist: String = artist.chars().take(14).collect();
                format!("{prefix}{short} — {artist}")
            }
        };
        {
            let Ok(mut last) = LAST_TRAY_TITLE.lock() else { return };
            if *last == label {
                return;
            }
            *last = label.clone();
        }
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
            if let Ok(menu) = build_tray_menu(app, &label) {
                let _ = tray.set_menu(Some(menu));
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, title, artist, playing);
}

/// Push metadata to macOS Now Playing (Control Center / Lock Screen) and
/// register system media key handlers once per launch.
#[cfg(target_os = "macos")]
pub fn update_media_state(
    app: &AppHandle,
    title: String,
    artist: String,
    album: String,
    duration: f64,
    elapsed: f64,
    playing: bool,
) {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSDictionary, NSNumber, NSString};
    use objc2_media_player::{
        MPMediaItemPropertyAlbumTitle, MPMediaItemPropertyArtist, MPMediaItemPropertyPlaybackDuration,
        MPMediaItemPropertyTitle, MPNowPlayingInfoCenter, MPNowPlayingInfoPropertyElapsedPlaybackTime,
        MPNowPlayingInfoPropertyPlaybackRate, MPNowPlayingPlaybackState, MPRemoteCommand,
        MPRemoteCommandCenter, MPRemoteCommandEvent, MPRemoteCommandHandlerStatus,
    };

    refresh_tray_title(app, &title, &artist, playing);

    unsafe {
        let center = MPNowPlayingInfoCenter::defaultCenter();
        if title.is_empty() {
            center.setNowPlayingInfo(None);
            center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
            return;
        }
        let title_ns = NSString::from_str(&title);
        let artist_ns = NSString::from_str(&artist);
        let album_ns = NSString::from_str(&album);
        let duration_ns = NSNumber::new_f64(duration.max(0.0));
        let elapsed_ns = NSNumber::new_f64(elapsed.max(0.0));
        let rate_ns = NSNumber::new_f64(if playing { 1.0 } else { 0.0 });
        let keys: [&NSString; 6] = [
            MPMediaItemPropertyTitle,
            MPMediaItemPropertyArtist,
            MPMediaItemPropertyAlbumTitle,
            MPMediaItemPropertyPlaybackDuration,
            MPNowPlayingInfoPropertyElapsedPlaybackTime,
            MPNowPlayingInfoPropertyPlaybackRate,
        ];
        let values: [&AnyObject; 6] = [
            &title_ns,
            &artist_ns,
            &album_ns,
            &duration_ns,
            &elapsed_ns,
            &rate_ns,
        ];
        let info: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::from_slices(&keys, &values);
        center.setNowPlayingInfo(Some(&info));
        center.setPlaybackState(if playing {
            MPNowPlayingPlaybackState::Playing
        } else {
            MPNowPlayingPlaybackState::Paused
        });
    }

    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        let command_center = unsafe { MPRemoteCommandCenter::sharedCommandCenter() };
        let bind = |command: Retained<MPRemoteCommand>, action: &'static str| {
            let app = app.clone();
            let block = RcBlock::new(move |_event: NonNull<MPRemoteCommandEvent>| {
                menu::dispatch_action(&app, action);
                MPRemoteCommandHandlerStatus::Success
            });
            unsafe {
                let _ = command.addTargetWithHandler(&block);
                command.setEnabled(true);
            }
            // Keep the Objective-C block alive for the lifetime of the process.
            std::mem::forget(block);
        };
        unsafe {
            bind(command_center.togglePlayPauseCommand(), menu::MENU_ACTION_PLAY_PAUSE);
            bind(command_center.playCommand(), menu::MENU_ACTION_PLAY_PAUSE);
            bind(command_center.pauseCommand(), menu::MENU_ACTION_PLAY_PAUSE);
            bind(command_center.previousTrackCommand(), menu::MENU_ACTION_PREVIOUS);
            bind(command_center.nextTrackCommand(), menu::MENU_ACTION_NEXT);
            bind(command_center.seekForwardCommand(), menu::MENU_ACTION_SEEK_FORWARD);
            bind(command_center.seekBackwardCommand(), menu::MENU_ACTION_SEEK_BACKWARD);
        }
    });
}

#[cfg(not(target_os = "macos"))]
pub fn update_media_state(
    app: &AppHandle,
    title: String,
    artist: String,
    _album: String,
    _duration: f64,
    _elapsed: f64,
    playing: bool,
) {
    refresh_tray_title(app, &title, &artist, playing);
}

/// Tauri command invoked from the webview when track/playback state changes.
#[tauri::command]
pub fn update_now_playing(
    app: AppHandle,
    title: String,
    artist: String,
    album: String,
    duration: f64,
    elapsed: f64,
    playing: bool,
) {
    // AppKit menu / MediaPlayer calls must happen on the main thread.
    #[cfg(target_os = "macos")]
    {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            update_media_state(&handle, title, artist, album, duration, elapsed, playing);
        });
    }
    #[cfg(not(target_os = "macos"))]
    update_media_state(&app, title, artist, album, duration, elapsed, playing);
}

/// Check whether `path` looks like an audio file (used by tests).
pub fn is_audio_drop(path: &Path) -> bool {
    amdl_core::local_library::is_audio_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_filter_accepts_audio_and_directories() {
        let dir = std::env::temp_dir().join("amdl-drop-filter-test");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(has_importable_paths(&[PathBuf::from("/tmp/foo.m4a")]));
        assert!(has_importable_paths(std::slice::from_ref(&dir)));
        std::fs::remove_dir(&dir).unwrap();
        assert!(is_audio_drop(Path::new("/tmp/A.flac")));
        assert!(!has_importable_paths(&[PathBuf::from("/tmp/notes.txt")]));
        assert!(!has_importable_paths(&[]));
    }
}
