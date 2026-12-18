//! "Also on this desktop": windows on the project's desktop that the
//! project did not open, with a way to add them to it.

use std::collections::{BTreeSet, HashSet};

use warren_core::config::{RawAction, RawKind, RawProject};
use warren_core::model::ActionIndex;
use warren_core::model::{ActionKind, Project, WhenLeaving};
use warren_core::state::{ActionState, ProcessIdentity, Resource, State};
use warren_platform_windows::ShownWindow;
use warren_platform_windows::apps::InstalledApp;
use warren_platform_windows::parse::{exe_name, file_name, program_to_add};
use warren_store::Store;

/// A program with a window here that is not part of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loose {
    /// What people call it, e.g. "Spotify".
    pub name: String,
    /// What an app action would run.
    pub program: String,
    /// One of its windows, to remember as the action's own.
    pub window: u64,
    pub process: ProcessIdentity,
}

/// The windows in `shown` that `project` did not open, one per program.
pub fn loose(
    project: &Project,
    state: &State,
    shown: Vec<ShownWindow>,
    installed: &[InstalledApp],
) -> Vec<Loose> {
    let mut handles = HashSet::new();
    let mut processes = HashSet::new();
    if let Some(record) = state.project(&project.id) {
        for action in record.actions.values() {
            let ActionState::Applied { resources } = action else {
                continue;
            };
            for resource in resources {
                match resource {
                    Resource::Window {
                        process, window, ..
                    } => {
                        handles.insert(*window);
                        processes.insert(*process);
                    }
                    Resource::Process { process, .. } => {
                        processes.insert(*process);
                    }
                    Resource::Compose { .. } | Resource::Tunnel { .. } => {}
                }
            }
        }
    }
    // Its apps, even when Warren lost track of their windows.
    let apps: BTreeSet<String> = project
        .actions
        .iter()
        .filter_map(|a| match &a.kind {
            ActionKind::App { program, .. } => Some(exe_name(program)),
            _ => None,
        })
        .collect();

    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for window in shown {
        if handles.contains(&window.handle) || processes.contains(&window.process) {
            continue;
        }
        let Some(program) = program_to_add(&window.program) else {
            continue;
        };
        if apps.contains(&exe_name(&program)) || apps.contains(&exe_name(&window.program)) {
            continue;
        }
        if !seen.insert(program.to_ascii_lowercase()) {
            continue;
        }
        found.push(Loose {
            name: name_of(&window.program, &window.title, installed),
            program,
            window: window.handle,
            process: window.process,
        });
    }
    found.sort_by_key(|l| l.name.to_lowercase());
    found
}

/// The Start menu name of the program, else its file name.
fn name_of(path: &str, title: &str, installed: &[InstalledApp]) -> String {
    if let Some(app) = installed
        .iter()
        .find(|a| a.program.eq_ignore_ascii_case(path))
    {
        return app.name.clone();
    }
    let exe = file_name(path);
    if exe.eq_ignore_ascii_case("WindowsTerminal.exe") {
        return "Windows Terminal".to_owned();
    }
    let stem = exe
        .rsplit_once('.')
        .map_or(exe, |(stem, _)| stem)
        .to_owned();
    // A title that ends with the program name ("Inbox - Thunderbird")
    // spells it better than the file name does.
    title
        .rsplit(" - ")
        .next()
        .filter(|tail| tail.eq_ignore_ascii_case(&stem))
        .map_or(stem.clone(), str::to_owned)
}

/// Adds `loose` to the project's file as an app that stays open when the
/// user leaves, and records its window as already open, so the project
/// counts it as running. Warren never closes that window: the user opened
/// it, not Warren.
pub fn add(store: &Store, project: &Project, loose: &Loose) -> Result<(), String> {
    let path = store.project_file(&project.id);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let mut raw: RawProject =
        toml::from_str(&text).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let mut action = RawAction::empty(RawKind::App);
    action.program = Some(loose.program.clone());
    action.when_leaving = Some(WhenLeaving::Keep);
    raw.actions.push(action);
    let index = ActionIndex(raw.actions.len() - 1);
    store
        .save_project(&project.id, &raw)
        .map_err(|e| e.to_string())?;

    let _lock = store.lock().map_err(|e| e.to_string())?;
    let mut state = store.state().map_err(|e| e.to_string())?;
    if let Some(record) = state.projects.get_mut(&project.id) {
        record.actions.insert(
            index,
            ActionState::Applied {
                resources: vec![Resource::Window {
                    process: loose.process,
                    window: loose.window,
                    adopted: true,
                }],
            },
        );
        store.save_state(&state).map_err(|e| e.to_string())?;
    }
    Ok(())
}
