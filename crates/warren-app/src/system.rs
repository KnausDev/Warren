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
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, GetCursorPos, MB_ICONERROR, MB_OK, MessageBoxW,
};
use windows::core::{HSTRING, PCWSTR, w};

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

pub fn pointer() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    // SAFETY: `point` is valid for the whole call.
    unsafe { GetCursorPos(&mut point) }.ok()?;
    Some((point.x, point.y))
}

/// Top left corner, in physical pixels, for a window of `size` (unscaled):
/// centred on `around` but fully on screen, or next to the tray without
/// it. The taskbar stays free.
pub fn place(size: (f32, f32), margin: f32, around: Option<(i32, i32)>) -> Option<(i32, i32)> {
    let point = around.map_or_else(POINT::default, |(x, y)| POINT { x, y });
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut same) = (0, 0);
    // SAFETY: all pointers are to locals that outlive the calls.
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).ok().ok()?;
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same).ok()?;
    }
    let scaled = |length: f32| (length * dpi as f32 / 96.0).round() as i32;
    let free = info.rcWork;
    let (width, height, margin) = (scaled(size.0), scaled(size.1), scaled(margin));
    let (x, y) = around.unwrap_or((free.right, free.bottom));
    Some((
        fit(
            x - width / 2,
            width,
            free.left + margin,
            free.right - margin,
        ),
        fit(
            y - height / 2,
            height,
            free.top + margin,
            free.bottom - margin,
        ),
    ))
}

/// Moves `start` so that `length` fits between `low` and `high`; if it is
/// too long, the beginning stays visible.
fn fit(start: i32, length: i32, low: i32, high: i32) -> i32 {
    start.min(high - length).max(low)
}

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE: PCWSTR = w!("Warren Workspaces");

/// Whether Windows starts Warren when the user signs in.
pub fn starts_with_windows() -> bool {
    // SAFETY: only asks whether the value exists; no buffers.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
    }
    .is_ok()
}

/// Makes Windows start this Warren (hidden, in the tray) when the user
/// signs in, or stops it.
pub fn set_start_with_windows(on: bool) -> Result<(), String> {
    let result = if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let command = format!("\"{}\"", exe.display());
        let wide: Vec<u16> = command.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives
        // the call; the size passed is its size in bytes.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_VALUE,
                REG_SZ.0,
                Some(wide.as_ptr().cast()),
                (wide.len() * 2) as u32,
            )
        }
    } else {
        // SAFETY: plain call with static strings.
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE) }
    };
    match result.ok() {
        Ok(()) => Ok(()),
        // Turning off what was not on.
        Err(_) if !on && !starts_with_windows() => Ok(()),
        Err(err) => Err(err.message()),
    }
}
