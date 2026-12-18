//! Lets other programs of the same user see and switch Warren's projects.
//!
//! The running tray app serves a named pipe. A client opens it, writes one
//! [`Command`] as a line of JSON, and for [`Command::Watch`] then reads a
//! [`Snapshot`] per line, the first one at once.
//!
//! The protocol and the pipe follow the ones of Burrow SSH.

use serde::{Deserialize, Serialize};

pub mod burrow;
#[cfg(windows)]
mod burrow_client;
#[cfg(windows)]
pub mod launch;
#[cfg(windows)]
mod pipe;
#[cfg(windows)]
pub use pipe::{Server, send, watch};

/// Talking to Burrow SSH's running app.
#[cfg(windows)]
pub mod burrow_pipe {
    pub use crate::burrow_client::{snapshots, switch};
}

/// What a client asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Command {
    /// Send a snapshot now and after every change.
    Watch,
    Switch {
        project: String,
    },
    Stop {
        project: String,
    },
    /// Open the flyout next to the tray.
    Show,
    /// Open the flyout at the mouse pointer, or close it.
    ToggleAtPointer,
}

/// Everything a client shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub projects: Vec<ProjectInfo>,
    /// The id of the project Warren is opening or stopping right now.
    pub busy: Option<String>,
}

/// One project as a client shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub id: String,
    pub name: String,
    pub initials: String,
    /// `#rrggbb`
    pub color: String,
    pub status: Status,
    /// The state in words, e.g. "Open on its desktop".
    pub words: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Here,
    Running,
    Stopped,
    NeedsAttention,
}

impl Status {
    pub fn is_open(self) -> bool {
        self != Self::Stopped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_one_line_of_json() {
        let command = Command::Switch {
            project: "my-app".into(),
        };
        let line = serde_json::to_string(&command).unwrap_or_default();
        assert_eq!(line, r#"{"Switch":{"project":"my-app"}}"#);
        assert_eq!(serde_json::from_str::<Command>(&line).ok(), Some(command));
    }
}
