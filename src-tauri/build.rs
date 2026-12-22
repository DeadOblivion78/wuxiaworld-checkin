// Every app command is listed so each gets an ACL permission. The popup's
// capability grants the UI commands; the Wuxiaworld pages in the reader and
// sign-in windows get only `automation_report` (capabilities/wuxiaworld.json).
const COMMANDS: &[&str] = &[
    "automation_report",
    "full_scan_stories",
    "deep_scan_stories",
    "set_story_scan",
    "set_story_favorite",
    "test_direct",
    "get_state",
    "ui_alive",
    "ui_drawn",
    "save_settings",
    "add_story",
    "set_story_start",
    "remove_story",
    "set_story_enabled",
    "set_story_fill_gaps",
    "replace_story",
    "move_story",
    "run_now",
    "refresh_stories",
    "open_story",
    "clear_halt",
    "sign_in",
    "sign_out",
    "save_credentials",
    "clear_credentials",
    "import_bookmarks",
    "hide_popup",
    "app_seen",
    "overlay_action",
    "story_covers",
    "chapter_map",
    "check_updates",
    "install_update",
    "quit",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("failed to run tauri-build");
}
