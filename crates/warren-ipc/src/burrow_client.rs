//! Switching Burrow's tunnels over its named pipe, on Windows.

use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Shell::{
    AO_NONE, ApplicationActivationManager, IApplicationActivationManager,
};
use windows::core::HSTRING;

use crate::burrow::{Command, Light, Snapshot, TunnelStatus, package_family};
use crate::pipe::{connect, write_line};

const PIPE: &str = r"\\.\pipe\KnausDev.SshTunnelManager";
/// How long Burrow may take to start and open its pipe.
const START_TIMEOUT: Duration = Duration::from_secs(15);

/// Turns a tunnel on or off. Starts Burrow first if it isn't running.
///
/// Turning on waits up to `wait` for the tunnel to come up. A tunnel that is
/// still connecting after that is fine: Burrow keeps trying by itself.
pub fn switch(name: &str, on: bool, wait: Duration) -> io::Result<()> {
    let pipe = match connect(PIPE) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && on => start()?,
        // Nothing to turn off while Burrow is closed.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    let (sender, reports) = mpsc::channel();
    thread::spawn(move || {
        for snapshot in watch(pipe) {
            if sender.send(snapshot).is_err() {
                break;
            }
        }
    });
    // Know the tunnel before switching, so a typo says so.
    let first = reports
        .recv_timeout(START_TIMEOUT)
        .map_err(|_| io::Error::other("Burrow SSH did not answer"))?;
    if find(&first, name).is_none() {
        return Err(io::Error::other(format!(
            "Burrow SSH has no tunnel named “{name}”"
        )));
    }
    write_line(
        &connect(PIPE)?,
        &Command::Switch {
            name: name.to_owned(),
            on,
        },
    )?;
    if !on {
        return Ok(());
    }
    let deadline = Instant::now() + wait;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Ok(snapshot) = reports.recv_timeout(left) else {
            break;
        };
        match find(&snapshot, name).map(|t| (t.light, &t.status)) {
            Some((Light::On | Light::Warning, _)) => return Ok(()),
            Some((Light::Failed, status)) => return Err(io::Error::other(status.clone())),
            _ => {}
        }
    }
    // Still connecting: Burrow keeps trying by itself.
    Ok(())
}

fn find<'a>(snapshot: &'a Snapshot, name: &str) -> Option<&'a TunnelStatus> {
    snapshot.tunnels.iter().find(|t| t.name == name)
}

fn watch(pipe: File) -> impl Iterator<Item = Snapshot> {
    let asked = write_line(&pipe, &Command::Watch).is_ok();
    BufReader::new(pipe)
        .lines()
        .take_while(move |_| asked)
        .map_while(Result::ok)
        .map_while(|line| serde_json::from_str(&line).ok())
}

/// Burrow's reports, the first one at once.
pub fn snapshots() -> io::Result<impl Iterator<Item = Snapshot>> {
    Ok(watch(connect(PIPE)?))
}

/// Starts the installed Burrow without its window and waits for its pipe.
fn start() -> io::Result<File> {
    let family = package_family().ok_or_else(|| io::Error::other("Burrow SSH is not installed"))?;
    let app = HSTRING::from(format!("{family}!App"));
    // SAFETY: plain COM calls with owned arguments. A thread that already
    // joined COM in another mode gets an error from CoInitializeEx, which is
    // fine: COM still works on it.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let manager: IApplicationActivationManager =
            CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)
                .map_err(io::Error::other)?;
        manager
            .ActivateApplication(&app, &HSTRING::from("--hidden"), AO_NONE)
            .map_err(io::Error::other)?;
    }
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match connect(PIPE) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(200));
            }
            result => return result,
        }
    }
}
