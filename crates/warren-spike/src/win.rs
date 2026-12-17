use std::collections::HashSet;
use std::fmt::Write as _;
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, PostMessageW, WM_CLOSE, WS_EX_TOOLWINDOW,
};
use windows::core::PWSTR;
use winvd::Desktop;

const TEST_DESKTOP_NAME: &str = "Warren Test";
const WAIT: Duration = Duration::from_secs(10);

/// One row of the report.
struct Check {
    name: &'static str,
    outcome: Outcome,
}

enum Outcome {
    Ok(String),
    Fail(String),
    Skipped(String),
}

pub fn run() {
    let mut checks = Vec::new();
    let build = windows_build();

    let original = match winvd::get_current_desktop() {
        Ok(desktop) => desktop,
        Err(err) => {
            println!("FAIL: cannot read virtual desktops ({err:?}). Nothing else can be checked.");
            return;
        }
    };

    // 0. Open windows of other programs on the current desktop, so there is
    //    something to move even when nothing is open: an Edge window and an
    //    Explorer window. Discord and Steam are only checked if already open.
    let edge_before = windows_of("msedge.exe");
    let _ = Command::new("cmd")
        .args(["/C", "start", "", "msedge", "--new-window", "about:blank"])
        .spawn();
    let own_edge = wait_for_new_window("msedge.exe", &edge_before);
    let explorer_before = windows_of("explorer.exe");
    let _ = Command::new("explorer.exe").arg(".").spawn();
    let own_explorer = wait_for_new_window("explorer.exe", &explorer_before);
    sleep(Duration::from_millis(500));

    // 1. Create, name and switch to a desktop.
    let test_desktop = match create_test_desktop() {
        Ok(desktop) => {
            checks.push(ok("create, name and switch desktop", "done"));
            desktop
        }
        Err(err) => {
            checks.push(fail("create, name and switch desktop", err));
            report(&build, &checks);
            return;
        }
    };
    sleep(Duration::from_millis(500));

    // 2. A program started now opens on the current desktop.
    let before = windows_of("notepad.exe");
    let notepad_window = match Command::new("notepad.exe").spawn() {
        Err(err) => {
            checks.push(fail(
                "new Notepad lands on current desktop",
                format!("{err}"),
            ));
            None
        }
        Ok(_) => {
            let window = wait_for_new_window("notepad.exe", &before);
            checks.push(match window {
                Some(hwnd) => {
                    on_desktop_check("new Notepad lands on current desktop", hwnd, test_desktop)
                }
                None => fail("new Notepad lands on current desktop", "no window appeared"),
            });
            window
        }
    };

    // 3. Windows of other programs, opened on the original desktop, can be
    //    moved here and back.
    checks.push(match own_edge {
        Some(hwnd) => move_and_back("move Edge window here and back", hwnd, test_desktop),
        None => fail(
            "move Edge window here and back",
            "could not open an Edge window",
        ),
    });
    checks.push(match own_explorer {
        Some(hwnd) => move_and_back("move Explorer window here and back", hwnd, test_desktop),
        None => fail(
            "move Explorer window here and back",
            "could not open an Explorer window",
        ),
    });
    for (label, exe) in [
        ("move Discord window here and back", "discord.exe"),
        ("move Steam window here and back", "steamwebhelper.exe"),
    ] {
        checks.push(match windows_of(exe).into_iter().next() {
            Some(hwnd) => move_and_back(label, hwnd, test_desktop),
            None if process_running(exe) => fail(
                label,
                format!(
                    "{exe} runs, but has no window (minimized to tray?): open it and run again"
                ),
            ),
            None => Check {
                name: label,
                outcome: Outcome::Skipped(format!("{exe} is not running")),
            },
        });
    }

    // 4. A new browser window opens on the current desktop, not as a tab elsewhere.
    let before = windows_of("msedge.exe");
    let started = Command::new("cmd")
        .args([
            "/C",
            "start",
            "",
            "msedge",
            "--new-window",
            "https://example.com",
        ])
        .spawn();
    checks.push(match started {
        Err(err) => fail(
            "Edge --new-window lands on current desktop",
            format!("{err}"),
        ),
        Ok(_) => match wait_for_new_window("msedge.exe", &before) {
            Some(hwnd) => {
                let check = on_desktop_check(
                    "Edge --new-window lands on current desktop",
                    hwnd,
                    test_desktop,
                );
                close_window(hwnd);
                check
            }
            None => fail(
                "Edge --new-window lands on current desktop",
                "no new Edge window",
            ),
        },
    });

    // 5. Graceful close of a window Warren started.
    if let Some(hwnd) = notepad_window {
        close_window(hwnd);
        let closed = wait_until(|| !is_window(hwnd));
        checks.push(if closed {
            ok("WM_CLOSE closes the Notepad it started", "closed")
        } else {
            fail(
                "WM_CLOSE closes the Notepad it started",
                "still open after 10 s",
            )
        });
    }

    // 6. Close the Edge and Explorer windows the spike opened, go back and
    //    remove the test desktop.
    for hwnd in [own_edge, own_explorer].into_iter().flatten() {
        close_window(hwnd);
    }
    let back = winvd::switch_desktop(original)
        .and_then(|()| winvd::remove_desktop(test_desktop, original));
    checks.push(match back {
        Ok(()) => ok("switch back and remove test desktop", "done"),
        Err(err) => fail("switch back and remove test desktop", format!("{err:?}")),
    });

    report(&build, &checks);
}

fn create_test_desktop() -> Result<Desktop, String> {
    let desktop = winvd::create_desktop().map_err(|e| format!("create: {e:?}"))?;
    desktop
        .set_name(TEST_DESKTOP_NAME)
        .map_err(|e| format!("set name: {e:?}"))?;
    winvd::switch_desktop(desktop).map_err(|e| format!("switch: {e:?}"))?;
    Ok(desktop)
}

fn move_and_back(label: &'static str, hwnd: HWND, target: Desktop) -> Check {
    let home = match winvd::get_desktop_by_window(hwnd) {
        Ok(desktop) => desktop,
        Err(err) => return fail(label, format!("cannot read its desktop: {err:?}")),
    };
    if let Err(err) = winvd::move_window_to_desktop(target, &hwnd) {
        return fail(label, format!("move here: {err:?}"));
    }
    let arrived = winvd::is_window_on_desktop(target, hwnd).unwrap_or(false);
    let returned = winvd::move_window_to_desktop(home, &hwnd).is_ok();
    match (arrived, returned) {
        (true, true) => ok(label, "moved and returned"),
        (true, false) => fail(label, "moved here, but could not move it back"),
        (false, _) => fail(
            label,
            "move reported success, but the window did not arrive",
        ),
    }
}

fn on_desktop_check(label: &'static str, hwnd: HWND, desktop: Desktop) -> Check {
    match winvd::is_window_on_desktop(desktop, hwnd) {
        Ok(true) => ok(label, "on the current desktop"),
        Ok(false) => fail(label, "opened on another desktop"),
        Err(err) => fail(label, format!("{err:?}")),
    }
}

fn wait_for_new_window(exe: &str, before: &[HWND]) -> Option<HWND> {
    let before: HashSet<isize> = before.iter().map(|h| h.0 as isize).collect();
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if let Some(hwnd) = windows_of(exe)
            .into_iter()
            .find(|h| !before.contains(&(h.0 as isize)))
        {
            return Some(hwnd);
        }
        sleep(Duration::from_millis(200));
    }
    None
}

fn wait_until(mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        sleep(Duration::from_millis(200));
    }
    false
}

/// Visible, unowned, non-tool top-level windows whose process image is `exe`.
fn windows_of(exe: &str) -> Vec<HWND> {
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback only runs during this call and only pushes into
    // `all`, whose address stays valid for the whole call.
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut all as *mut Vec<HWND> as isize));
    }
    all.into_iter()
        .filter(|&hwnd| is_app_window(hwnd))
        .filter(|&hwnd| {
            process_image(hwnd).is_some_and(|path| {
                path.rsplit('\\')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(exe))
            })
        })
        .collect()
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut Vec<HWND>` passed by `windows_of`.
    let all = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
    all.push(hwnd);
    BOOL(1)
}

fn is_app_window(hwnd: HWND) -> bool {
    // SAFETY: plain queries on a window handle; a stale handle just fails.
    unsafe {
        let visible = IsWindowVisible(hwnd).as_bool();
        let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.0.is_null());
        let tool = (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0) != 0;
        let titled = GetWindowTextLengthW(hwnd) > 0;
        visible && !owned && !tool && titled
    }
}

fn process_image(hwnd: HWND) -> Option<String> {
    let mut pid = 0u32;
    // SAFETY: `pid` outlives the call; the process handle is closed below.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        result.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn close_window(hwnd: HWND) {
    // SAFETY: posting WM_CLOSE is what clicking X does; a stale handle just fails.
    unsafe {
        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

fn is_window(hwnd: HWND) -> bool {
    // SAFETY: plain query on a window handle.
    unsafe { IsWindow(hwnd).as_bool() }
}

fn process_running(exe: &str) -> bool {
    Command::new("tasklist")
        .args(["/NH", "/FI", &format!("IMAGENAME eq {exe}")])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .to_ascii_lowercase()
                .contains(&exe.to_ascii_lowercase())
        })
        .unwrap_or(false)
}

fn windows_build() -> String {
    Command::new("cmd")
        .args(["/C", "ver"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|_| "unknown".to_owned())
}

fn ok(name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        name,
        outcome: Outcome::Ok(detail.into()),
    }
}

fn fail(name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        name,
        outcome: Outcome::Fail(detail.into()),
    }
}

fn report(build: &str, checks: &[Check]) {
    let mut out = format!("Windows build: {build}\n\n");
    for check in checks {
        let (mark, detail) = match &check.outcome {
            Outcome::Ok(d) => ("OK  ", d),
            Outcome::Fail(d) => ("FAIL", d),
            Outcome::Skipped(d) => ("SKIP", d),
        };
        let _ = writeln!(out, "{mark}  {:<45} {detail}", check.name);
    }
    print!("{out}");
    match std::fs::write("warren-spike-report.txt", &out) {
        Ok(()) => println!("\nReport written to warren-spike-report.txt"),
        Err(err) => println!("\nCould not write the report file: {err}"),
    }
}
