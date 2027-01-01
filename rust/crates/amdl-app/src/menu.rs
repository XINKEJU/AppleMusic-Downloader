//! Native macOS menu bar: localized labels, action IDs, event dispatch and
//! enabled state for playback items.
//!
//! Actions created here are mirrored by `src/frontend/app/desktop.ts`
//! (`MENU_ACTIONS`). Keeping the ID constants and the `ACTION_BY_ID` table in
//! one place prevents silent typos between Rust and the webview bridge.

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Mutex;

use tauri::menu::{Menu, MenuBuilder, MenuItem, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Manager, Wry};

pub const MENU_ACTION_OPEN_DOWNLOADS: &str = "open_downloads";
pub const MENU_ACTION_IMPORT_SONGS: &str = "import_songs";
pub const MENU_ACTION_EXPORT_SONGS: &str = "export_songs";
pub const MENU_ACTION_LOCAL_MUSIC: &str = "local_music";
pub const MENU_ACTION_LIBRARY: &str = "library";
pub const MENU_ACTION_QUEUE: &str = "queue";
pub const MENU_ACTION_SETTINGS: &str = "settings";
pub const MENU_ACTION_PLAY_PAUSE: &str = "play_pause";
pub const MENU_ACTION_PREVIOUS: &str = "previous";
pub const MENU_ACTION_NEXT: &str = "next";
pub const MENU_ACTION_TOGGLE_LYRICS: &str = "toggle_lyrics";
pub const MENU_ACTION_TOGGLE_THEME: &str = "toggle_theme";
pub const MENU_ACTION_INSTALL_GUIDE: &str = "install_guide";
pub const MENU_ACTION_SEEK_FORWARD: &str = "seek_forward";
pub const MENU_ACTION_SEEK_BACKWARD: &str = "seek_backward";

/// Every action the frontend bridge handles (used by contract tests).
pub const MENU_ACTIONS: &[&str] = &[
    MENU_ACTION_OPEN_DOWNLOADS,
    MENU_ACTION_IMPORT_SONGS,
    MENU_ACTION_EXPORT_SONGS,
    MENU_ACTION_LOCAL_MUSIC,
    MENU_ACTION_LIBRARY,
    MENU_ACTION_QUEUE,
    MENU_ACTION_SETTINGS,
    MENU_ACTION_PLAY_PAUSE,
    MENU_ACTION_PREVIOUS,
    MENU_ACTION_NEXT,
    MENU_ACTION_TOGGLE_LYRICS,
    MENU_ACTION_TOGGLE_THEME,
    MENU_ACTION_INSTALL_GUIDE,
    MENU_ACTION_SEEK_FORWARD,
    MENU_ACTION_SEEK_BACKWARD,
];

/// Distinct IDs when an action is present in two different submenus.
const MENU_ID_SETTINGS_APP: &str = "settings_app";
const MENU_ID_SETTINGS_VIEW: &str = "settings_view";

const ACTION_BY_ID: &[(&str, &str)] = &[
    (MENU_ID_SETTINGS_APP, MENU_ACTION_SETTINGS),
    (MENU_ID_SETTINGS_VIEW, MENU_ACTION_SETTINGS),
    (MENU_ACTION_IMPORT_SONGS, MENU_ACTION_IMPORT_SONGS),
    (MENU_ACTION_EXPORT_SONGS, MENU_ACTION_EXPORT_SONGS),
    (MENU_ACTION_OPEN_DOWNLOADS, MENU_ACTION_OPEN_DOWNLOADS),
    (MENU_ACTION_LOCAL_MUSIC, MENU_ACTION_LOCAL_MUSIC),
    (MENU_ACTION_LIBRARY, MENU_ACTION_LIBRARY),
    (MENU_ACTION_QUEUE, MENU_ACTION_QUEUE),
    (MENU_ACTION_PLAY_PAUSE, MENU_ACTION_PLAY_PAUSE),
    (MENU_ACTION_PREVIOUS, MENU_ACTION_PREVIOUS),
    (MENU_ACTION_NEXT, MENU_ACTION_NEXT),
    (MENU_ACTION_TOGGLE_LYRICS, MENU_ACTION_TOGGLE_LYRICS),
    (MENU_ACTION_TOGGLE_THEME, MENU_ACTION_TOGGLE_THEME),
    (MENU_ACTION_INSTALL_GUIDE, MENU_ACTION_INSTALL_GUIDE),
    (MENU_ACTION_SEEK_FORWARD, MENU_ACTION_SEEK_FORWARD),
    (MENU_ACTION_SEEK_BACKWARD, MENU_ACTION_SEEK_BACKWARD),
];

/// Normalize a UI locale to the two menu languages ("zh" / "en").
pub fn menu_locale_for_language(language: &str) -> &'static str {
    if language.trim().to_ascii_lowercase().starts_with("zh") {
        "zh"
    } else {
        "en"
    }
}

pub fn menu_action(id: &str) -> Option<&'static str> {
    ACTION_BY_ID
        .iter()
        .find(|(menu_id, _)| *menu_id == id)
        .map(|(_, action)| *action)
}

/// All menu labels, including explicit Chinese titles for predefined AppKit
/// items. Without an explicit `text`, macOS renders those items in the system
/// language (usually English on an English-language macOS), leaving a mixed
/// Chinese/English menu bar.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MenuLabels {
    settings_item: &'static str,
    file: &'static str,
    import_songs: &'static str,
    export_songs: &'static str,
    local_music: &'static str,
    open_downloads: &'static str,
    edit: &'static str,
    view: &'static str,
    library: &'static str,
    queue: &'static str,
    settings: &'static str,
    toggle_theme: &'static str,
    playback: &'static str,
    play_pause: &'static str,
    previous: &'static str,
    next: &'static str,
    toggle_lyrics: &'static str,
    window: &'static str,
    help: &'static str,
    install_guide: &'static str,
    about: &'static str,
    services: &'static str,
    hide: &'static str,
    hide_others: &'static str,
    show_all: &'static str,
    quit: &'static str,
    undo: &'static str,
    redo: &'static str,
    cut: &'static str,
    copy: &'static str,
    paste: &'static str,
    select_all: &'static str,
    fullscreen: &'static str,
    minimize: &'static str,
    maximize: &'static str,
    close_window: &'static str,
    bring_all_to_front: &'static str,
}

fn menu_labels(locale: &str) -> MenuLabels {
    if menu_locale_for_language(locale) == "zh" {
        MenuLabels {
            settings_item: "设置…",
            file: "文件",
            import_songs: "导入歌曲…",
            export_songs: "导出歌曲…",
            local_music: "本地音乐",
            open_downloads: "打开下载文件夹",
            edit: "编辑",
            view: "显示",
            library: "资料库",
            queue: "下载队列",
            settings: "设置",
            toggle_theme: "切换浅色 / 深色外观",
            playback: "播放",
            play_pause: "播放 / 暂停",
            previous: "上一首",
            next: "下一首",
            toggle_lyrics: "显示 / 隐藏歌词",
            window: "窗口",
            help: "帮助",
            install_guide: "安装依赖",
            about: "关于 Apple Music Downloader",
            services: "服务",
            hide: "隐藏 Apple Music Downloader",
            hide_others: "隐藏其他窗口",
            show_all: "全部显示",
            quit: "退出 Apple Music Downloader",
            undo: "撤销",
            redo: "重做",
            cut: "剪切",
            copy: "拷贝",
            paste: "粘贴",
            select_all: "全选",
            fullscreen: "进入全屏",
            minimize: "最小化",
            maximize: "缩放",
            close_window: "关闭窗口",
            bring_all_to_front: "全部置于前端",
        }
    } else {
        MenuLabels {
            settings_item: "Settings…",
            file: "File",
            import_songs: "Import Songs…",
            export_songs: "Export Songs…",
            local_music: "Local Music",
            open_downloads: "Open Downloads Folder",
            edit: "Edit",
            view: "View",
            library: "Library",
            queue: "Download Queue",
            settings: "Settings",
            toggle_theme: "Toggle Light / Dark Appearance",
            playback: "Playback",
            play_pause: "Play / Pause",
            previous: "Previous",
            next: "Next",
            toggle_lyrics: "Show / Hide Lyrics",
            window: "Window",
            help: "Help",
            install_guide: "Dependency Install Guide",
            about: "About Apple Music Downloader",
            services: "Services",
            hide: "Hide Apple Music Downloader",
            hide_others: "Hide Others",
            show_all: "Show All",
            quit: "Quit Apple Music Downloader",
            undo: "Undo",
            redo: "Redo",
            cut: "Cut",
            copy: "Copy",
            paste: "Paste",
            select_all: "Select All",
            fullscreen: "Enter Full Screen",
            minimize: "Minimize",
            maximize: "Zoom",
            close_window: "Close Window",
            bring_all_to_front: "Bring All to Front",
        }
    }
}

/// Packed `(state_bits << 1) | locale_bit`; avoids a mutex on every menu tick.
/// `0` = zh / no track / no lyrics.
static MENU_CONFIG: AtomicU16 = AtomicU16::new(0);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MenuState {
    has_track: bool,
    has_lyrics: bool,
}

fn unpack(bits: u16) -> (&'static str, MenuState) {
    let locale = if bits & 1 == 0 { "zh" } else { "en" };
    let state = MenuState {
        has_track: bits & 2 != 0,
        has_lyrics: bits & 4 != 0,
    };
    (locale, state)
}

fn pack(locale: &str, state: MenuState) -> u16 {
    let locale_bit = u16::from(menu_locale_for_language(locale) == "en");
    let state_bits = u16::from(state.has_track) + u16::from(state.has_lyrics) * 2;
    (state_bits << 1) | locale_bit
}

/// Actions received before the webview finished loading are replayed on the
/// next menu sync so menu clicks are never silently lost at launch.
static PENDING_ACTIONS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn eval_action(app: &AppHandle, action: &str) -> bool {
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    let Ok(detail) = serde_json::to_string(action) else {
        return false;
    };
    let script = format!(
        "window.dispatchEvent(new CustomEvent('amdl-menu', {{ detail: {detail} }}));"
    );
    if let Err(err) = window.eval(script) {
        tracing::warn!(error = %err, action, "failed to dispatch native menu action");
        return false;
    }
    true
}

fn flush_pending(app: &AppHandle) {
    let Ok(mut pending) = PENDING_ACTIONS.lock() else {
        return;
    };
    let mut failed = Vec::new();
    for action in pending.drain(..) {
        if !eval_action(app, &action) {
            failed.push(action);
        }
    }
    pending.extend(failed);
}

/// Dispatch a known action to the webview, queueing it if the page has not
/// loaded yet. Used by both the native menu bar and the tray / media keys.
pub fn dispatch_action(app: &AppHandle, action: &str) {
    if !eval_action(app, action) {
        if let Ok(mut pending) = PENDING_ACTIONS.lock() {
            if !pending.iter().any(|x| x == action) {
                pending.push(action.to_owned());
            }
        }
    }
}

pub fn dispatch_menu_event(app: &AppHandle, event: tauri::menu::MenuEvent) {
    if let Some(action) = menu_action(event.id().0.as_str()) {
        dispatch_action(app, action);
    }
}

fn rebuild(app: &AppHandle, locale: &str, state: MenuState) -> tauri::Result<()> {
    let menu = build_app_menu(app, locale, state)?;
    app.set_menu(menu)?;
    flush_pending(app);
    Ok(())
}

pub(crate) fn build_app_menu(
    app: &AppHandle,
    locale: &str,
    state: MenuState,
) -> tauri::Result<Menu<Wry>> {
    let l = menu_labels(locale);

    let settings_item =
        MenuItem::with_id(app, MENU_ID_SETTINGS_APP, l.settings_item, true, Some("CmdOrCtrl+,"))?;
    let about = PredefinedMenuItem::about(app, Some(l.about), None)?;
    let services = PredefinedMenuItem::services(app, Some(l.services))?;
    let hide = PredefinedMenuItem::hide(app, Some(l.hide))?;
    let hide_others = PredefinedMenuItem::hide_others(app, Some(l.hide_others))?;
    let show_all = PredefinedMenuItem::show_all(app, Some(l.show_all))?;
    let quit = PredefinedMenuItem::quit(app, Some(l.quit))?;
    let app_menu = SubmenuBuilder::new(app, "Apple Music Downloader")
        .item(&about)
        .separator()
        .item(&settings_item)
        .separator()
        .item(&services)
        .separator()
        .item(&hide)
        .item(&hide_others)
        .item(&show_all)
        .separator()
        .item(&quit)
        .build()?;

    let import_songs = MenuItem::with_id(
        app,
        MENU_ACTION_IMPORT_SONGS,
        l.import_songs,
        true,
        Some("CmdOrCtrl+Shift+I"),
    )?;
    let export_songs = MenuItem::with_id(
        app,
        MENU_ACTION_EXPORT_SONGS,
        l.export_songs,
        true,
        Some("CmdOrCtrl+Shift+E"),
    )?;
    let open_downloads = MenuItem::with_id(
        app,
        MENU_ACTION_OPEN_DOWNLOADS,
        l.open_downloads,
        true,
        Some("CmdOrCtrl+Shift+O"),
    )?;
    let file_menu = SubmenuBuilder::new(app, l.file)
        .item(&import_songs)
        .item(&export_songs)
        .separator()
        .item(&open_downloads)
        .build()?;

    // Native Edit items are required for Cmd+C / Cmd+V / Cmd+A to work inside
    // the WKWebView text fields on macOS.
    let undo = PredefinedMenuItem::undo(app, Some(l.undo))?;
    let redo = PredefinedMenuItem::redo(app, Some(l.redo))?;
    let cut = PredefinedMenuItem::cut(app, Some(l.cut))?;
    let copy = PredefinedMenuItem::copy(app, Some(l.copy))?;
    let paste = PredefinedMenuItem::paste(app, Some(l.paste))?;
    let select_all = PredefinedMenuItem::select_all(app, Some(l.select_all))?;
    let edit_menu = SubmenuBuilder::new(app, l.edit)
        .item(&undo)
        .item(&redo)
        .separator()
        .item(&cut)
        .item(&copy)
        .item(&paste)
        .item(&select_all)
        .build()?;

    let local_music_item = MenuItem::with_id(
        app,
        MENU_ACTION_LOCAL_MUSIC,
        l.local_music,
        true,
        Some("CmdOrCtrl+1"),
    )?;
    let library_item = MenuItem::with_id(
        app,
        MENU_ACTION_LIBRARY,
        l.library,
        true,
        Some("CmdOrCtrl+2"),
    )?;
    let queue_item = MenuItem::with_id(app, MENU_ACTION_QUEUE, l.queue, true, Some("CmdOrCtrl+3"))?;
    let settings_view_item = MenuItem::with_id(
        app,
        MENU_ID_SETTINGS_VIEW,
        l.settings,
        true,
        Some("CmdOrCtrl+4"),
    )?;
    let toggle_theme_item = MenuItem::with_id(
        app,
        MENU_ACTION_TOGGLE_THEME,
        l.toggle_theme,
        true,
        Some("CmdOrCtrl+Shift+T"),
    )?;
    let fullscreen = PredefinedMenuItem::fullscreen(app, Some(l.fullscreen))?;
    let view_menu = SubmenuBuilder::new(app, l.view)
        .item(&local_music_item)
        .item(&library_item)
        .item(&queue_item)
        .item(&settings_view_item)
        .separator()
        .item(&toggle_theme_item)
        .separator()
        .item(&fullscreen)
        .build()?;

    let play_pause = MenuItem::with_id(
        app,
        MENU_ACTION_PLAY_PAUSE,
        l.play_pause,
        state.has_track,
        Some("CmdOrCtrl+Shift+P"),
    )?;
    // Cmd+Left/Right are reserved by macOS for moving the caret inside text
    // fields, so playback navigation uses Option+Cmd+Arrow instead.
    let previous = MenuItem::with_id(
        app,
        MENU_ACTION_PREVIOUS,
        l.previous,
        state.has_track,
        Some("CmdOrCtrl+Alt+Left"),
    )?;
    let next = MenuItem::with_id(
        app,
        MENU_ACTION_NEXT,
        l.next,
        state.has_track,
        Some("CmdOrCtrl+Alt+Right"),
    )?;
    let toggle_lyrics = MenuItem::with_id(
        app,
        MENU_ACTION_TOGGLE_LYRICS,
        l.toggle_lyrics,
        state.has_lyrics,
        Some("CmdOrCtrl+Shift+L"),
    )?;
    let playback_menu = SubmenuBuilder::new(app, l.playback)
        .item(&play_pause)
        .separator()
        .item(&previous)
        .item(&next)
        .separator()
        .item(&toggle_lyrics)
        .build()?;

    let minimize = PredefinedMenuItem::minimize(app, Some(l.minimize))?;
    let maximize = PredefinedMenuItem::maximize(app, Some(l.maximize))?;
    let close_window = PredefinedMenuItem::close_window(app, Some(l.close_window))?;
    let bring_all_to_front = PredefinedMenuItem::bring_all_to_front(app, Some(l.bring_all_to_front))?;
    let window_menu = SubmenuBuilder::new(app, l.window)
        .item(&minimize)
        .item(&maximize)
        .separator()
        .item(&close_window)
        .separator()
        .item(&bring_all_to_front)
        .build()?;

    let install_guide =
        MenuItem::with_id(app, MENU_ACTION_INSTALL_GUIDE, l.install_guide, true, None::<&str>)?;
    let help_menu = SubmenuBuilder::new(app, l.help).item(&install_guide).build()?;

    MenuBuilder::new(app)
        .items(&[
            &app_menu,
            &file_menu,
            &edit_menu,
            &view_menu,
            &playback_menu,
            &window_menu,
            &help_menu,
        ])
        .build()
}

/// Seed the menu config before the webview is created.
pub fn initialise(locale: &str) {
    MENU_CONFIG.store(pack(locale, MenuState::default()), Ordering::SeqCst);
}

/// Rebuild the native menu bar with labels for `locale` ("zh" or "en").
/// No-op when locale and playback state have not changed.
#[tauri::command]
pub fn set_menu_locale(app: AppHandle, locale: String) -> Result<(), String> {
    let current = MENU_CONFIG.load(Ordering::SeqCst);
    let (_, state) = unpack(current);
    let next = pack(&locale, state);
    if next == current {
        flush_pending(&app);
        return Ok(());
    }
    MENU_CONFIG.store(next, Ordering::SeqCst);
    rebuild(&app, menu_locale_for_language(&locale), state).map_err(|e| e.to_string())
}

/// Enable/disable playback menu items to match the current player state.
#[tauri::command]
pub fn set_menu_state(app: AppHandle, has_track: bool, has_lyrics: bool) -> Result<(), String> {
    let current = MENU_CONFIG.load(Ordering::SeqCst);
    let (locale, old_state) = unpack(current);
    let next_state = MenuState { has_track, has_lyrics };
    if next_state == old_state {
        return Ok(());
    }
    let next = pack(locale, next_state);
    MENU_CONFIG.store(next, Ordering::SeqCst);
    rebuild(&app, locale, next_state).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_labels_are_localized_and_actions_are_mapped() {
        let zh = menu_labels("zh-CN");
        let en = menu_labels("en-US");
        assert_eq!(zh.open_downloads, "打开下载文件夹");
        assert_eq!(en.open_downloads, "Open Downloads Folder");
        assert_eq!(menu_locale_for_language("zh-CN"), "zh");
        assert_eq!(menu_locale_for_language("en-US"), "en");
        assert_eq!(
            menu_action(MENU_ACTION_OPEN_DOWNLOADS),
            Some(MENU_ACTION_OPEN_DOWNLOADS)
        );
        assert_eq!(menu_action(MENU_ACTION_IMPORT_SONGS), Some(MENU_ACTION_IMPORT_SONGS));
        assert_eq!(menu_action(MENU_ID_SETTINGS_VIEW), Some(MENU_ACTION_SETTINGS));
        assert_eq!(menu_action("not_a_menu_action"), None);
    }

    #[test]
    fn every_registered_menu_id_maps_to_a_declared_action() {
        assert_eq!(ACTION_BY_ID.len(), 16);
        for (id, action) in ACTION_BY_ID {
            assert_eq!(menu_action(id), Some(*action), "id {id}");
            assert!(MENU_ACTIONS.contains(action), "missing frontend action {action}");
        }
        // All actions are reachable from at least one menu ID.
        for action in MENU_ACTIONS {
            assert!(
                ACTION_BY_ID.iter().any(|(_, a)| a == action),
                "unreachable action {action}"
            );
        }
    }

    #[test]
    fn predefined_menu_items_have_chinese_labels() {
        let zh = menu_labels("zh-CN");
        let en = menu_labels("en-US");
        for label in [
            zh.about,
            zh.services,
            zh.hide,
            zh.hide_others,
            zh.show_all,
            zh.quit,
            zh.undo,
            zh.redo,
            zh.cut,
            zh.copy,
            zh.paste,
            zh.select_all,
            zh.fullscreen,
            zh.minimize,
            zh.maximize,
            zh.close_window,
            zh.bring_all_to_front,
        ] {
            assert!(label.chars().any(|c| c as u32 > 0x2e80), "expected Chinese label: {label}");
        }
        assert_eq!(zh.minimize, "最小化");
        assert_eq!(zh.quit, "退出 Apple Music Downloader");
        assert_eq!(en.minimize, "Minimize");
    }

    #[test]
    fn menu_config_packs_locale_and_playback_state() {
        assert_eq!(unpack(pack("zh-CN", MenuState::default())).0, "zh");
        assert_eq!(unpack(pack("en-US", MenuState::default())).0, "en");
        let state = MenuState { has_track: true, has_lyrics: true };
        assert_eq!(unpack(pack("en", state)), ("en", state));
    }
}
