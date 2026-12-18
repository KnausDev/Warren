//! The connection to the tray app, which does the switching.

use std::{
    env, fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    process, thread,
    time::Duration,
};

use anyhow::{Context, bail};
use warren_ipc::{Command, ProjectInfo, Snapshot, Status};
use warren_store::Store;
use windows::Win32::{
    Foundation::CloseHandle,
    System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
        InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
        PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY, PROCESS_INFORMATION, STARTUPINFOEXW,
        UpdateProcThreadAttribute,
    },
    UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow},
};
use windows_core::PWSTR;

/// `PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_ENABLE_PROCESS_TREE`, which the
/// `windows` crate doesn't have.
static BREAKAWAY: u32 = 1;
/// Starts the app without its window.
const HIDDEN: &str = "--hidden";
const RETRY: Duration = Duration::from_secs(2);

/// Reports the projects now and after every change, for ever.
pub fn follow(on_change: impl Fn(&Snapshot)) {
    loop {
        if let Ok(snapshots) = warren_ipc::watch() {
            for snapshot in snapshots {
                on_change(&snapshot);
            }
        }
        // The app is not running, so nothing is open.
        on_change(&configured());
        thread::sleep(RETRY);
    }
}

/// The projects from their files, all closed.
fn configured() -> Snapshot {
    let catalog = Store::default_locations().catalog().unwrap_or_default();
    Snapshot {
        projects: catalog
            .values()
            .map(|project| ProjectInfo {
                id: project.id.to_string(),
                name: project.name.clone(),
                initials: project.initials.clone(),
                color: project.color.clone(),
                status: Status::Stopped,
                words: "Not open".to_owned(),
            })
            .collect(),
        busy: None,
    }
}

/// Passes a command to the app, and starts the app if needed.
pub fn send(command: Command) -> anyhow::Result<()> {
    // The app may have to show its window or ask for a password, and only the
    // program in use can hand over the focus. Without it they still open, just
    // behind other windows.
    // SAFETY: takes no pointers.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    match warren_ipc::send(&command) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        result => return result.context("Warren does not answer"),
    }
    match packaged() {
        Some(exe) => process::Command::new(&exe)
            .arg(HIDDEN)
            .spawn()
            .map(drop)
            .with_context(|| format!("Can't start {}", exe.display()))?,
        None => {
            let exe = installed()?;
            start(&exe).with_context(|| format!("Can't start {}", exe.display()))?;
        }
    }
    // Starting takes a moment, and Command Palette should not wait for it.
    thread::spawn(move || {
        for _ in 0..40 {
            thread::sleep(Duration::from_millis(250));
            if warren_ipc::send(&command).is_ok() {
                break;
            }
        }
    });
    Ok(())
}

/// In the package from the Microsoft Store the app is right next to us. Started
/// from here it stays in the package, which it needs.
fn packaged() -> Option<PathBuf> {
    let exe = env::current_exe().ok()?.with_file_name("warren-app.exe");
    exe.is_file().then_some(exe)
}

/// Otherwise the app writes down where it is every time it starts.
fn installed() -> anyhow::Result<PathBuf> {
    let path = fs::read_to_string(warren_store::app_path_file())
        .context("Start Warren once, then this will work")?;
    let path = PathBuf::from(path.trim());
    if !path.is_file() {
        bail!("Warren is no longer at {}", path.display());
    }
    Ok(path)
}

/// Starts the app without its window and outside of our package. Inside, its
/// changes to the registry would be invisible to the rest of Windows.
fn start(exe: &Path) -> windows_core::Result<()> {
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
