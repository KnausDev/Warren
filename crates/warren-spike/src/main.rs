//! Feasibility check for the Windows parts Warren depends on.
//!
//! Run on the Windows PC that Warren is meant for:
//!
//! ```text
//! cargo run -p warren-spike
//! ```
//!
//! It creates a temporary virtual desktop, moves windows of other programs
//! there and back, opens a browser window, closes a window it started, and
//! removes the desktop again. It prints a table and writes the same table to
//! `warren-spike-report.txt`. It never ends a process: windows are closed
//! with WM_CLOSE, like clicking X, and only the Notepad window it opened.

#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    win::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("warren-spike checks Windows virtual desktops and only runs on Windows.");
    std::process::exit(1);
}
