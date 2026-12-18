//! Switching and stopping projects through the running tray app, which does
//! the work and shows every step. Starts the app if it isn't running.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{fs, io, thread};

use serde_json::{Value, json};
use warren_ipc::{Command, Snapshot};
use warren_store::Store;

/// How long the app may take to start and answer.
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a switch may take before the assistant hears "still working".
const JOB_TIMEOUT: Duration = Duration::from_secs(180);
/// A job that hasn't shown up as busy after this has finished at once.
const QUICK: Duration = Duration::from_secs(3);

/// What the app shows now, or `None` while it isn't running.
pub fn status() -> Option<Snapshot> {
    let reports = watch().ok()?;
    reports.recv_timeout(Duration::from_secs(5)).ok()
}

pub fn status_json(store: &Store) -> Value {
    match status() {
        Some(snapshot) => json!({
            "running": true,
            "busy": snapshot.busy,
            "projects": snapshot.projects.iter().map(info).collect::<Vec<_>>(),
        }),
        None => {
            let names: Vec<Value> = store
                .catalog()
                .unwrap_or_default()
                .values()
                .map(|p| json!({ "id": p.id, "name": p.name, "status": "Stopped" }))
                .collect();
            json!({ "running": false, "projects": names })
        }
    }
}

fn info(project: &warren_ipc::ProjectInfo) -> Value {
    json!({
        "id": project.id,
        "name": project.name,
        "status": format!("{:?}", project.status),
        "words": project.words,
    })
}

/// Asks the app to switch to or stop `project`, and waits until it is done.
pub fn run(store: &Store, project: &str, stop: bool) -> Result<Value, String> {
    // Only this file: a broken other project must not block switching.
    let known = warren_core::model::ProjectId::new(project)
        .is_ok_and(|id| store.project_file(&id).is_file());
    if !known {
        return Err(format!("there is no project `{project}`"));
    }
    let reports = match watch() {
        Ok(reports) => reports,
        Err(e) if e.kind() == io::ErrorKind::NotFound => start_app()?,
        Err(e) => return Err(format!("Warren does not answer: {e}")),
    };
    // The first report is the state before the command. While Warren works
    // on something else it would ignore the command.
    let before = reports
        .recv_timeout(START_TIMEOUT)
        .map_err(|_| "Warren does not answer".to_owned())?;
    if let Some(other) = before.busy {
        return Err(format!(
            "Warren is busy with `{other}` right now. Try again when it is done."
        ));
    }
    let command = if stop {
        Command::Stop {
            project: project.to_owned(),
        }
    } else {
        Command::Switch {
            project: project.to_owned(),
        }
    };
    warren_ipc::send(&command).map_err(|e| format!("Warren does not answer: {e}"))?;

    let started = Instant::now();
    let mut seen_busy = false;
    let mut last = None;
    while started.elapsed() < JOB_TIMEOUT {
        match reports.recv_timeout(Duration::from_millis(500)) {
            Ok(snapshot) => {
                let busy = snapshot.busy.as_deref() == Some(project);
                seen_busy |= busy;
                let done = !busy && seen_busy;
                last = Some(snapshot);
                if done {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) if !seen_busy && started.elapsed() > QUICK => {
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("Warren stopped answering".into());
            }
        }
    }
    let snapshot = last.or_else(status).unwrap_or_default();
    let still_working = snapshot.busy.as_deref() == Some(project);
    let project = snapshot.projects.iter().find(|p| p.id == project);
    Ok(json!({
        "done": !still_working,
        "project": project.map(info),
        "note": if still_working {
            "Still working. Check again with workspace_status."
        } else {
            "Warren's window shows the details of any problem."
        },
    }))
}

/// Reports from the app, on a channel so waiting can time out.
fn watch() -> io::Result<Receiver<Snapshot>> {
    let snapshots = warren_ipc::watch()?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for snapshot in snapshots {
            if sender.send(snapshot).is_err() {
                break;
            }
        }
    });
    Ok(receiver)
}

/// Starts the installed app outside the assistant's package and waits for
/// its pipe.
fn start_app() -> Result<Receiver<Snapshot>, String> {
    let exe = app_path().ok_or(
        "Warren is not running and has not been started on this computer yet. \
         Ask the user to start Warren once.",
    )?;
    warren_ipc::launch::start_hidden(&exe)
        .map_err(|e| format!("can't start {}: {e}", exe.display()))?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match watch() {
            Ok(reports) => return Ok(reports),
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(250)),
            Err(e) => return Err(format!("Warren started but does not answer: {e}")),
        }
    }
}

/// The app writes down where it is every time it starts. An assistant's
/// copy of the program (a Claude Desktop extension) is not the app.
fn app_path() -> Option<PathBuf> {
    let text = fs::read_to_string(warren_store::app_path_file()).ok()?;
    let path = PathBuf::from(text.trim());
    path.is_file().then_some(path)
}
