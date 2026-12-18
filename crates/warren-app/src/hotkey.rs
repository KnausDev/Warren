//! Hotkeys: the global one opens the project picker from any app, and a
//! project's own hotkey goes straight to that project.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use warren_store::{Hotkey, Key};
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

/// One key to register and what pressing it asks for.
pub struct Binding {
    pub hotkey: Hotkey,
    pub request: Request,
    /// Said when another app already has the key.
    pub taken: String,
}

/// Registered hotkeys. Dropping it frees the keys.
pub struct Listener {
    thread: u32,
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: plain values; a thread that already ended just fails.
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

/// Registers the keys. Returns the listener (None when no key could be
/// registered) and, in words, every key that does not work.
pub fn listen(bindings: Vec<Binding>, requests: Requests) -> (Option<Listener>, Vec<String>) {
    if bindings.is_empty() {
        return (None, Vec::new());
    }
    let (keys, rest): (Vec<_>, Vec<_>) = bindings
        .into_iter()
        .map(|b| (b.hotkey, (b.request, b.taken)))
        .unzip();
    let (actions, taken): (Vec<_>, Vec<_>) = rest.into_iter().unzip();
    let (sender, started) = mpsc::channel();
    let spawned = thread::Builder::new()
        .name("hotkey".into())
        .spawn(move || run(&keys, &actions, &sender, &requests));
    if let Err(e) = spawned {
        return (None, vec![format!("No hotkeys: {e}.")]);
    }
    match started.recv_timeout(Duration::from_secs(2)) {
        Ok((thread, failed)) => {
            let problems = failed
                .iter()
                .filter_map(|&i| taken.get(i).cloned())
                .collect();
            (thread.map(|thread| Listener { thread }), problems)
        }
        Err(_) => (None, vec!["The hotkeys did not start.".to_owned()]),
    }
}

/// Registers the keys and sends back this thread's id (None when no key
/// could be registered) with the keys that are taken, then turns presses
/// into requests until told to quit.
fn run(
    keys: &[Hotkey],
    actions: &[Request],
    started: &mpsc::Sender<(Option<u32>, Vec<usize>)>,
    requests: &Requests,
) {
    let mut message = MSG::default();
    // SAFETY: `message` is a valid MSG this thread owns. Peeking makes
    // sure the thread has a message queue before anyone posts to it.
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
    }
    let mut registered = Vec::new();
    let mut failed = Vec::new();
    for (index, hotkey) in keys.iter().enumerate() {
        let (modifiers, key) = win32(*hotkey);
        let Ok(id) = i32::try_from(index + 1) else {
            failed.push(index);
            continue;
        };
        // A thread hotkey: WM_HOTKEY arrives in this thread's queue.
        // SAFETY: plain values, no window handle; the ids are ours alone.
        if unsafe { RegisterHotKey(None, id, modifiers | MOD_NOREPEAT, key) }.is_ok() {
            registered.push(id);
        } else {
            failed.push(index);
        }
    }
    if registered.is_empty() {
        let _ = started.send((None, failed));
        return;
    }
    // SAFETY: plain call.
    let _ = started.send((Some(unsafe { GetCurrentThreadId() }), failed));
    // SAFETY: `message` is a valid MSG this thread owns. GetMessage
    // returns false on WM_QUIT.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        if message.message == WM_HOTKEY {
            // wParam is the id we registered: the index + 1.
            let request = message
                .wParam
                .0
                .checked_sub(1)
                .and_then(|index| actions.get(index));
            if let Some(request) = request {
                requests.send(request.clone());
            }
        }
    }
    for id in registered {
        // SAFETY: frees the keys this thread registered.
        let _ = unsafe { UnregisterHotKey(None, id) };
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
