//! The validated project model.
//!
//! Everything in here has already passed validation (see [`crate::config`]),
//! so the rest of the crate never has to deal with missing or contradictory
//! fields.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Stable identifier of a project, derived from its config file name
/// (`projects/my-app.toml` -> `my-app`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectId(String);

impl ProjectId {
    /// Creates an id. Ids are lowercase ASCII letters, digits and `-`.
    pub fn new(id: impl Into<String>) -> Result<Self, InvalidId> {
        let id = id.into();
        let valid = !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if valid {
            Ok(Self(id))
        } else {
            Err(InvalidId(id))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Returned when a string is not a valid [`ProjectId`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not a valid project id (use lowercase letters, digits and `-`)")]
pub struct InvalidId(pub String);

/// Position of an action within its project. Actions run in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ActionIndex(pub usize);

impl fmt::Display for ActionIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0 + 1)
    }
}

/// A project: a named set of things to open, usually on its own desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub initials: String,
    /// `#rrggbb`
    pub color: String,
    /// A `.png` or `.ico` file, or a program whose icon to show.
    pub icon: Option<String>,
    pub own_desktop: bool,
    /// Goes straight to the project from any app, e.g. "Ctrl+Alt+1".
    pub hotkey: Option<String>,
    /// Environment variables for everything the project starts.
    pub env: BTreeMap<String, String>,
    pub actions: Vec<Action>,
}

impl Project {
    /// Actions with their position, in run order.
    pub fn indexed_actions(&self) -> impl DoubleEndedIterator<Item = (ActionIndex, &Action)> {
        self.actions
            .iter()
            .enumerate()
            .map(|(i, a)| (ActionIndex(i), a))
    }

    /// Whether `other` has the same actions in the same places, so what
    /// Warren recorded for one action still belongs to the same action.
    /// Editing a project that is open must keep this true.
    pub fn same_layout(&self, other: &Self) -> bool {
        self.actions.len() == other.actions.len()
            && self.actions.iter().zip(&other.actions).all(|(a, b)| {
                std::mem::discriminant(&a.kind) == std::mem::discriminant(&b.kind)
                    && a.host == b.host
            })
    }

    pub fn action(&self, index: ActionIndex) -> Option<&Action> {
        self.actions.get(index.0)
    }
}

/// One thing a project opens or starts. Every action knows how to undo itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub kind: ActionKind,
    pub when_leaving: WhenLeaving,
    pub host: Host,
    pub shutdown: Shutdown,
    /// Ports the action needs free before it starts.
    pub ports: Vec<u16>,
    pub start_command: Option<String>,
    pub stop_command: Option<String>,
    /// A web address that answers when the action is up.
    pub health_url: Option<String>,
    /// The project's environment variables, for the programs, commands and
    /// containers this action starts, here or on another computer.
    pub env: BTreeMap<String, String>,
}

/// What an action opens or starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionKind {
    /// A desktop application.
    App { program: String, args: Vec<String> },
    /// A website, always in a new browser window.
    Website { url: String },
    /// A Steam game, started through the Steam client.
    SteamGame { app_id: u32 },
    /// A file or folder, opened with its default application.
    Open { path: String },
    /// An SSH tunnel managed by Burrow SSH.
    Tunnel { name: String },
    /// Containers from a Docker Compose project.
    Compose { dir: String },
    /// A command that runs to completion.
    Command { run: String },
    /// A command that keeps running while the project is open, such as a
    /// dev server or a queue worker. Stopping it ends it and everything it
    /// started.
    Service { run: String, dir: Option<String> },
}

impl ActionKind {
    /// Whether this kind of action can run on another computer.
    pub fn supports_remote_host(&self) -> bool {
        matches!(
            self,
            Self::Compose { .. } | Self::Command { .. } | Self::Service { .. }
        )
    }

    /// The choices that make sense for this kind when the user leaves the project.
    pub fn allowed_when_leaving(&self) -> &'static [WhenLeaving] {
        use WhenLeaving::{Close, Keep, Remove, Stop};
        match self {
            Self::App { .. }
            | Self::Website { .. }
            | Self::SteamGame { .. }
            | Self::Open { .. } => &[Keep, Close],
            Self::Tunnel { .. } | Self::Command { .. } | Self::Service { .. } => &[Keep, Stop],
            Self::Compose { .. } => &[Keep, Stop, Remove],
        }
    }

    /// Short label for logs and plans, e.g. `website https://example.dev`.
    pub fn label(&self) -> String {
        match self {
            Self::App { program, .. } => format!("app {program}"),
            Self::Website { url } => format!("website {url}"),
            Self::SteamGame { app_id } => format!("steam game {app_id}"),
            Self::Open { path } => format!("open {path}"),
            Self::Tunnel { name } => format!("tunnel {name}"),
            Self::Compose { dir } => format!("compose {dir}"),
            Self::Command { run } => format!("command `{run}`"),
            Self::Service { run, .. } => format!("service `{run}`"),
        }
    }
}

/// What happens to an action when the user switches to another project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhenLeaving {
    /// Leave it running on the project's desktop.
    Keep,
    /// Close the window(s) it opened.
    Close,
    /// Stop what it started (containers, tunnel, stop command).
    Stop,
    /// Stop and remove (`docker compose down`).
    Remove,
}

impl WhenLeaving {
    pub fn undoes(self) -> bool {
        self != Self::Keep
    }
}

/// Where an action runs.
///
/// Serialized as `"local"` or `"ssh:<alias>"`, so it can be a map key in JSON.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum Host {
    /// This PC.
    Local,
    /// Another computer, by its alias in `~/.ssh/config`.
    Ssh(String),
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local => f.write_str("this PC"),
            Self::Ssh(alias) => f.write_str(alias),
        }
    }
}

impl From<Host> for String {
    fn from(host: Host) -> Self {
        match host {
            Host::Local => "local".to_owned(),
            Host::Ssh(alias) => format!("ssh:{alias}"),
        }
    }
}

impl TryFrom<String> for Host {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value == "local" {
            return Ok(Self::Local);
        }
        match value.strip_prefix("ssh:") {
            Some(alias) if !alias.is_empty() => Ok(Self::Ssh(alias.to_owned())),
            _ => Err(format!(
                "`{value}` is not a host, use `local` or `ssh:<alias>`"
            )),
        }
    }
}

/// How windows are closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shutdown {
    /// Ask the window to close, like clicking X. The app may refuse.
    Graceful,
    /// Ask first, then end the process if it is still running after a timeout.
    Force,
}
