//! Starting the tray app from other programs, on Windows.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY, PROCESS_INFORMATION, STARTUPINFOEXW,
    UpdateProcThreadAttribute,
};
use windows::core::PWSTR;

/// `PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_ENABLE_PROCESS_TREE`, which the
/// `windows` crate doesn't have.
static BREAKAWAY: u32 = 1;
/// Starts the app without its window.
pub const HIDDEN: &str = "--hidden";

/// Starts the app without its window and outside of the caller's package
/// (Command Palette's, or an AI assistant's). Inside one, its changes to the
/// registry and AppData would be invisible to the rest of Windows, and so
/// would those of every app it opens.
pub fn start_hidden(exe: &Path) -> windows::core::Result<()> {
    let mut command_line: Vec<u16> = [u16::from(b'"')]
        .into_iter()
        .chain(exe.as_os_str().encode_wide())
        .chain(format!("\" {HIDDEN}\0").encode_utf16())
        .collect();
    let mut size = 0;
    // SAFETY: every pointer is to a local that outlives the calls, the list
    // has the size that Windows asked for, and both handles are closed once.
    unsafe {
        // Reports an error by design, only the size matters.
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
        // `usize` gives the list the alignment it needs.
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = list;
        let mut process = PROCESS_INFORMATION::default();
        let result = UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY as usize,
            Some((&raw const BREAKAWAY).cast()),
            size_of_val(&BREAKAWAY),
            None,
            None,
        )
        .and_then(|()| {
            CreateProcessW(
                None,
                Some(PWSTR(command_line.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT,
                None,
                None,
                &startup.StartupInfo,
                &mut process,
            )
        });
        DeleteProcThreadAttributeList(list);
        result?;
        let _ = CloseHandle(process.hThread);
        let _ = CloseHandle(process.hProcess);
    }
    Ok(())
}
