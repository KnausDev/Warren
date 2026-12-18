//! The named pipe, on Windows.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use windows::Win32::Foundation::{
    ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::core::{HRESULT, HSTRING, w};

use crate::{Command, Snapshot};

const PIPE: &str = if cfg!(test) {
    r"\\.\pipe\Warren.Test"
} else if cfg!(debug_assertions) {
    // Doesn't meet the copy in daily use.
    r"\\.\pipe\Warren.Debug"
} else {
    r"\\.\pipe\Warren"
};
/// Longer than any command, so nobody can fill our memory.
const MAX_COMMAND: u64 = 64 * 1024;

/// The app's side of the pipe.
pub struct Server {
    hub: Sender<ToHub>,
}

enum ToHub {
    Publish(Snapshot),
    Watcher(Sender<Snapshot>),
}

impl Server {
    /// Commands other than [`Command::Watch`] go to `on_command`.
    pub fn start(on_command: impl Fn(Command) + Send + Sync + 'static) -> io::Result<Self> {
        let first = create_pipe(true)?;
        let (hub, inbox) = mpsc::channel();
        thread::spawn(move || run_hub(&inbox));
        let to_hub = hub.clone();
        thread::spawn(move || {
            let _ = accept(first, &to_hub, &Arc::new(on_command));
        });
        Ok(Self { hub })
    }

    /// Tells everyone who watches, unless nothing changed.
    pub fn publish(&self, snapshot: Snapshot) {
        // Fails only while the app shuts down.
        let _ = self.hub.send(ToHub::Publish(snapshot));
    }
}

/// Remembers the latest snapshot and passes changes to all watchers.
fn run_hub(inbox: &Receiver<ToHub>) {
    let mut latest = Snapshot::default();
    let mut watchers: Vec<Sender<Snapshot>> = Vec::new();
    for message in inbox {
        match message {
            ToHub::Publish(snapshot) if snapshot != latest => {
                watchers.retain(|watcher| watcher.send(snapshot.clone()).is_ok());
                latest = snapshot;
            }
            ToHub::Publish(_) => {}
            ToHub::Watcher(watcher) => {
                if watcher.send(latest.clone()).is_ok() {
                    watchers.push(watcher);
                }
            }
        }
    }
}

fn accept<F>(first: File, hub: &Sender<ToHub>, on_command: &Arc<F>) -> io::Result<()>
where
    F: Fn(Command) + Send + Sync + 'static,
{
    let mut pipe = first;
    loop {
        // SAFETY: `pipe` is an open pipe handle for the whole call.
        let connected = unsafe { ConnectNamedPipe(HANDLE(pipe.as_raw_handle()), None) };
        // The next client needs its own instance, ready before we serve this one.
        let client = std::mem::replace(&mut pipe, create_pipe(false)?);
        let is_connected = connected.is_ok()
            || connected.is_err_and(|e| e.code() == HRESULT::from(ERROR_PIPE_CONNECTED));
        if !is_connected {
            continue;
        }
        let (hub, on_command) = (hub.clone(), on_command.clone());
        // An error means the client is gone, which is its own business.
        thread::spawn(move || serve(client, &hub, &*on_command));
    }
}

fn serve(client: File, hub: &Sender<ToHub>, on_command: &dyn Fn(Command)) -> io::Result<()> {
    let mut line = String::new();
    BufReader::new((&client).take(MAX_COMMAND)).read_line(&mut line)?;
    let command = serde_json::from_str(&line)?;
    if command != Command::Watch {
        on_command(command);
        return Ok(());
    }
    let (sender, snapshots) = mpsc::channel();
    if hub.send(ToHub::Watcher(sender)).is_ok() {
        for snapshot in snapshots {
            write_line(&client, &snapshot)?;
        }
    }
    Ok(())
}

pub(crate) fn write_line(mut pipe: &File, value: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    pipe.write_all(&line)
}

/// Only the user who runs the app may open the pipe, and only from this
/// computer.
fn create_pipe(first: bool) -> io::Result<File> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let mut access = PIPE_ACCESS_DUPLEX;
    if first {
        // Fails if another program has already taken the name.
        access |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: `descriptor` is filled by the first call and freed once, after
    // the last use. The new handle gets `OwnedHandle` as its only owner.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            // Full access for the owner, nothing for anybody else.
            w!("D:P(A;;GA;;;OW)"),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
        let security = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let pipe = CreateNamedPipeW(
            &HSTRING::from(PIPE),
            access,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            MAX_COMMAND as u32,
            MAX_COMMAND as u32,
            0,
            Some(&security),
        );
        let error = io::Error::last_os_error();
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        if pipe == INVALID_HANDLE_VALUE {
            return Err(error);
        }
        Ok(OwnedHandle::from_raw_handle(pipe.0).into())
    }
}

/// Sends a command to the running app. Fails with `NotFound` when it is not
/// running.
pub fn send(command: &Command) -> io::Result<()> {
    write_line(&connect(PIPE)?, command)
}

/// What the app reports, until it ends.
pub fn watch() -> io::Result<impl Iterator<Item = Snapshot>> {
    let pipe = connect(PIPE)?;
    write_line(&pipe, &Command::Watch)?;
    Ok(BufReader::new(pipe)
        .lines()
        .map_while(Result::ok)
        .map_while(|line| serde_json::from_str(&line).ok()))
}

pub(crate) fn connect(name: &str) -> io::Result<File> {
    let mut attempts = 0;
    loop {
        match OpenOptions::new().read(true).write(true).open(name) {
            // Another client has just taken the free instance.
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) && attempts < 20 => {
                attempts += 1;
                thread::sleep(Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProjectInfo, Status};

    fn snapshot(name: &str) -> Snapshot {
        Snapshot {
            projects: vec![ProjectInfo {
                id: name.into(),
                name: name.into(),
                initials: "AB".into(),
                color: "#123456".into(),
                status: Status::Here,
                words: "You are here".into(),
            }],
            busy: None,
        }
    }

    #[test]
    fn clients_send_commands_and_see_changes() -> io::Result<()> {
        let (sender, commands) = mpsc::channel();
        let server = Server::start(move |command| {
            let _ = sender.send(command);
        })?;
        server.publish(snapshot("first"));

        let mut early = watch()?;
        // It may have connected before the first snapshot was published.
        while early.next() != Some(snapshot("first")) {}
        let mut late = watch()?;
        assert_eq!(late.next(), Some(snapshot("first")));

        server.publish(snapshot("first"));
        server.publish(snapshot("second"));
        assert_eq!(early.next(), Some(snapshot("second")));
        assert_eq!(late.next(), Some(snapshot("second")));

        let command = Command::Switch {
            project: "first".into(),
        };
        send(&command)?;
        assert_eq!(
            commands.recv_timeout(Duration::from_secs(5)).ok(),
            Some(command)
        );
        Ok(())
    }
}
