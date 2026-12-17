//! The switch planner.
//!
//! Planning is a pure function: given the projects, Warren's [`State`] and a
//! [`World`] snapshot, it returns the list of [`Step`]s to perform. Nothing
//! here touches the system, so every rule can be tested without Windows, and
//! the same plan can be shown as a dry run before it is executed.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::model::{ActionIndex, Host, Project, ProjectId};
use crate::state::{State, World};

/// All known projects by id.
pub type Catalog = BTreeMap<ProjectId, Project>;

/// Why an action is undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoReason {
    /// The user switched away and the action is set to close or stop.
    Leaving,
    /// Another project needs a port this action holds.
    PortNeeded { port: u16, by: ProjectId },
    /// The user stopped the project.
    Stopping,
}

/// Why an action cannot start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocker {
    /// A process Warren did not start holds a port the action needs.
    PortTaken {
        host: Host,
        port: u16,
        process_name: String,
        pid: u32,
    },
}

/// One thing to do. Steps run in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Create the project's desktop if it does not exist yet.
    EnsureDesktop {
        project: ProjectId,
    },
    GoToDesktop {
        project: ProjectId,
    },
    RemoveDesktop {
        project: ProjectId,
    },
    Apply {
        project: ProjectId,
        action: ActionIndex,
    },
    Undo {
        project: ProjectId,
        action: ActionIndex,
        reason: UndoReason,
    },
    /// The action is skipped; the user decides what to do.
    Blocked {
        project: ProjectId,
        action: ActionIndex,
        blocker: Blocker,
    },
    SetCurrent {
        project: Option<ProjectId>,
    },
}

/// An ordered list of steps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub steps: Vec<Step>,
}

impl Plan {
    pub fn is_blocked(&self) -> bool {
        self.steps.iter().any(|s| matches!(s, Step::Blocked { .. }))
    }
}

/// Errors that stop planning altogether.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanError {
    #[error("there is no project `{0}`")]
    UnknownProject(ProjectId),
}

/// Plans switching to `target`: leave the current project, free the ports
/// `target` needs, open it and go to its desktop.
pub fn plan_switch(
    target: &ProjectId,
    catalog: &Catalog,
    state: &State,
    world: &World,
) -> Result<Plan, PlanError> {
    let project = catalog
        .get(target)
        .ok_or_else(|| PlanError::UnknownProject(target.clone()))?;

    let mut steps = Vec::new();
    // Actions that will already be undone by an earlier step.
    let mut undone: BTreeSet<(ProjectId, ActionIndex)> = BTreeSet::new();

    if let Some(current) = state.current.as_ref().filter(|c| *c != target)
        && let Some(leaving) = catalog.get(current)
    {
        for (index, action) in leaving.indexed_actions().rev() {
            let applied = state
                .project(current)
                .and_then(|p| p.applied(index))
                .is_some();
            if applied && action.when_leaving.undoes() {
                undone.insert((current.clone(), index));
                steps.push(Step::Undo {
                    project: current.clone(),
                    action: index,
                    reason: UndoReason::Leaving,
                });
            }
        }
    }

    let already_open = state.project(target).is_some_and(|p| p.is_open());
    if !already_open {
        if project.own_desktop {
            steps.push(Step::EnsureDesktop {
                project: target.clone(),
            });
            steps.push(Step::GoToDesktop {
                project: target.clone(),
            });
        }
        for (index, action) in project.indexed_actions() {
            let mut blocked = false;
            for &port in &action.ports {
                let Some(listener) = world.listener(&action.host, port) else {
                    continue;
                };
                match state.owner_of(listener) {
                    Some((owner, _)) if owner == target => {}
                    Some((owner, owner_action)) => {
                        let key = (owner.clone(), owner_action);
                        if !undone.contains(&key) {
                            steps.push(Step::Undo {
                                project: owner.clone(),
                                action: owner_action,
                                reason: UndoReason::PortNeeded {
                                    port,
                                    by: target.clone(),
                                },
                            });
                            undone.insert(key);
                        }
                    }
                    None => {
                        steps.push(Step::Blocked {
                            project: target.clone(),
                            action: index,
                            blocker: Blocker::PortTaken {
                                host: action.host.clone(),
                                port,
                                process_name: listener.process_name.clone(),
                                pid: listener.process.pid,
                            },
                        });
                        blocked = true;
                    }
                }
            }
            if !blocked {
                steps.push(Step::Apply {
                    project: target.clone(),
                    action: index,
                });
            }
        }
    } else if project.own_desktop {
        steps.push(Step::GoToDesktop {
            project: target.clone(),
        });
    }

    steps.push(Step::SetCurrent {
        project: Some(target.clone()),
    });
    Ok(Plan { steps })
}

/// Plans stopping a project: undo everything it opened, newest first, and
/// remove its desktop.
pub fn plan_stop(target: &ProjectId, catalog: &Catalog, state: &State) -> Result<Plan, PlanError> {
    let project = catalog
        .get(target)
        .ok_or_else(|| PlanError::UnknownProject(target.clone()))?;
    let mut steps = Vec::new();

    if let Some(record) = state.project(target) {
        for (index, _) in project.indexed_actions().rev() {
            if record.applied(index).is_some() {
                steps.push(Step::Undo {
                    project: target.clone(),
                    action: index,
                    reason: UndoReason::Stopping,
                });
            }
        }
        if record.desktop.is_some() {
            steps.push(Step::RemoveDesktop {
                project: target.clone(),
            });
        }
    }
    if state.current.as_ref() == Some(target) {
        steps.push(Step::SetCurrent { project: None });
    }
    Ok(Plan { steps })
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EnsureDesktop { project } => write!(f, "create desktop for {project}"),
            Self::GoToDesktop { project } => write!(f, "go to desktop of {project}"),
            Self::RemoveDesktop { project } => write!(f, "remove desktop of {project}"),
            Self::Apply { project, action } => write!(f, "open {project} {action}"),
            Self::Undo {
                project,
                action,
                reason,
            } => {
                write!(f, "undo {project} {action}")?;
                match reason {
                    UndoReason::Leaving => write!(f, " (leaving)"),
                    UndoReason::PortNeeded { port, by } => write!(f, " ({by} needs port {port})"),
                    UndoReason::Stopping => write!(f, " (stopping)"),
                }
            }
            Self::Blocked {
                project,
                action,
                blocker,
            } => match blocker {
                Blocker::PortTaken {
                    host,
                    port,
                    process_name,
                    pid,
                } => write!(
                    f,
                    "skip {project} {action}: port {port} on {host} is used by {process_name} (PID {pid}), \
                     which Warren did not start"
                ),
            },
            Self::SetCurrent { project: Some(p) } => write!(f, "you are in {p}"),
            Self::SetCurrent { project: None } => write!(f, "no current project"),
        }
    }
}

impl fmt::Display for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, step) in self.steps.iter().enumerate() {
            writeln!(f, "{:>2}. {step}", i + 1)?;
        }
        Ok(())
    }
}
