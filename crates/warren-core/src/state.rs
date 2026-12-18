//! What Warren has opened, and what the world looks like right now.
//!
//! [`State`] is Warren's own record, persisted between runs. It only ever
//! lists things Warren started itself; that is what makes it safe to undo
//! them later. [`World`] is a fresh snapshot taken by the platform layer
//! before planning (who listens on which port).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::{ActionIndex, Host, Project, ProjectId};

/// A process, identified by PID *and* start time, so a reused PID never
/// matches a process Warren did not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// Platform start time (Windows: FILETIME ticks).
    pub started: u64,
}

/// Something Warren started for an action and can undo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Resource {
    Process {
        host: Host,
        process: ProcessIdentity,
    },
    /// A window. `adopted` windows were already open before Warren used them
    /// (a single-instance app moved to the project's desktop); Warren never
    /// closes those.
    Window {
        process: ProcessIdentity,
        window: u64,
        #[serde(default)]
        adopted: bool,
    },
    Compose {
        host: Host,
        compose_project: String,
    },
    Tunnel {
        name: String,
    },
}

/// The record of one action of one project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ActionState {
    /// Applied, with everything it started.
    Applied { resources: Vec<Resource> },
    /// Was applied, but the user closed it outside Warren.
    ClosedByUser,
    /// Applying failed.
    Failed { reason: String },
}

/// Warren's record of one project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectState {
    /// Platform id of the project's desktop, if it has one now.
    pub desktop: Option<String>,
    #[serde(default)]
    pub actions: BTreeMap<ActionIndex, ActionState>,
}

impl ProjectState {
    pub fn is_open(&self) -> bool {
        self.desktop.is_some()
            || self
                .actions
                .values()
                .any(|a| matches!(a, ActionState::Applied { .. }))
    }

    pub fn applied(&self, index: ActionIndex) -> Option<&[Resource]> {
        match self.actions.get(&index) {
            Some(ActionState::Applied { resources }) => Some(resources),
            _ => None,
        }
    }
}

/// Warren's whole persisted record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The project whose desktop the user is on.
    pub current: Option<ProjectId>,
    #[serde(default)]
    pub projects: BTreeMap<ProjectId, ProjectState>,
}

impl State {
    pub fn project(&self, id: &ProjectId) -> Option<&ProjectState> {
        self.projects.get(id)
    }

    /// Whether a desktop is one of the projects'.
    pub fn is_project_desktop(&self, desktop: &str) -> bool {
        self.projects
            .values()
            .any(|p| p.desktop.as_deref() == Some(desktop))
    }

    /// The user's own desktop, outside every project: the one they last
    /// used, if it is still there and no project has taken it, else the
    /// first desktop no project has. `desktops` in Windows' order.
    pub fn home_desktop(&self, desktops: &[String], last_used: Option<&str>) -> Option<String> {
        let free = |d: &&String| !self.is_project_desktop(d);
        last_used
            .and_then(|last| desktops.iter().find(|d| d.as_str() == last))
            .filter(free)
            .or_else(|| desktops.iter().find(free))
            .cloned()
    }

    /// Finds the applied action that owns a listening port, if Warren started it.
    pub fn owner_of(&self, listener: &Listener) -> Option<(&ProjectId, ActionIndex)> {
        self.projects.iter().find_map(|(id, project)| {
            project
                .actions
                .iter()
                .find_map(|(index, state)| match state {
                    ActionState::Applied { resources }
                        if resources.iter().any(|r| listener.is_from(r)) =>
                    {
                        Some((id, *index))
                    }
                    _ => None,
                })
        })
    }

    /// The status the UI shows for a project.
    pub fn status(&self, project: &Project) -> ProjectStatus {
        let Some(record) = self.project(&project.id) else {
            return ProjectStatus::Stopped;
        };
        // Nothing open means nothing to look after, whatever failed before.
        if !record.is_open() {
            return ProjectStatus::Stopped;
        }
        if record
            .actions
            .values()
            .any(|a| !matches!(a, ActionState::Applied { .. }))
        {
            return ProjectStatus::NeedsAttention;
        }
        if self.current.as_ref() == Some(&project.id) {
            ProjectStatus::Here
        } else {
            ProjectStatus::Running
        }
    }
}

/// Project status as the user sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    /// The user is on this project's desktop.
    Here,
    /// Open on its own desktop.
    Running,
    /// Nothing open.
    Stopped,
    /// An action failed or something was closed outside Warren.
    NeedsAttention,
}

/// A process listening on a TCP port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listener {
    pub process: ProcessIdentity,
    pub process_name: String,
    /// Set when the port is published by a Docker Compose container.
    pub compose_project: Option<String>,
    /// The processes that started it, parent first. A service started as
    /// `cmd /C npm run dev` listens from `node`, two levels down from the
    /// process Warren recorded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ancestors: Vec<ProcessIdentity>,
}

impl Listener {
    fn is_from(&self, resource: &Resource) -> bool {
        match resource {
            Resource::Process { process, .. } => {
                *process == self.process || self.ancestors.contains(process)
            }
            Resource::Window { process, .. } => *process == self.process,
            Resource::Compose {
                compose_project, ..
            } => self.compose_project.as_deref() == Some(compose_project.as_str()),
            Resource::Tunnel { .. } => false,
        }
    }
}

/// Snapshot of the outside world, taken right before planning.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct World {
    /// Listening TCP ports per host.
    #[serde(default)]
    pub ports: BTreeMap<Host, BTreeMap<u16, Listener>>,
}

impl World {
    pub fn listener(&self, host: &Host, port: u16) -> Option<&Listener> {
        self.ports.get(host).and_then(|ports| ports.get(&port))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(pid: u32) -> ProcessIdentity {
        ProcessIdentity { pid, started: 1 }
    }

    #[test]
    fn a_port_opened_by_a_child_of_a_service_belongs_to_it() {
        let project = ProjectId::new("my-app").expect("a valid id");
        let mut record = ProjectState::default();
        record.actions.insert(
            ActionIndex(0),
            ActionState::Applied {
                resources: vec![Resource::Process {
                    host: Host::Local,
                    process: id(10),
                }],
            },
        );
        let mut state = State::default();
        state.projects.insert(project.clone(), record);

        let node = |ancestors| Listener {
            process: id(30),
            process_name: "node.exe".into(),
            compose_project: None,
            ancestors,
        };
        assert_eq!(
            state.owner_of(&node(vec![id(20), id(10)])),
            Some((&project, ActionIndex(0)))
        );
        assert_eq!(state.owner_of(&node(vec![id(20)])), None);
    }

    #[test]
    fn home_is_never_a_project_desktop() {
        let mut state = State::default();
        let id = |s: &str| ProjectId::new(s).expect("id");
        for (project, desktop) in [("one", "d2"), ("two", "d3")] {
            state.projects.insert(
                id(project),
                ProjectState {
                    desktop: Some(desktop.to_owned()),
                    actions: BTreeMap::new(),
                },
            );
        }
        let desktops: Vec<String> = ["d1", "d2", "d3", "d4"].map(str::to_owned).to_vec();
        // The last one used.
        assert_eq!(
            state.home_desktop(&desktops, Some("d4")).as_deref(),
            Some("d4")
        );
        // Taken by a project since: the first free one.
        assert_eq!(
            state.home_desktop(&desktops, Some("d3")).as_deref(),
            Some("d1")
        );
        // Closed since, or never known.
        assert_eq!(
            state.home_desktop(&desktops, Some("d9")).as_deref(),
            Some("d1")
        );
        assert_eq!(state.home_desktop(&desktops, None).as_deref(), Some("d1"));
        let all_taken: Vec<String> = ["d2", "d3"].map(str::to_owned).to_vec();
        assert_eq!(state.home_desktop(&all_taken, None), None);
    }
}
