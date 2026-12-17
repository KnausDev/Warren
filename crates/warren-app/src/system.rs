//! What the app needs from Windows besides drawing: one running copy,
//! placing the flyout next to the tray, and error boxes.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::thread;

use anyhow::Context;
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, POINT, WAIT_OBJECT_0,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, MB_ICONERROR, MB_OK, MessageBoxW,
};
use windows::core::{HSTRING, w};

pub fn show_error(message: &str) {
    // SAFETY: both strings live until the call returns.
    unsafe {
        MessageBoxW(
            HWND::default(),
            &HSTRING::from(message),
            w!("Warren"),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// One running copy per user. Starting a second one shows the first.
pub struct Instance(OwnedHandle);

impl Instance {
    pub fn acquire() -> anyhow::Result<Option<Self>> {
        // A debug build can run next to the copy in daily use.
        let name = if cfg!(debug_assertions) {
            w!(r"Local\Warren.App.Debug")
        } else {
            w!(r"Local\Warren.App")
        };
        // SAFETY: the handle is fresh, so `OwnedHandle` is its only owner. The
        // last error is read right after the call that sets it.
        let (event, exists) = unsafe {
            let raw =
                CreateEventW(None, false, false, name).context("can't check for a running copy")?;
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            (OwnedHandle::from_raw_handle(raw.0), exists)
        };
        if !exists {
            return Ok(Some(Self(event)));
        }
        // SAFETY: no pointers; lets the running copy come to the front.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        // SAFETY: `event` is an open event handle.
        unsafe { SetEvent(HANDLE(event.as_raw_handle())) }
            .context("can't show the running copy")?;
        Ok(None)
    }

    /// Calls `show` each time somebody starts the app again.
    pub fn on_second_start(self, show: impl Fn() + Send + 'static) {
        thread::spawn(move || {
            let instance = self;
            // SAFETY: the thread owns the handle for as long as it waits.
            while unsafe { WaitForSingleObject(HANDLE(instance.0.as_raw_handle()), INFINITE) }
                == WAIT_OBJECT_0
            {
                show();
            }
        });
    }
}

/// Top left corner, in physical pixels, for a window of `size` (unscaled)
/// in the bottom right corner of the work area, next to the tray.
pub fn next_to_tray(size: (f32, f32), margin: f32) -> Option<(i32, i32)> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut same) = (0, 0);
    // SAFETY: all pointers are to locals that outlive the calls.
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).ok().ok()?;
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same).ok()?;
    }
    let scaled = |length: f32| (length * dpi as f32 / 96.0).round() as i32;
    let free = info.rcWork;
    let (width, height, margin) = (scaled(size.0), scaled(size.1), scaled(margin));
    Some((
        (free.right - margin - width).max(free.left),
        (free.bottom - margin - height).max(free.top),
    ))
}
