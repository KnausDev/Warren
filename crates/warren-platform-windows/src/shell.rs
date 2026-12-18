//! The Windows shell: folders open in Explorer, and starting Store apps.

use std::collections::HashMap;

use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Shell::{
    AO_NONE, ApplicationActivationManager, IApplicationActivationManager, IShellWindows,
    IWebBrowser2, ShellWindows,
};
use windows::core::{HSTRING, Interface, VARIANT};

use crate::parse;

fn join_com() {
    // SAFETY: plain call. A thread that already joined COM in another mode
    // gets an error, and COM still works on it.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

/// The folder each open Explorer window shows, by window handle. Windows
/// on places that are not folders on disk (This PC, Home) are left out.
pub fn explorer_folders() -> HashMap<u64, String> {
    join_com();
    let mut folders = HashMap::new();
    // SAFETY: COM calls on live objects with owned arguments.
    unsafe {
        let Ok(windows) =
            CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_LOCAL_SERVER)
        else {
            return folders;
        };
        let count = windows.Count().unwrap_or(0);
        for index in 0..count {
            let Ok(item) = windows.Item(&VARIANT::from(index)) else {
                continue;
            };
            let Ok(browser) = item.cast::<IWebBrowser2>() else {
                continue;
            };
            let (Ok(handle), Ok(url)) = (browser.HWND(), browser.LocationURL()) else {
                continue;
            };
            if let Some(folder) = parse::folder_from_url(&url.to_string()) {
                folders.insert(handle.0 as u64, folder);
            }
        }
    }
    folders
}

/// Starts the Store app with this app ID and returns its process ID.
pub fn start_store_app(app_id: &str, args: &[String]) -> windows::core::Result<u32> {
    join_com();
    let arguments = args.join(" ");
    // SAFETY: COM calls on a live object with owned arguments.
    unsafe {
        let manager: IApplicationActivationManager =
            CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
        manager.ActivateApplication(&HSTRING::from(app_id), &HSTRING::from(arguments), AO_NONE)
    }
}
