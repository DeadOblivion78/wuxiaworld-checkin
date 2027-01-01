//! The app's own windows, drawn with Slint: the main window, the tray popup
//! and the tray's right-click menu. They run in a process of their own (the
//! same exe started with `--ui`), which ends when they're closed, so the app
//! in the tray stays small.

mod backdrop;
pub mod big;
pub mod covers;
mod fmt;
mod forecast;
mod idle;
mod log;
mod model;
#[cfg(target_os = "macos")]
mod dock;
pub mod pace;
mod paint;
mod place;
mod plan;
mod present;
mod run;
pub mod show;
pub mod ui;
pub mod unlock;
mod view;
mod wheel;

pub use model::Snapshot;
pub use run::run;

slint::include_modules!();
