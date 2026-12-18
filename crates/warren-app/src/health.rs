//! Regular health checks of open projects: are their containers and
//! services really up? Runs off the UI thread every 30 seconds.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use warren_core::model::{Action, ActionIndex, ProjectId};
use warren_core::plan::Catalog;
use warren_core::state::{ActionState, State};
use warren_platform_windows::{Health, WindowsPlatform};

/// Time between checks.
const EVERY: Duration = Duration::from_secs(30);

type Results = BTreeMap<(ProjectId, ActionIndex), Health>;

#[derive(Default)]
pub struct Checker {
    results: Results,
    running: Option<Receiver<Results>>,
    last: Option<Instant>,
}

impl Checker {
    /// Collects finished checks and starts the next one when it is due.
    pub fn tick(&mut self, ctx: &egui::Context, catalog: Option<&Catalog>, state: &State) {
        if let Some(receiver) = &self.running {
            match receiver.try_recv() {
                Ok(results) => {
                    self.results = results;
                    self.running = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.running = None,
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        let targets = targets(catalog, state);
        if targets.is_empty() {
            self.results.clear();
            return;
        }
        if self.last.is_some_and(|at| at.elapsed() < EVERY) {
            ctx.request_repaint_after(EVERY);
            return;
        }
        self.last = Some(Instant::now());
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        let spawned = thread::Builder::new().name("health".into()).spawn(move || {
            let platform = WindowsPlatform::new();
            let results = targets
                .into_iter()
                .filter_map(|(key, action)| platform.health(&action).map(|h| (key, h)))
                .collect();
            let _ = sender.send(results);
            ctx.request_repaint();
        });
        if spawned.is_ok() {
            self.running = Some(receiver);
        }
    }

    /// Checks again at the next tick, e.g. after a switch.
    pub fn soon(&mut self) {
        self.last = None;
    }

    pub fn of(&self, project: &ProjectId, index: ActionIndex) -> Option<&Health> {
        self.results.get(&(project.clone(), index))
    }

    /// The first thing that is down, as "Project: reason".
    pub fn problem(&self, catalog: Option<&Catalog>) -> Option<String> {
        self.results
            .iter()
            .find_map(|((id, _), health)| match health {
                Health::Down(reason) => {
                    let name = catalog
                        .and_then(|c| c.get(id))
                        .map_or(id.as_str(), |p| p.name.as_str());
                    Some(format!("{name}: {reason}"))
                }
                _ => None,
            })
    }
}

/// The applied actions that have something to check.
fn targets(catalog: Option<&Catalog>, state: &State) -> Vec<((ProjectId, ActionIndex), Action)> {
    let Some(catalog) = catalog else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (id, record) in &state.projects {
        let Some(project) = catalog.get(id) else {
            continue;
        };
        for (index, action) in project.indexed_actions() {
            let applied = matches!(
                record.actions.get(&index),
                Some(ActionState::Applied { .. })
            );
            let checkable = action.health_url.is_some()
                || matches!(action.kind, warren_core::model::ActionKind::Compose { .. });
            if applied && checkable {
                found.push(((id.clone(), index), action.clone()));
            }
        }
    }
    found
}
