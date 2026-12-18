//! Windows implementation of Warren's [`Platform`](warren_core::exec::Platform):
//! virtual desktops, windows and processes, listening ports, and commands
//! on this PC or on other computers over SSH.
//!
//! Parsing lives in [`parse`] and builds everywhere, so it is tested on
//! every CI runner. The rest only builds on Windows.

pub mod error;
pub mod parse;

#[cfg(windows)]
pub mod apps;
#[cfg(windows)]
mod health;
#[cfg(windows)]
pub mod icons;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod run;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod win32;

pub use error::PlatformError;
pub use parse::Health;
#[cfg(windows)]
pub use platform::WindowsPlatform;
#[cfg(windows)]
pub use win32::ShownWindow;
