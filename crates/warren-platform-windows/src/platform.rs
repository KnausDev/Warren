//! [`WindowsPlatform`]: the real system behind Warren's executor.

use std::collections::{BTreeMap, BTreeSet};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use warren_core::exec::Platform;
use warren_core::model::{Action, ActionKind, Host, Shutdown, WhenLeaving};
use warren_core::plan::UndoReason;
use warren_core::state::{Listener, ProcessIdentity, Resource, World};
use windows::core::GUID;
use winvd::Desktop;

use crate::error::PlatformError;
use crate::parse;
use crate::run::{self, CREATE_NO_WINDOW};
use crate::shell;
use crate::win32::{self, AppWindow, RegistryRoot};

/// How long to wait for an app's window to appear.
const WINDOW_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a window gets to close before a forced shutdown ends the process.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// Docker Compose may pull images; give it time.
const COMPOSE_TIMEOUT: Duration = Duration::from_secs(300);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a tunnel may take to come up before Warren moves on.
const TUNNEL_TIMEOUT: Duration = Duration::from_secs(10);
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(15);

/// The Windows platform. Holds no state of its own: everything Warren needs
/// to remember is in [`warren_core::state::State`].
#[derive(Debug, Default)]
pub struct WindowsPlatform;

impl WindowsPlatform {
    pub fn new() -> Self {
        Self
    }

    /// How a running action is doing: its containers and its `health_url`.
    /// `None` when there is nothing to check. Slow: runs commands, maybe
    /// over SSH, so call it off the UI thread.
    pub fn health(&self, action: &Action) -> Option<parse::Health> {
        crate::health::check(action)
    }

    /// Connects to another computer and says what it found. Slow.
    pub fn check_host(&self, host: &Host) -> Result<String, String> {
        crate::health::check_host(host)
    }

    /// The id of the desktop the user is on, in the same form as
    /// [`Platform::ensure_desktop`] returns.
    pub fn current_desktop(&self) -> Option<String> {
        let desktop = winvd::get_current_desktop().ok()?;
        desktop.get_id().ok().map(desktop_id_text)
    }

    /// The program in focus: full path, and app ID for a Store app.
    pub fn focused_program(&self) -> Option<(String, Option<String>)> {
        win32::focused_program()
    }

    /// Minutes local time is ahead of UTC right now.
    pub fn utc_offset_minutes(&self) -> i32 {
        win32::utc_offset_minutes()
    }

    /// Whether a meeting or call seems to be on: some app uses the
    /// microphone or the camera.
    pub fn microphone_or_camera_in_use(&self) -> bool {
        win32::microphone_or_camera_in_use()
    }

    /// Seconds since the last key press or mouse move.
    pub fn idle_seconds(&self) -> u64 {
        win32::idle_seconds()
    }

    /// Every desktop's id, in Windows' order.
    pub fn desktops(&self) -> Vec<String> {
        winvd::get_desktops()
            .map(|all| {
                all.iter()
                    .filter_map(|d| d.get_id().ok().map(desktop_id_text))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Shows another desktop.
    pub fn switch_to(&self, desktop: &str) -> Result<(), PlatformError> {
        WindowsPlatform::new().go_to_desktop(desktop)
    }

    /// App windows the user sees on the desktop they are on, except
    /// Warren's own.
    pub fn windows_here(&self) -> Vec<win32::ShownWindow> {
        let me = std::process::id();
        win32::shown_windows()
            .into_iter()
            .filter(|w| w.process.pid != me)
            .collect()
    }

    /// Path of the browser that opens https links.
    pub fn default_browser(&self) -> Option<String> {
        default_browser()
    }

    /// Something running that is likely to work against Warren, in words.
    pub fn conflicts(&self) -> Option<String> {
        let running = win32::running_programs();
        parse::window_manager_warning(running.iter().map(String::as_str))
    }
}

impl Platform for WindowsPlatform {
    type Error = PlatformError;

    fn ensure_desktop(
        &mut self,
        name: &str,
        existing: Option<&str>,
    ) -> Result<String, PlatformError> {
        if let Some(id) = existing.and_then(parse_desktop_id)
            && desktop_exists(id)?
        {
            return Ok(desktop_id_text(id));
        }
        let desktop = winvd::create_desktop().map_err(desktop_error("create a desktop"))?;
        // A missing name is cosmetic; the desktop still works.
        let _ = desktop.set_name(name);
        let id = desktop
            .get_id()
            .map_err(desktop_error("read the new desktop's id"))?;
        Ok(desktop_id_text(id))
    }

    fn go_to_desktop(&mut self, desktop: &str) -> Result<(), PlatformError> {
        let id = parse_desktop_id(desktop)
            .ok_or_else(|| PlatformError::Desktop(format!("`{desktop}` is not a desktop id")))?;
        if !desktop_exists(id)? {
            return Err(PlatformError::Desktop(
                "the project's desktop was closed".into(),
            ));
        }
        winvd::switch_desktop(Desktop::from(id)).map_err(desktop_error("switch desktops"))
    }

    fn remove_desktop(&mut self, desktop: &str) -> Result<(), PlatformError> {
        let Some(id) = parse_desktop_id(desktop) else {
            return Ok(());
        };
        let desktops = winvd::get_desktops().map_err(desktop_error("list desktops"))?;
        let ids: Vec<GUID> = desktops.iter().filter_map(|d| d.get_id().ok()).collect();
        if !ids.contains(&id) {
            return Ok(());
        }
        // Windows still open there move to the fallback desktop, so nothing
        // the user has open is lost.
        let Some(fallback) = ids.iter().find(|other| **other != id) else {
            return Err(PlatformError::Desktop(
                "cannot remove the only desktop".into(),
            ));
        };
        winvd::remove_desktop(Desktop::from(id), Desktop::from(*fallback))
            .map_err(desktop_error("remove the desktop"))
    }

    fn apply(
        &mut self,
        action: &Action,
        desktop: Option<&str>,
    ) -> Result<Vec<Resource>, PlatformError> {
        let target = desktop.and_then(parse_desktop_id);
        let resources = match &action.kind {
            ActionKind::App { program, args } => open_app(program, args, &action.env, target)?,
            ActionKind::Website { url } => open_website(url, target)?,
            ActionKind::SteamGame { app_id } => {
                shell_open(&format!("steam://rungameid/{app_id}"))?;
                Vec::new()
            }
            ActionKind::Open { path } => open_path(path, target)?,
            ActionKind::Tunnel { name } => {
                warren_ipc::burrow_pipe::switch(name, true, TUNNEL_TIMEOUT)
                    .map_err(|e| PlatformError::Tunnel(e.to_string()))?;
                vec![Resource::Tunnel { name: name.clone() }]
            }
            ActionKind::Compose { dir } => {
                let script = action
                    .start_command
                    .as_deref()
                    .unwrap_or("docker compose up -d");
                run::shell_with(
                    &action.host,
                    script,
                    Some(dir),
                    &action.env,
                    "starting the containers",
                    COMPOSE_TIMEOUT,
                )?;
                let resources = vec![Resource::Compose {
                    host: action.host.clone(),
                    compose_project: parse::compose_project_name(dir),
                }];
                if let Err(err) = crate::health::wait_for_containers(&action.host, dir) {
                    // The switch records nothing for a failed action, so
                    // stop what did start rather than leave it running
                    // untracked. Stopped containers keep their logs.
                    let stop = action
                        .stop_command
                        .as_deref()
                        .unwrap_or("docker compose stop");
                    let _ = run::shell_with(
                        &action.host,
                        stop,
                        Some(dir),
                        &action.env,
                        "stopping the containers",
                        COMPOSE_TIMEOUT,
                    );
                    return Err(err);
                }
                resources
            }
            ActionKind::Command { run } => {
                run::shell_with(
                    &action.host,
                    run,
                    None,
                    &action.env,
                    "the command",
                    COMMAND_TIMEOUT,
                )?;
                Vec::new()
            }
            ActionKind::Service { run, dir } => {
                crate::service::start(&action.host, run, dir.as_deref(), &action.env)?
            }
        };
        // A single-instance app may have pulled focus to another desktop.
        if let Some(id) = target {
            let _ = winvd::switch_desktop(Desktop::from(id));
        }
        Ok(resources)
    }

    fn undo(
        &mut self,
        action: &Action,
        resources: &[Resource],
        reason: &UndoReason,
    ) -> Result<(), PlatformError> {
        match &action.kind {
            ActionKind::App { .. }
            | ActionKind::Website { .. }
            | ActionKind::SteamGame { .. }
            | ActionKind::Open { .. } => {
                close_windows(resources, action.shutdown);
                Ok(())
            }
            ActionKind::Tunnel { name } => {
                warren_ipc::burrow_pipe::switch(name, false, TUNNEL_TIMEOUT)
                    .map_err(|e| PlatformError::Tunnel(e.to_string()))
            }
            ActionKind::Compose { dir } => {
                let remove = matches!(action.when_leaving, WhenLeaving::Remove);
                let script = match (&action.stop_command, remove) {
                    (Some(custom), _) => custom.as_str(),
                    (None, true) => "docker compose down",
                    (None, false) => "docker compose stop",
                };
                let what = match reason {
                    UndoReason::PortNeeded { port, .. } => format!("freeing port {port}"),
                    _ => "stopping the containers".to_owned(),
                };
                run::shell_with(
                    &action.host,
                    script,
                    Some(dir),
                    &action.env,
                    &what,
                    COMPOSE_TIMEOUT,
                )
                .map(|_| ())
            }
            ActionKind::Service { .. } => {
                crate::service::stop(resources);
                Ok(())
            }
            ActionKind::Command { .. } => match &action.stop_command {
                Some(stop) => run::shell_with(
                    &action.host,
                    stop,
                    None,
                    &action.env,
                    "the stop command",
                    COMMAND_TIMEOUT,
                )
                .map(|_| ()),
                None => Ok(()),
            },
        }
    }

    fn is_alive(&mut self, resource: &Resource) -> bool {
        match resource {
            Resource::Process {
                host: Host::Local,
                process,
            } => win32::process_alive(process),
            Resource::Window {
                process, window, ..
            } => win32::window_alive(*window, process),
            // Checking other computers on every refresh would be slow and
            // would turn a network hiccup into "closed by user".
            Resource::Process { .. } | Resource::Compose { .. } | Resource::Tunnel { .. } => true,
        }
    }

    fn snapshot(&mut self, hosts: &BTreeSet<Host>) -> Result<World, PlatformError> {
        let mut world = World::default();
        for host in hosts {
            let ports = match host {
                Host::Local => local_ports(),
                Host::Ssh(_) => remote_ports(host)?,
            };
            world.ports.insert(host.clone(), ports);
        }
        Ok(world)
    }
}

// ---- desktops -------------------------------------------------------------

fn desktop_error(what: &'static str) -> impl Fn(winvd::Error) -> PlatformError {
    move |err| PlatformError::Desktop(format!("could not {what} ({err:?})"))
}

fn desktop_id_text(id: GUID) -> String {
    format!("{:032x}", id.to_u128())
}

fn parse_desktop_id(text: &str) -> Option<GUID> {
    u128::from_str_radix(text, 16).ok().map(GUID::from_u128)
}

fn desktop_exists(id: GUID) -> Result<bool, PlatformError> {
    let desktops = winvd::get_desktops().map_err(desktop_error("list desktops"))?;
    Ok(desktops
        .iter()
        .any(|d| d.get_id().is_ok_and(|other| other == id)))
}

fn move_to(window: &AppWindow, target: Option<GUID>) {
    let Some(id) = target else { return };
    let hwnd = win32::hwnd(window.handle);
    if !winvd::is_window_on_desktop(Desktop::from(id), hwnd).unwrap_or(false) {
        let _ = winvd::move_window_to_desktop(Desktop::from(id), &hwnd);
    }
}

// ---- apps and windows -----------------------------------------------------

/// Starts an app and waits for its window. If no new window appears (a
/// single-instance app that only brought its existing window forward), the
/// existing window is moved to the project's desktop and recorded as
/// adopted, so Warren never closes it.
fn open_app(
    program: &str,
    args: &[String],
    env: &BTreeMap<String, String>,
    target: Option<GUID>,
) -> Result<Vec<Resource>, PlatformError> {
    if let Some(app_id) = parse::store_app_id(program) {
        return open_store_app(program, app_id, args, target);
    }
    let exe = parse::window_exe(&parse::exe_name(program)).to_owned();
    // Already open where the project lives: use that window instead of a
    // second copy. Only without arguments, which could ask for something
    // the open window does not show (another folder, another tab).
    if args.is_empty()
        && let Some(window) = already_open(&exe, target)
    {
        win32::activate(window.handle);
        return Ok(vec![Resource::Window {
            process: window.process,
            window: window.handle,
            adopted: true,
        }]);
    }
    let program_path = run::expand_home(program);
    let before = handles(&win32::app_windows());
    let child = Command::new(&program_path)
        .args(args)
        .envs(env)
        .spawn()
        .map_err(|source| PlatformError::Launch {
            program: program.to_owned(),
            source,
        })?;
    let child_process = win32::process_info(child.id()).map(|(identity, _)| identity);

    let mut resources = Vec::new();
    if let Some(window) = wait_for_window(&before, child_process.map(|p| p.pid), Some(&exe), false)
    {
        move_to(&window, target);
        win32::activate(window.handle);
        resources.push(Resource::Window {
            process: window.process,
            window: window.handle,
            adopted: false,
        });
    } else if !child_process.as_ref().is_some_and(win32::process_alive)
        && win32::app_windows().iter().any(|w| w.exe == exe)
    {
        // A single-window app handed the request to its open window, which
        // stays on the desktop the user left it on.
        return Err(PlatformError::SingleWindow(
            parse::file_name(program).to_owned(),
        ));
    }
    // The process Warren started, if it is still running (a launcher that
    // handed off to another process has already exited).
    if let Some(process) = child_process.filter(win32::process_alive) {
        resources.push(Resource::Process {
            host: Host::Local,
            process,
        });
    }
    if resources.is_empty() {
        return Err(PlatformError::NoWindow(program.to_owned()));
    }
    Ok(resources)
}

/// A window of `exe` on the project's desktop, or on the current desktop
/// when the project has none. Windows pinned to every desktop don't count.
/// Starts a Store app by its app ID. Its window belongs to the process
/// Windows reports, which Warren did not start itself, so only the window
/// is recorded.
fn open_store_app(
    program: &str,
    app_id: &str,
    args: &[String],
    target: Option<GUID>,
) -> Result<Vec<Resource>, PlatformError> {
    let ours = |window: &AppWindow| {
        win32::app_id(window.process.pid).is_some_and(|id| id.eq_ignore_ascii_case(app_id))
    };
    if args.is_empty()
        && let Some(window) = open_on(target, ours)
    {
        win32::activate(window.handle);
        return Ok(vec![Resource::Window {
            process: window.process,
            window: window.handle,
            adopted: true,
        }]);
    }
    let before = handles(&win32::app_windows());
    let pid = shell::start_store_app(app_id, args).map_err(|e| PlatformError::Launch {
        program: program.to_owned(),
        source: std::io::Error::other(e.message()),
    })?;
    let window = wait_for_window(&before, Some(pid), None, false).or_else(|| {
        win32::app_windows()
            .into_iter()
            .find(|w| !before.contains(&w.handle) && ours(w))
    });
    let Some(window) = window else {
        // A single-window app (Claude, say) only brings its open window to
        // the front. That window belongs where the user left it.
        let name = parse::store_app_name(app_id);
        return Err(if win32::app_windows().iter().any(ours) {
            PlatformError::SingleWindow(name)
        } else {
            PlatformError::NoWindow(name)
        });
    };
    move_to(&window, target);
    win32::activate(window.handle);
    Ok(vec![Resource::Window {
        process: window.process,
        window: window.handle,
        adopted: false,
    }])
}

fn already_open(exe: &str, target: Option<GUID>) -> Option<AppWindow> {
    open_on(target, |window| window.exe == exe)
}

/// The first app window on the target desktop (or the current one) that
/// `wanted` picks.
fn open_on(target: Option<GUID>, wanted: impl Fn(&AppWindow) -> bool) -> Option<AppWindow> {
    win32::app_windows().into_iter().find(|window| {
        let hwnd = win32::hwnd(window.handle);
        wanted(window)
            && !winvd::is_pinned_window(hwnd).unwrap_or(false)
            && match target {
                Some(id) => winvd::is_window_on_desktop(Desktop::from(id), hwnd).unwrap_or(false),
                None => winvd::is_window_on_current_desktop(hwnd).unwrap_or(false),
            }
    })
}

/// Opens a URL in a new window of the default browser. Only the window is
/// recorded, never the browser process: it usually serves other windows too.
fn open_website(url: &str, target: Option<GUID>) -> Result<Vec<Resource>, PlatformError> {
    let browser = default_browser().ok_or(PlatformError::NoBrowser)?;
    let before = handles(&win32::app_windows());
    Command::new(&browser)
        .args(parse::new_window_args(&browser, url))
        .spawn()
        .map_err(|source| PlatformError::Launch {
            program: browser.clone(),
            source,
        })?;
    let exe = parse::exe_name(&browser);
    let window = wait_for_window(&before, None, Some(&exe), false)
        .ok_or_else(|| PlatformError::NoWindow(parse::file_name(&browser).to_owned()))?;
    move_to(&window, target);
    Ok(vec![Resource::Window {
        process: window.process,
        window: window.handle,
        adopted: false,
    }])
}

/// Opens a file or folder with its default app and records the new window.
fn open_path(path: &str, target: Option<GUID>) -> Result<Vec<Resource>, PlatformError> {
    let path = run::expand_home(path);
    if !std::path::Path::new(&path).exists() {
        return Err(PlatformError::Command {
            what: "opening".into(),
            detail: format!("{path} does not exist"),
        });
    }
    let before = handles(&win32::app_windows());
    shell_open(&path)?;
    let folder = std::path::Path::new(&path).is_dir();
    let exe = folder.then_some("explorer.exe");
    let window = wait_for_window(&before, None, exe, !folder)
        .ok_or_else(|| PlatformError::NoWindow(path.clone()))?;
    move_to(&window, target);
    Ok(vec![Resource::Window {
        process: window.process,
        window: window.handle,
        adopted: false,
    }])
}

/// Hands a path or URL to Windows, like double-clicking it.
fn shell_open(target: &str) -> Result<(), PlatformError> {
    // `start` treats the first quoted argument as a title, hence the "".
    let mut command = Command::new("cmd");
    command
        .arg("/D")
        .arg("/C")
        .raw_arg(format!("start \"\" \"{}\"", target.replace('"', "")))
        .creation_flags(CREATE_NO_WINDOW);
    run::run(
        &mut command,
        &format!("opening {target}"),
        Duration::from_secs(10),
    )
    .map(|_| ())
}

fn handles(windows: &[AppWindow]) -> BTreeSet<u64> {
    windows.iter().map(|w| w.handle).collect()
}

/// Waits for a window that was not there before. Prefers the started
/// process, then the expected executable, then (if `any`) any new window.
fn wait_for_window(
    before: &BTreeSet<u64>,
    pid: Option<u32>,
    exe: Option<&str>,
    any: bool,
) -> Option<AppWindow> {
    let deadline = Instant::now() + WINDOW_TIMEOUT;
    loop {
        let new: Vec<AppWindow> = win32::app_windows()
            .into_iter()
            .filter(|w| !before.contains(&w.handle))
            .collect();
        let found = new
            .iter()
            .find(|w| Some(w.process.pid) == pid)
            .or_else(|| new.iter().find(|w| Some(w.exe.as_str()) == exe))
            .or_else(|| if any { new.first() } else { None });
        if let Some(window) = found {
            return Some(window.clone());
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(200));
    }
}

/// Closes the windows Warren opened. With a forced shutdown, processes that
/// Warren itself started and that are still running after the timeout are
/// ended. Adopted windows and processes Warren did not start are never
/// touched.
fn close_windows(resources: &[Resource], shutdown: Shutdown) {
    let windows: Vec<(u64, ProcessIdentity)> = resources
        .iter()
        .filter_map(|r| match r {
            Resource::Window {
                process,
                window,
                adopted: false,
            } => Some((*window, *process)),
            _ => None,
        })
        .collect();
    let started: Vec<ProcessIdentity> = resources
        .iter()
        .filter_map(|r| match r {
            Resource::Process {
                host: Host::Local,
                process,
            } => Some(*process),
            _ => None,
        })
        .collect();

    for (window, process) in &windows {
        if win32::window_alive(*window, process) {
            win32::request_close(*window);
        }
    }
    if shutdown == Shutdown::Graceful {
        return;
    }
    let deadline = Instant::now() + CLOSE_TIMEOUT;
    while Instant::now() < deadline && started.iter().any(win32::process_alive) {
        thread::sleep(Duration::from_millis(200));
    }
    for process in &started {
        win32::terminate(process);
    }
}

// ---- default browser ------------------------------------------------------

/// Path of the default browser for https links.
fn default_browser() -> Option<String> {
    let prog_id = win32::registry_string(
        RegistryRoot::CurrentUser,
        r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
        Some("ProgId"),
    )?;
    let command = win32::registry_string(
        RegistryRoot::ClassesRoot,
        &format!(r"{prog_id}\shell\open\command"),
        None,
    )?;
    parse::command_program(&command)
}

// ---- ports ----------------------------------------------------------------

fn local_ports() -> BTreeMap<u16, Listener> {
    let mut names: BTreeMap<u32, Option<(ProcessIdentity, String)>> = BTreeMap::new();
    let parents = win32::parent_pids();
    let mut ports: BTreeMap<u16, Listener> = win32::listening_ports()
        .into_iter()
        .map(|(port, pid)| {
            let (process, process_name) = names
                .entry(pid)
                .or_insert_with(|| win32::process_info(pid))
                .clone()
                .unwrap_or((ProcessIdentity { pid, started: 0 }, format!("PID {pid}")));
            (
                port,
                Listener {
                    process,
                    process_name,
                    compose_project: None,
                    ancestors: win32::ancestors(process, &parents),
                },
            )
        })
        .collect();

    // Docker Desktop publishes container ports from its own backend
    // process; `docker ps` says which Compose project they belong to.
    let mut docker = Command::new("docker");
    docker.args([
        "ps",
        "--format",
        "{{.Label \"com.docker.compose.project\"}}|{{.Ports}}",
    ]);
    if let Ok(output) = run::run(&mut docker, "docker ps", SNAPSHOT_TIMEOUT) {
        for line in output.stdout.lines() {
            for (project, port) in parse::parse_docker_ps_line(line) {
                if let Some(listener) = ports.get_mut(&port) {
                    listener.compose_project = project;
                }
            }
        }
    }
    ports
}

fn remote_ports(host: &Host) -> Result<BTreeMap<u16, Listener>, PlatformError> {
    let output = run::shell(
        host,
        &parse::remote_snapshot_script(),
        None,
        &format!("checking ports on {host}"),
        SNAPSHOT_TIMEOUT,
    )?;
    Ok(parse::parse_remote_snapshot(&output.stdout)
        .into_iter()
        .map(|(port, l)| {
            let listener = Listener {
                process: ProcessIdentity {
                    pid: l.pid,
                    started: 0,
                },
                process_name: l.process_name,
                compose_project: l.compose_project,
                ancestors: Vec::new(),
            };
            (port, listener)
        })
        .collect())
}
