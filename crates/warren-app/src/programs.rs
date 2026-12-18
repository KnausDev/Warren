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

/// What people call a program: its Start menu name when a shortcut starts
/// it (by full path, or by file name for `charmap` or `notepad.exe`),
/// else a cleaned-up file name.
pub fn name_of(program: &str) -> String {
    let store_app = warren_platform_windows::parse::store_app_id(program);
    let file = program
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program);
    let stem = file
        .strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(file);
    let exe = format!("{stem}.exe");
    if let Some(apps) = installed() {
        let file_of = |path: &str| {
            path.rsplit(['/', '\\'])
                .next()
                .unwrap_or(path)
                .to_ascii_lowercase()
        };
        // A shortcut with arguments (a web app in a browser, say) is not
        // the program itself.
        let by_path = apps
            .iter()
            .find(|a| a.program.eq_ignore_ascii_case(program));
        let by_file = || {
            apps.iter()
                .filter(|a| file_of(&a.program) == exe.to_ascii_lowercase())
                .min_by_key(|a| !a.arguments.trim().is_empty())
        };
        if let Some(app) = by_path.or_else(|| store_app.is_none().then(by_file).flatten()) {
            return app.name.clone();
        }
    }
    match store_app {
        Some(id) => warren_platform_windows::parse::store_app_name(id),
        None => crate::flyout::friendly_name(stem),
    }
}
