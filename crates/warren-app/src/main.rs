//! Warren's tray app.
//!
//! A flyout next to the tray lists the projects. Clicking one switches to
//! it: Warren leaves the current project, opens the new one on its own
//! desktop and shows every step as it happens.

// No console window behind the tray app.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod ai;
#[cfg(windows)]
mod also_here;
#[cfg(windows)]
mod app;
#[cfg(windows)]
mod editor;
#[cfg(windows)]
mod flyout;
#[cfg(windows)]
mod health;
#[cfg(windows)]
mod hotkey;
#[cfg(windows)]
mod icons;
#[cfg(windows)]
mod programs;
#[cfg(windows)]
mod system;
#[cfg(windows)]
mod theme;
#[cfg(windows)]
mod time;
#[cfg(windows)]
mod tray;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    if std::env::args().any(|arg| arg == "--mcp") {
        return mcp();
    }
    match app::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            system::show_error(&format!("{err:#}"));
            std::process::ExitCode::FAILURE
        }
    }
}

/// Serves MCP on stdin/stdout for an AI assistant, without the tray.
#[cfg(windows)]
fn mcp() -> std::process::ExitCode {
    let store = warren_store::Store::default_locations();
    let input = std::io::stdin().lock();
    match warren_mcp::serve(&store, input, std::io::stdout().lock()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("The Warren tray app runs on Windows only. Try the `warren` command line.");
    std::process::ExitCode::FAILURE
}
