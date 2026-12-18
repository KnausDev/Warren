//! Services: commands that keep running while their project is open, such
//! as a dev server or a queue worker.
//!
//! Each service runs in its own Windows job object, so stopping it ends the
//! command and everything it started (a `cmd` that runs `npm` that runs
//! `node`). When Warren was restarted in between and no longer holds the
//! job, it ends the process tree instead. A service on another computer runs
//! through `ssh -tt`: ending that ssh closes the remote terminal, which ends
//! the remote command.

use std::collections::HashMap;
use std::fs::File;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use warren_core::model::Host;
use warren_core::state::{ProcessIdentity, Resource};
use windows::Win32::Foundation::HANDLE;

use crate::error::PlatformError;
use crate::parse::{REMOTE_PATH_PREFIX, shell_dir, tail};
use crate::run::{CREATE_NO_WINDOW, expand_home};
use crate::win32::{self, Job};

/// How long a service must keep running to count as started.
const SETTLE: Duration = Duration::from_secs(2);

/// Jobs of the services this Warren started, by the PID of their process.
fn jobs() -> &'static Mutex<HashMap<u32, Job>> {
    static JOBS: OnceLock<Mutex<HashMap<u32, Job>>> = OnceLock::new();
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Starts `run` in `dir` on `host` and keeps it running. Its output goes to
/// a log file. Fails when it ends within the first seconds.
pub fn start(
    host: &Host,
    run: &str,
    dir: Option<&str>,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<Resource>, PlatformError> {
    let what = format!("the service `{run}`");
    let log_path = log_file(run, dir);
    let log = File::create(&log_path).map_err(|source| PlatformError::Launch {
        program: what.clone(),
        source,
    })?;
    let log_err = log.try_clone().map_err(|source| PlatformError::Launch {
        program: what.clone(),
        source,
    })?;

    let mut command = match host {
        Host::Local => {
            let mut command = Command::new("cmd");
            command.arg("/D").arg("/C").raw_arg(run).envs(env);
            if let Some(dir) = dir {
                command.current_dir(expand_home(dir));
            }
            command
        }
        Host::Ssh(alias) => {
            let exports = crate::parse::export_env(env);
            let remote = match dir {
                Some(dir) => format!(
                    "{REMOTE_PATH_PREFIX} {exports} cd {} && {run}",
                    shell_dir(dir)
                ),
                None => format!("{REMOTE_PATH_PREFIX} {exports} {run}"),
            };
            let mut command = Command::new("ssh");
            // -tt: a terminal on the other side, so the command ends when
            // this ssh does.
            command
                .args(["-tt", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "--"])
                .arg(alias)
                .arg(remote);
            command
        }
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|source| PlatformError::Launch {
            program: what.clone(),
            source,
        })?;
    let pid = child.id();
    // The child handle from std has full access, which a job needs.
    let handle = HANDLE(child.as_raw_handle());
    if let Some(job) = Job::around(handle)
        && let Ok(mut jobs) = jobs().lock()
    {
        jobs.insert(pid, job);
    }
    let identity = win32::process_info(pid).map(|(identity, _)| identity);

    let deadline = Instant::now() + SETTLE;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            forget(pid);
            let output = std::fs::read_to_string(&log_path).unwrap_or_default();
            let code = status
                .code()
                .map_or_else(|| "no exit code".to_owned(), |c| format!("exit code {c}"));
            let last = tail(&output, 4);
            let detail = if last.is_empty() {
                format!("it ended right away ({code})")
            } else {
                format!("it ended right away ({code}): {last}")
            };
            return Err(PlatformError::Command { what, detail });
        }
        thread::sleep(Duration::from_millis(100));
    }
    let Some(process) = identity else {
        return Err(PlatformError::Command {
            what,
            detail: "it started, but Warren could not keep track of it".to_owned(),
        });
    };
    // Recorded as a process on this PC even for a remote service: the
    // local ssh is what Warren ends.
    Ok(vec![Resource::Process {
        host: Host::Local,
        process,
    }])
}

/// Ends a service and everything it started.
pub fn stop(resources: &[Resource]) {
    for resource in resources {
        let Resource::Process {
            host: Host::Local,
            process,
        } = resource
        else {
            continue;
        };
        stop_one(process);
    }
}

fn stop_one(process: &ProcessIdentity) {
    let job = jobs()
        .lock()
        .ok()
        .and_then(|mut jobs| jobs.remove(&process.pid));
    match job {
        // Only while the PID still belongs to the service.
        Some(job) if win32::process_alive(process) => {
            if !job.terminate() {
                win32::terminate_tree(process);
            }
        }
        Some(_) => {}
        None => win32::terminate_tree(process),
    }
}

fn forget(pid: u32) {
    if let Ok(mut jobs) = jobs().lock() {
        jobs.remove(&pid);
    }
}

/// Where a service's output goes: one file per command, replaced on each
/// start, e.g. `~/.config/warren/logs/npm-run-dev.log`.
pub fn log_file(run: &str, dir: Option<&str>) -> PathBuf {
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".to_owned());
    let folder = PathBuf::from(home)
        .join(".config")
        .join("warren")
        .join("logs");
    let _ = std::fs::create_dir_all(&folder);
    folder.join(format!("{}.log", crate::parse::log_name(run, dir)))
}
