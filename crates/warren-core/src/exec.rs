//! Executing a [`Plan`] against a [`Platform`].
//!
//! The executor is the only place where plans meet the real system, and the
//! only place that changes [`State`]. It updates the state after every step
//! and hands it to a callback, so a crash in the middle of a switch leaves a
//! record that is still true: everything Warren started so far is listed and
//! can be undone later.
//!
//! The platform is synchronous on purpose. Every operation is a short system
//! call or a child process with its own timeout; the tray app runs the
//! executor on a worker thread so the UI never waits on it.

use std::collections::BTreeSet;

use crate::model::{Action, ActionIndex, Host, Project, ProjectId};
use crate::plan::{Blocker, Catalog, Plan, Step, UndoReason};
use crate::state::{ActionState, ProjectState, Resource, State, World};

/// What the executor needs from the operating system.
pub trait Platform {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Returns the id of the project's desktop: `existing` if it still
    /// exists, otherwise a new desktop named `name`.
    fn ensure_desktop(&mut self, name: &str, existing: Option<&str>)
    -> Result<String, Self::Error>;
    fn go_to_desktop(&mut self, desktop: &str) -> Result<(), Self::Error>;
    fn remove_desktop(&mut self, desktop: &str) -> Result<(), Self::Error>;

    /// Opens or starts an action and returns everything it started.
    fn apply(&mut self, action: &Action, place: &Place<'_>) -> Result<Vec<Resource>, Self::Error>;

    /// Undoes an applied action. `reason` decides between the action's
    /// `when_leaving` choice and a full stop.
    fn undo(
        &mut self,
        action: &Action,
        resources: &[Resource],
        reason: &UndoReason,
    ) -> Result<(), Self::Error>;

    /// Whether a resource still exists. Used to notice things the user
    /// closed outside Warren.
    fn is_alive(&mut self, resource: &Resource) -> bool;

    /// Listening ports on the given hosts.
    fn snapshot(&mut self, hosts: &BTreeSet<Host>) -> Result<World, Self::Error>;
}

/// Where and for which project an action runs.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    pub project: &'a ProjectId,
    /// The project's desktop, if it has one.
    pub desktop: Option<&'a str>,
    /// Environment variables for programs the action starts.
    pub env: &'a std::collections::BTreeMap<String, String>,
}

/// How one step went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// Nothing to do, for example going to a desktop that no longer exists.
    Skipped(String),
    Blocked(String),
    Failed(String),
}

/// One executed step and how it went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepReport {
    pub step: Step,
    pub outcome: Outcome,
}

/// Everything that happened during one execution.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub steps: Vec<StepReport>,
}

impl Report {
    pub fn has_problems(&self) -> bool {
        self.steps
            .iter()
            .any(|s| matches!(s.outcome, Outcome::Blocked(_) | Outcome::Failed(_)))
    }
}

/// Hosts whose ports must be checked before switching to `project`.
pub fn hosts_to_check(project: &Project) -> BTreeSet<Host> {
    project
        .actions
        .iter()
        .filter(|a| !a.ports.is_empty())
        .map(|a| a.host.clone())
        .collect()
}

/// Runs `plan`, updating `state` after every step and calling `on_step`
/// with the step's report and the updated state (to save it, or to show
/// progress).
pub fn execute<P: Platform>(
    plan: &Plan,
    catalog: &Catalog,
    state: &mut State,
    platform: &mut P,
    mut on_step: impl FnMut(&StepReport, &State),
) -> Report {
    let mut report = Report::default();
    for step in &plan.steps {
        let outcome = run_step(step, catalog, state, platform);
        let step_report = StepReport {
            step: step.clone(),
            outcome,
        };
        on_step(&step_report, state);
        report.steps.push(step_report);
    }
    report
}

fn run_step<P: Platform>(
    step: &Step,
    catalog: &Catalog,
    state: &mut State,
    platform: &mut P,
) -> Outcome {
    match step {
        Step::EnsureDesktop { project } => {
            let Some(config) = catalog.get(project) else {
                return unknown(project);
            };
            let record = record_mut(state, project);
            match platform.ensure_desktop(&config.name, record.desktop.as_deref()) {
                Ok(id) => {
                    record.desktop = Some(id);
                    Outcome::Done
                }
                Err(err) => Outcome::Failed(error_text(&err)),
            }
        }
        Step::GoToDesktop { project } => {
            match state.project(project).and_then(|p| p.desktop.clone()) {
                None => Outcome::Skipped("the project has no desktop".into()),
                Some(desktop) => result(platform.go_to_desktop(&desktop)),
            }
        }
        Step::RemoveDesktop { project } => {
            let record = record_mut(state, project);
            match record.desktop.clone() {
                None => Outcome::Skipped("the project has no desktop".into()),
                Some(desktop) => match platform.remove_desktop(&desktop) {
                    Ok(()) => {
                        record.desktop = None;
                        // A stopped project starts over: old failures and
                        // windows the user closed are no longer news.
                        record
                            .actions
                            .retain(|_, a| matches!(a, ActionState::Applied { .. }));
                        Outcome::Done
                    }
                    Err(err) => Outcome::Failed(error_text(&err)),
                },
            }
        }
        Step::Apply { project, action } => {
            let Some(owner) = catalog.get(project) else {
                return unknown(project);
            };
            let Some(config) = owner.action(*action) else {
                return unknown(project);
            };
            let desktop = state.project(project).and_then(|p| p.desktop.clone());
            let place = Place {
                project,
                desktop: desktop.as_deref(),
                env: &owner.env,
            };
            let applied = platform.apply(config, &place);
            let record = record_mut(state, project);
            match applied {
                Ok(resources) => {
                    record
                        .actions
                        .insert(*action, ActionState::Applied { resources });
                    Outcome::Done
                }
                Err(err) => {
                    let reason = error_text(&err);
                    record.actions.insert(
                        *action,
                        ActionState::Failed {
                            reason: reason.clone(),
                        },
                    );
                    Outcome::Failed(reason)
                }
            }
        }
        Step::Undo {
            project,
            action,
            reason,
        } => {
            let Some(config) = catalog.get(project).and_then(|p| p.action(*action)) else {
                return unknown(project);
            };
            let Some(resources) = state
                .project(project)
                .and_then(|p| p.applied(*action))
                .map(<[Resource]>::to_vec)
            else {
                return Outcome::Skipped("it is not open".into());
            };
            match platform.undo(config, &resources, reason) {
                Ok(()) => {
                    record_mut(state, project).actions.remove(action);
                    Outcome::Done
                }
                Err(err) => Outcome::Failed(error_text(&err)),
            }
        }
        Step::Blocked {
            project,
            action,
            blocker,
        } => {
            let text = blocker_text(blocker);
            record_mut(state, project).actions.insert(
                *action,
                ActionState::Failed {
                    reason: text.clone(),
                },
            );
            Outcome::Blocked(text)
        }
        Step::SetCurrent { project } => {
            state.current = project.clone();
            Outcome::Done
        }
    }
}

/// Marks applied actions whose resources are all gone as closed by the user,
/// and forgets projects that have nothing open any more. Returns whether
/// anything changed.
pub fn reconcile<P: Platform>(state: &mut State, platform: &mut P) -> bool {
    let mut changed = false;
    for record in state.projects.values_mut() {
        for action_state in record.actions.values_mut() {
            if let ActionState::Applied { resources } = action_state
                && !resources.is_empty()
                && !resources.iter().any(|r| platform.is_alive(r))
            {
                *action_state = ActionState::ClosedByUser;
                changed = true;
            }
        }
    }
    let before = state.projects.len();
    state
        .projects
        .retain(|_, record| record.desktop.is_some() || !record.actions.is_empty());
    changed || state.projects.len() != before
}

/// Forgets an action's failure or closed state, so the user can try again.
pub fn clear_action(state: &mut State, project: &ProjectId, action: ActionIndex) {
    if let Some(record) = state.projects.get_mut(project)
        && record.applied(action).is_none()
    {
        record.actions.remove(&action);
    }
}

fn record_mut<'a>(state: &'a mut State, project: &ProjectId) -> &'a mut ProjectState {
    state.projects.entry(project.clone()).or_default()
}

fn result<E: std::error::Error>(r: Result<(), E>) -> Outcome {
    match r {
        Ok(()) => Outcome::Done,
        Err(err) => Outcome::Failed(error_text(&err)),
    }
}

fn unknown(project: &ProjectId) -> Outcome {
    Outcome::Failed(format!(
        "project {project} or its action is no longer configured"
    ))
}

/// The error and its causes on one line.
fn error_text(err: &dyn std::error::Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

fn blocker_text(blocker: &Blocker) -> String {
    match blocker {
        Blocker::PortTaken {
            host,
            port,
            process_name,
            pid,
        } => format!(
            "port {port} on {host} is used by {process_name} (PID {pid}), which Warren did not start"
        ),
    }
}
