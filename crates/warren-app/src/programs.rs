//! The installed programs, read once in the background: reading every Start
//! menu shortcut takes a moment.

use std::sync::{Once, OnceLock};
use std::thread;

use eframe::egui;
use warren_platform_windows::apps::{InstalledApp, installed_apps};

static APPS: OnceLock<Vec<InstalledApp>> = OnceLock::new();
static STARTED: Once = Once::new();

/// Starts reading, if nobody has yet, and repaints when done.
pub fn load(ctx: &egui::Context) {
    STARTED.call_once(|| {
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = APPS.set(installed_apps());
            ctx.request_repaint();
        });
    });
}

/// The programs, once they are read.
pub fn installed() -> Option<&'static [InstalledApp]> {
    APPS.get().map(Vec::as_slice)
}
