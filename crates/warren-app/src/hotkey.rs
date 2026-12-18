//! The global hotkey: opens the project picker from any app.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use warren_store::{Hotkey, Key, Settings};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_F1, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
};

use crate::app::{Request, Requests};

/// A registered hotkey. Dropping it frees the keys.
pub struct Listener {
    thread: u32,
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: plain values; a thread that already ended just fails.
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

/// Registers the hotkey from the settings. `Ok(None)` when the settings
/// turn it off; `Err` says in words why it does not work.
pub fn listen(settings: &Settings, requests: Requests) -> Result<Option<Listener>, String> {
    let text = settings.hotkey_text();
    let hotkey = match settings.hotkey() {
        None => return Ok(None),
        Some(Err(problem)) => return Err(format!("The hotkey does not work: {problem}.")),
        Some(Ok(hotkey)) => hotkey,
    };
    let (sender, started) = mpsc::channel();
    thread::Builder::new()
        .name("hotkey".into())
        .spawn(move || run(hotkey, &sender, &requests))
        .map_err(|e| format!("No hotkey: {e}"))?;
    match started.recv_timeout(Duration::from_secs(2)) {
        Ok(Some(thread)) => Ok(Some(Listener { thread })),
        Ok(None) => Err(format!(
            "{text} is taken by another app, so it does not open Warren. Pick another in Settings."
        )),
        Err(_) => Err("The hotkey did not start.".to_owned()),
    }
}

/// Registers the keys and sends back this thread's id (None when the keys
/// are taken), then turns presses into requests until told to quit.
fn run(hotkey: Hotkey, started: &mpsc::Sender<Option<u32>>, requests: &Requests) {
    let (modifiers, key) = win32(hotkey);
    let mut message = MSG::default();
    // SAFETY: `message` is a valid MSG this thread owns. Peeking makes
    // sure the thread has a message queue before anyone posts to it.
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
    }
    // A thread hotkey: WM_HOTKEY arrives in this thread's queue.
    // SAFETY: plain values, no window handle; the id is ours alone.
    if unsafe { RegisterHotKey(None, 1, modifiers | MOD_NOREPEAT, key) }.is_err() {
        let _ = started.send(None);
        return;
    }
    // SAFETY: plain call.
    let _ = started.send(Some(unsafe { GetCurrentThreadId() }));
    // SAFETY: `message` is a valid MSG this thread owns. GetMessage
    // returns false on WM_QUIT.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        if message.message == WM_HOTKEY {
            requests.send(Request::ToggleAtPointer);
        }
    }
    // SAFETY: frees the keys this thread registered.
    let _ = unsafe { UnregisterHotKey(None, 1) };
}

fn win32(hotkey: Hotkey) -> (HOT_KEY_MODIFIERS, u32) {
    let mut modifiers = HOT_KEY_MODIFIERS(0);
    for (on, flag) in [
        (hotkey.ctrl, MOD_CONTROL),
        (hotkey.alt, MOD_ALT),
        (hotkey.shift, MOD_SHIFT),
        (hotkey.win, MOD_WIN),
    ] {
        if on {
            modifiers |= flag;
        }
    }
    let key = match hotkey.key {
        // Virtual-key codes for A-Z and 0-9 are their ASCII codes.
        Key::Char(c) => u32::from(c),
        Key::Function(n) => u32::from(VK_F1.0) + u32::from(n) - 1,
        Key::Space => u32::from(VK_SPACE.0),
    };
    (modifiers, key)
}
