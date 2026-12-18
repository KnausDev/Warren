//! Running commands on this PC or over SSH, always with a timeout and never
//! with a console window popping up.

use std::collections::BTreeMap;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use warren_core::model::Host;

use crate::error::PlatformError;
use crate::parse::{REMOTE_PATH_PREFIX, tail};

/// `CREATE_NO_WINDOW`: console programs get no visible console.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Seconds an SSH connection may take before giving up.
const SSH_CONNECT_TIMEOUT: u64 = 5;

/// Output of a finished command.
pub struct Output {
    pub stdout: String,
}

/// Runs a shell command on `host`: `cmd /C` here, the login shell over SSH
/// there. `dir` is the working folder, if any. Fails on a non-zero exit,
/// with the last lines of the error output in the message.
pub fn shell(
    host: &Host,
    script: &str,
    dir: Option<&str>,
    what: &str,
    timeout: Duration,
) -> Result<Output, PlatformError> {
    shell_with(host, script, dir, &BTreeMap::new(), what, timeout)
}

/// [`shell`] with the project's environment variables.
pub fn shell_with(
    host: &Host,
    script: &str,
    dir: Option<&str>,
    env: &BTreeMap<String, String>,
    what: &str,
    timeout: Duration,
) -> Result<Output, PlatformError> {
    let mut command = match host {
        Host::Local => {
            let mut command = Command::new("cmd");
            command.arg("/D").arg("/C").raw_arg(script).envs(env);
            if let Some(dir) = dir {
                command.current_dir(expand_home(dir));
            }
            command
        }
        Host::Ssh(alias) => {
            let exports = crate::parse::export_env(env);
            let remote = match dir {
                Some(dir) => format!(
                    "{REMOTE_PATH_PREFIX} {exports} cd {} && {script}",
                    crate::parse::shell_dir(dir)
                ),
                None => format!("{REMOTE_PATH_PREFIX} {exports} {script}"),
            };
            let mut command = Command::new("ssh");
            command
                .args(["-o", "BatchMode=yes", "-o"])
                .arg(format!("ConnectTimeout={SSH_CONNECT_TIMEOUT}"))
                .arg("--")
                .arg(alias)
                .arg(remote);
            command
        }
    };
    run(&mut command, what, timeout)
}

/// Runs a prepared command with a timeout and collects its output.
pub fn run(command: &mut Command, what: &str, timeout: Duration) -> Result<Output, PlatformError> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|source| PlatformError::Launch {
            program: what.to_owned(),
            source,
        })?;

    // Read both pipes on their own threads so a chatty command never blocks
    // on a full pipe while we wait for it.
    let stdout = child.stdout.take().map(reader);
    let stderr = child.stderr.take().map(reader);

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                // Only our own child, by handle, so this never hits anything else.
                let _ = child.kill();
                let _ = child.wait();
                return Err(PlatformError::Timeout {
                    what: what.to_owned(),
                    seconds: timeout.as_secs(),
                });
            }
            Err(err) => {
                return Err(PlatformError::Command {
                    what: what.to_owned(),
                    detail: err.to_string(),
                });
            }
        }
    };
    let stdout = stdout.map(join).unwrap_or_default();
    let stderr = stderr.map(join).unwrap_or_default();
    if status.success() {
        Ok(Output { stdout })
    } else {
        let detail = match tail(&stderr, 3) {
            text if text.is_empty() => tail(&stdout, 3),
            text => text,
        };
        let detail = if detail.is_empty() {
            format!("exit code {}", status.code().unwrap_or(-1))
        } else {
            detail
        };
        Err(PlatformError::Command {
            what: what.to_owned(),
            detail,
        })
    }
}

fn reader(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

fn join(handle: thread::JoinHandle<String>) -> String {
    handle.join().unwrap_or_default()
}

/// `~\x` or `~/x` to the user's profile folder.
pub fn expand_home(path: &str) -> String {
    let rest = path.strip_prefix("~\\").or_else(|| path.strip_prefix("~/"));
    match (path, rest, std::env::var("USERPROFILE")) {
        ("~", _, Ok(home)) => home,
        (_, Some(rest), Ok(home)) => format!("{home}\\{}", rest.replace('/', "\\")),
        _ => path.to_owned(),
    }
}
