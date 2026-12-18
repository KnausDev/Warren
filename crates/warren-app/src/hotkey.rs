//! The global hotkey: opens the project picker from any app.

use std::thread;

use warren_store::{Hotkey, Key, Settings};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    VK_F1, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

use crate::app::{Request, Requests};

/// Registers the hotkey from the settings file on its own thread. Problems
/// come back as `Request::HotkeyProblem`, for the flyout to show.
pub fn listen(settings: &std::path::Path, requests: Requests) {
    let settings = Settings::load(settings);
    let text = settings.hotkey_text();
    let hotkey = match settings.hotkey() {
        None => return,
        Some(Err(problem)) => {
            requests.send(Request::HotkeyProblem(format!(
                "The hotkey in settings.toml does not work: {problem}."
            )));
            return;
        }
        Some(Ok(hotkey)) => hotkey,
    };
    let spawned = thread::Builder::new()
        .name("hotkey".into())
        .spawn(move || run(&text, hotkey, &requests));
    if let Err(err) = spawned {
        eprintln!("warren: no hotkey: {err}");
    }
}

fn run(text: &str, hotkey: Hotkey, requests: &Requests) {
    let (modifiers, key) = win32(hotkey);
    // A thread hotkey: WM_HOTKEY arrives in this thread's queue.
    // SAFETY: plain values, no window handle; the id is ours alone.
    if unsafe { RegisterHotKey(None, 1, modifiers | MOD_NOREPEAT, key) }.is_err() {
        requests.send(Request::HotkeyProblem(format!(
            "{text} is taken by another app, so it does not open Warren. \
             Pick another in settings.toml."
        )));
        return;
    }
    let mut message = MSG::default();
    // SAFETY: `message` is a valid MSG this thread owns.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        if message.message == WM_HOTKEY {
            requests.send(Request::ToggleAtPointer);
        }
    }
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
