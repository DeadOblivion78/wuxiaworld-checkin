// The only command a web page can call: the Wuxiaworld pages in the reader and
// sign-in windows report back with it (capabilities/wuxiaworld.json). The
// app's own windows aren't web pages (src/ui.rs).
const COMMANDS: &[&str] = &["automation_report"];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("failed to run tauri-build");
}
