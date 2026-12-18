//! Thin, safe wrappers around the Win32 calls Warren needs.

use std::collections::BTreeMap;
use std::ffi::c_void;

use warren_core::state::ProcessIdentity;
use windows::Win32::Foundation::{
    BOOL, CloseHandle, ERROR_SUCCESS, FILETIME, HANDLE, HWND, LPARAM, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6TABLE_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
    TCP_TABLE_OWNER_PID_LISTENER,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_QWORD, RRF_RT_REG_SZ,
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
};
use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetWindow,
    GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindow, IsWindowVisible, PostMessageW, SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE,
    WS_EX_TOOLWINDOW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

/// A top-level application window and the process that owns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppWindow {
    pub handle: u64,
    pub process: ProcessIdentity,
    /// Lowercase file name of the process image, e.g. `msedge.exe`.
    pub exe: String,
}

pub fn hwnd(handle: u64) -> HWND {
    HWND(handle as usize as *mut c_void)
}

/// Visible, titled, unowned, non-tool top-level windows: the ones a user
/// would call "an app window".
pub fn app_windows() -> Vec<AppWindow> {
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback runs only during this call and only pushes into
    // `all`, which outlives the call.
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut all as *mut Vec<HWND> as isize));
    }
    let mut cache: BTreeMap<u32, Option<(ProcessIdentity, String)>> = BTreeMap::new();
    all.into_iter()
        .filter(|&h| is_app_window(h))
        .filter_map(|h| {
            let pid = window_pid(h);
            let info = cache
                .entry(pid)
                .or_insert_with(|| process_info(pid))
                .clone()?;
            Some(AppWindow {
                handle: h.0 as usize as u64,
                process: info.0,
                exe: info.1,
            })
        })
        .collect()
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut Vec<HWND>` passed by `app_windows`.
    let all = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
    all.push(hwnd);
    BOOL(1)
}

fn is_app_window(h: HWND) -> bool {
    // SAFETY: read-only queries on a window handle; a stale handle just fails.
    unsafe {
        let visible = IsWindowVisible(h).as_bool();
        let owned = GetWindow(h, GW_OWNER).is_ok_and(|owner| !owner.0.is_null());
        let tool = (GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0) != 0;
        let titled = GetWindowTextLengthW(h) > 0;
        visible && !owned && !tool && titled
    }
}

fn window_pid(h: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: `pid` outlives the call.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
    }
    pid
}

/// The program of the window in focus: its full path and, for a Store
/// app, its app ID. `None` with nothing in focus, e.g. on the lock screen.
pub fn focused_program() -> Option<(String, Option<String>)> {
    // SAFETY: plain call, no arguments.
    let window = unsafe { GetForegroundWindow() };
    if window.0.is_null() {
        return None;
    }
    let mut pid = window_pid(window);
    // A window of a program Warren may not look into (one run as
    // administrator, say) is still an app the user works in.
    let Some((_, mut program)) = process_path(pid) else {
        return Some(("Unknown".to_owned(), None));
    };
    // A Store app's window belongs to ApplicationFrameHost; the app itself
    // owns a child window.
    if crate::parse::file_name(&program).eq_ignore_ascii_case("applicationframehost.exe") {
        let mut children: Vec<HWND> = Vec::new();
        // SAFETY: as in `app_windows`; the callback only pushes into
        // `children`, which outlives the call.
        unsafe {
            let _ = EnumChildWindows(
                window,
                Some(collect),
                LPARAM(&mut children as *mut Vec<HWND> as isize),
            );
        }
        let host = pid;
        let child = children
            .into_iter()
            .map(window_pid)
            .find(|&p| p != host && p != 0)?;
        pid = child;
        program = process_path(pid)?.1;
    }
    let packaged = program.to_ascii_lowercase().contains("\\windowsapps\\");
    let app_id = if packaged { app_id(pid) } else { None };
    Some((program, app_id))
}

/// Seconds since the last key press or mouse move, by anyone at this
/// computer.
pub fn idle_seconds() -> u64 {
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` outlives the call and its size is set as required.
    let read = unsafe { GetLastInputInfo(&mut info) }.as_bool();
    if !read {
        return 0;
    }
    // SAFETY: plain call. Both are milliseconds since boot that wrap after
    // 49.7 days; the wrapping difference stays right.
    let now = unsafe { GetTickCount() };
    u64::from(now.wrapping_sub(info.dwTime) / 1000)
}

/// Whether some app is using the microphone or the camera right now, as
/// Windows records it for the privacy settings: a meeting or a call.
pub fn microphone_or_camera_in_use() -> bool {
    ["microphone", "webcam"].iter().any(|capability| {
        let base = format!(
            "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\{capability}"
        );
        let packaged = subkeys(&base);
        let unpackaged = format!("{base}\\NonPackaged");
        packaged
            .iter()
            .filter(|name| *name != "NonPackaged")
            .map(|name| format!("{base}\\{name}"))
            .chain(subkeys(&unpackaged).iter().map(|name| format!("{unpackaged}\\{name}")))
            .any(|key| in_use(&key))
    })
}

/// Started and not yet stopped.
fn in_use(key: &str) -> bool {
    let read = |value: &str| -> Option<u64> {
        let key = HSTRING::from(key);
        let value = HSTRING::from(value);
        let mut data = 0u64;
        let mut size = std::mem::size_of::<u64>() as u32;
        // SAFETY: `data` holds `size` bytes; the strings outlive the call.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &key,
                &value,
                RRF_RT_REG_QWORD,
                None,
                Some((&mut data as *mut u64).cast()),
                Some(&mut size),
            )
        };
        status.is_ok().then_some(data)
    };
    matches!(
        (read("LastUsedTimeStart"), read("LastUsedTimeStop")),
        (Some(start), Some(0)) if start != 0
    )
}

/// Names of the keys under a key of the current user.
fn subkeys(path: &str) -> Vec<String> {
    let mut key = HKEY::default();
    let path = HSTRING::from(path);
    // SAFETY: `key` outlives the call and is closed below.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &path, 0, KEY_READ, &mut key) }.is_err() {
        return Vec::new();
    }
    let mut names = Vec::new();
    for index in 0.. {
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` characters; `key` is open.
        let status = unsafe {
            RegEnumKeyExW(
                key,
                index,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
                None,
                PWSTR::null(),
                None,
                None,
            )
        };
        if status.is_err() {
            break;
        }
        names.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    // SAFETY: opened above, closed once.
    unsafe {
        let _ = RegCloseKey(key);
    }
    names
}

/// Minutes local time is ahead of UTC right now, summer time included.
pub fn utc_offset_minutes() -> i32 {
    let mut zone = TIME_ZONE_INFORMATION::default();
    // SAFETY: `zone` outlives the call.
    let kind = unsafe { GetTimeZoneInformation(&mut zone) };
    let extra = match kind {
        1 => zone.StandardBias,
        2 => zone.DaylightBias,
        _ => 0,
    };
    -(zone.Bias + extra)
}

/// Closes a process handle when dropped.
struct OwnedProcess(HANDLE);

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenProcess and is closed exactly once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(
    pid: u32,
    access: windows::Win32::System::Threading::PROCESS_ACCESS_RIGHTS,
) -> Option<OwnedProcess> {
    // SAFETY: plain call; the handle is wrapped for closing right away.
    unsafe { OpenProcess(access, false, pid).ok().map(OwnedProcess) }
}

/// PID plus start time, and the lowercase image file name.
pub fn process_info(pid: u32) -> Option<(ProcessIdentity, String)> {
    let (identity, path) = process_path(pid)?;
    let exe = crate::parse::file_name(&path).to_ascii_lowercase();
    Some((identity, exe))
}

/// PID plus start time, and the full path of the program.
pub fn process_path(pid: u32) -> Option<(ProcessIdentity, String)> {
    if pid == 0 {
        return None;
    }
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let started = start_time(&process)?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` and `len` outlive the call; `len` holds the buffer size.
    unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    Some((ProcessIdentity { pid, started }, path))
}

/// The app ID of a Store app's process, e.g. `Claude_abc123!Claude`.
/// Programs that are not Store apps have none.
pub fn app_id(pid: u32) -> Option<String> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` and `len` outlive the call; `len` holds the buffer size
    // in characters.
    let result = unsafe { GetApplicationUserModelId(process.0, &mut len, PWSTR(buf.as_mut_ptr())) };
    if result != ERROR_SUCCESS {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end])).filter(|id| !id.is_empty())
}

/// A window the user can see on the desktop they are on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownWindow {
    pub handle: u64,
    pub process: ProcessIdentity,
    /// Full path of the program's executable.
    pub program: String,
    pub title: String,
    /// The app ID, for a Store app.
    pub app_id: Option<String>,
    /// The folder it shows, for an Explorer window.
    pub folder: Option<String>,
}

/// App windows on the current desktop. Windows on other desktops, and
/// suspended Store apps, are cloaked by the shell; those are left out.
pub fn shown_windows() -> Vec<ShownWindow> {
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: as in `app_windows`.
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut all as *mut Vec<HWND> as isize));
    }
    let mut cache: BTreeMap<u32, Option<(ProcessIdentity, String, Option<String>)>> =
        BTreeMap::new();
    let mut folders = None;
    all.into_iter()
        .filter(|&h| is_app_window(h) && !cloaked(h))
        .filter_map(|h| {
            let pid = window_pid(h);
            let (process, program, app_id) = cache
                .entry(pid)
                .or_insert_with(|| {
                    let (process, program) = process_path(pid)?;
                    let packaged = program.to_ascii_lowercase().contains("\\windowsapps\\");
                    let app_id = if packaged { app_id(pid) } else { None };
                    Some((process, program, app_id))
                })
                .clone()?;
            let handle = h.0 as usize as u64;
            let folder = if crate::parse::file_name(&program).eq_ignore_ascii_case("explorer.exe") {
                folders
                    .get_or_insert_with(crate::shell::explorer_folders)
                    .get(&handle)
                    .cloned()
            } else {
                None
            };
            Some(ShownWindow {
                handle,
                process,
                program,
                title: window_title(h),
                app_id,
                folder,
            })
        })
        .collect()
}

fn cloaked(h: HWND) -> bool {
    let mut value = 0u32;
    // SAFETY: `value` is a u32 that outlives the call, as DWMWA_CLOAKED needs.
    let read = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED,
            (&mut value as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    read.is_ok() && value != 0
}

fn window_title(h: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: `buf` outlives the call; the length passed is its size.
    let len = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

fn start_time(process: &OwnedProcess) -> Option<u64> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: all out-parameters outlive the call.
    unsafe {
        GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user).ok()?;
    }
    Some((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

/// Whether this exact process (PID and start time) is still running.
pub fn process_alive(identity: &ProcessIdentity) -> bool {
    process_info(identity.pid).is_some_and(|(found, _)| found == *identity)
}

/// Whether the window exists and still belongs to the same process.
pub fn window_alive(handle: u64, owner: &ProcessIdentity) -> bool {
    let h = hwnd(handle);
    // SAFETY: read-only query on a window handle.
    let exists = unsafe { IsWindow(h).as_bool() };
    exists && window_pid(h) == owner.pid && process_alive(owner)
}

/// Asks the window to close, like clicking X.
pub fn request_close(handle: u64) {
    // SAFETY: posting WM_CLOSE is what the close button does; a stale
    // handle just fails.
    unsafe {
        let _ = PostMessageW(hwnd(handle), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// Ends a process, but only if it is still the same process.
pub fn terminate(identity: &ProcessIdentity) -> bool {
    if !process_alive(identity) {
        return true;
    }
    let Some(process) = open(identity.pid, PROCESS_TERMINATE) else {
        return false;
    };
    // SAFETY: the handle is valid for the duration of the call.
    unsafe { TerminateProcess(process.0, 1).is_ok() }
}

/// Ends a process and every process it started, newest first. Only
/// processes started after `root` count as its children, so a reused PID
/// is left alone.
pub fn terminate_tree(root: &ProcessIdentity) {
    if !process_alive(root) {
        return;
    }
    let parents = parent_pids();
    let mut tree = vec![*root];
    let mut index = 0;
    while let Some(parent) = tree.get(index).copied() {
        index += 1;
        for (&pid, &ppid) in &parents {
            if ppid != parent.pid || tree.iter().any(|p| p.pid == pid) {
                continue;
            }
            if let Some((child, _)) = process_info(pid).filter(|(c, _)| c.started >= root.started) {
                tree.push(child);
            }
        }
    }
    for process in tree.iter().rev() {
        terminate(process);
    }
}

/// The processes above `process`, parent first, up to a few levels. A
/// parent PID that now belongs to a younger process (the parent ended and
/// its PID was reused) ends the chain.
pub fn ancestors(process: ProcessIdentity, parents: &BTreeMap<u32, u32>) -> Vec<ProcessIdentity> {
    let mut chain = Vec::new();
    let mut child = process;
    while chain.len() < 8 {
        let Some(&ppid) = parents.get(&child.pid) else {
            break;
        };
        let Some((parent, _)) = process_info(ppid) else {
            break;
        };
        if ppid == 0 || parent.started > child.started || chain.contains(&parent) {
            break;
        }
        chain.push(parent);
        child = parent;
    }
    chain
}

/// Every running process's parent PID, by PID.
pub fn parent_pids() -> BTreeMap<u32, u32> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    let mut parents = BTreeMap::new();
    // SAFETY: as in `running_programs`.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return parents;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot, &mut entry).is_ok();
        while ok {
            parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            ok = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    parents
}

/// A Windows job object: a group of processes that end together.
pub struct Job(HANDLE);

// SAFETY: a job handle is a kernel object handle, usable from any thread.
unsafe impl Send for Job {}

impl Job {
    /// Puts the process behind `process` (a handle with at least
    /// PROCESS_SET_QUOTA and PROCESS_TERMINATE access) into a new job. Its
    /// children join the job when they start.
    pub fn around(process: HANDLE) -> Option<Self> {
        use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
        // SAFETY: an unnamed job with default security; closed on drop.
        let job = Self(unsafe { CreateJobObjectW(None, PCWSTR::null()) }.ok()?);
        // SAFETY: both handles are valid for the call.
        unsafe { AssignProcessToJobObject(job.0, process) }.ok()?;
        Some(job)
    }

    /// Ends every process in the job.
    pub fn terminate(&self) -> bool {
        use windows::Win32::System::JobObjects::TerminateJobObject;
        // SAFETY: the handle is ours and open.
        unsafe { TerminateJobObject(self.0, 1) }.is_ok()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle is ours; closing it does not end the processes.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Brings a window to the front, restoring it if minimized.
pub fn activate(handle: u64) {
    let h = hwnd(handle);
    // SAFETY: window queries and focus changes; a stale handle just fails.
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
    }
}

/// Listening TCP ports (IPv4 and IPv6) and the PID that owns each.
pub fn listening_ports() -> BTreeMap<u16, u32> {
    let mut ports = BTreeMap::new();
    for (port, pid) in tcp_table::<MIB_TCPTABLE_OWNER_PID>(AF_INET.0.into()) {
        ports.entry(port).or_insert(pid);
    }
    for (port, pid) in tcp_table::<MIB_TCP6TABLE_OWNER_PID>(AF_INET6.0.into()) {
        ports.entry(port).or_insert(pid);
    }
    ports
}

/// The two owner-PID table layouts share the same shape: a count followed
/// by rows that each end in a port and a PID.
trait TcpTable {
    fn rows(buf: &[u8]) -> Vec<(u16, u32)>;
}

impl TcpTable for MIB_TCPTABLE_OWNER_PID {
    fn rows(buf: &[u8]) -> Vec<(u16, u32)> {
        // SAFETY: `buf` was filled by GetExtendedTcpTable with this layout and
        // is large enough for `dwNumEntries` rows; rows are read unaligned.
        unsafe {
            let table = buf.as_ptr() as *const Self;
            let count = std::ptr::read_unaligned(std::ptr::addr_of!((*table).dwNumEntries));
            let first = std::ptr::addr_of!((*table).table)
                as *const windows::Win32::NetworkManagement::IpHelper::MIB_TCPROW_OWNER_PID;
            (0..count as usize)
                .map(|i| {
                    let row = std::ptr::read_unaligned(first.add(i));
                    (u16::from_be(row.dwLocalPort as u16), row.dwOwningPid)
                })
                .collect()
        }
    }
}

impl TcpTable for MIB_TCP6TABLE_OWNER_PID {
    fn rows(buf: &[u8]) -> Vec<(u16, u32)> {
        // SAFETY: as above, for the IPv6 layout.
        unsafe {
            let table = buf.as_ptr() as *const Self;
            let count = std::ptr::read_unaligned(std::ptr::addr_of!((*table).dwNumEntries));
            let first = std::ptr::addr_of!((*table).table)
                as *const windows::Win32::NetworkManagement::IpHelper::MIB_TCP6ROW_OWNER_PID;
            (0..count as usize)
                .map(|i| {
                    let row = std::ptr::read_unaligned(first.add(i));
                    (u16::from_be(row.dwLocalPort as u16), row.dwOwningPid)
                })
                .collect()
        }
    }
}

fn tcp_table<T: TcpTable>(family: u32) -> Vec<(u16, u32)> {
    let mut size = 0u32;
    // SAFETY: the first call only asks for the size.
    unsafe {
        let _ = GetExtendedTcpTable(
            None,
            &mut size,
            false,
            family,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
    }
    for _ in 0..3 {
        let mut buf = vec![0u8; size as usize + 1024];
        size = buf.len() as u32;
        // SAFETY: `buf` holds `size` bytes and outlives the call.
        let result = unsafe {
            GetExtendedTcpTable(
                Some(buf.as_mut_ptr().cast()),
                &mut size,
                false,
                family,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if result == 0 {
            return T::rows(&buf);
        }
    }
    Vec::new()
}

/// A string value from the registry; `value` `None` reads the default value.
pub fn registry_string(root: RegistryRoot, key: &str, value: Option<&str>) -> Option<String> {
    let root = match root {
        RegistryRoot::CurrentUser => HKEY_CURRENT_USER,
        RegistryRoot::ClassesRoot => HKEY_CLASSES_ROOT,
    };
    let key = HSTRING::from(key);
    let value = value.map(HSTRING::from);
    let value_ptr = value
        .as_ref()
        .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));
    let mut buf = vec![0u16; 2048];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: `buf` holds `size` bytes, and the strings outlive the call.
    let status = unsafe {
        RegGetValueW(
            root,
            &key,
            value_ptr,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    let chars = (size as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..chars.min(buf.len())]))
}

#[derive(Debug, Clone, Copy)]
pub enum RegistryRoot {
    CurrentUser,
    ClassesRoot,
}

/// Lowercase file names of all running programs.
pub fn running_programs() -> std::collections::BTreeSet<String> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    let mut names = std::collections::BTreeSet::new();
    // SAFETY: the snapshot handle is closed below; `entry` outlives each call
    // and carries its own size as the API requires.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return names;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot, &mut entry).is_ok();
        while ok {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            names.insert(String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase());
            ok = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    names
}
