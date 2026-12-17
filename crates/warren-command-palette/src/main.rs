//! The Command Palette extension: Warren's projects in the palette and in
//! its Dock. The tray app does the work; this only talks to it.
//! Windows starts this program when Command Palette asks for it.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod bindings;
#[cfg(windows)]
mod item;
#[cfg(windows)]
mod page;
#[cfg(windows)]
mod parts;
#[cfg(windows)]
mod provider;
#[cfg(windows)]
mod server;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    // Windows adds this. Without it somebody opened the file by hand, and
    // nobody would ever tell us to end.
    if !std::env::args().any(|arg| arg == "-Embedding") {
        return std::process::ExitCode::FAILURE;
    }
    match server::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

#[cfg(not(windows))]
fn main() {}
