fn main() {
    // App commands get generated ACL permissions (allow-<command>) so the
    // loopback-served frontend (a "remote" origin from Tauri's point of view)
    // can call them once the capability lists the matching remote URL.
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(
            tauri_build::AppManifest::new().commands(&[
                "pick_cookies_file",
                "pick_wvd_file",
                "pick_output_dir",
                "pick_save_path",
                "apple_login",
                "apple_logout",
                "open_output_folder",
                "reveal_path",
                "pick_import_file",
                "pick_audio_files",
                "save_text_file",
                "set_menu_locale",
                "set_menu_state",
            ]),
        ),
    )
    .expect("failed to run tauri-build");
}
