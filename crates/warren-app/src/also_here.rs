//! "Also on this desktop": windows on the project's desktop that the
//! project did not open, with a way to add them to it.

use std::collections::{BTreeSet, HashSet};

use warren_core::config::{RawAction, RawKind, RawProject};
use warren_core::model::ActionIndex;
use warren_core::model::{ActionKind, Project, WhenLeaving};
use warren_core::state::{ActionState, ProcessIdentity, ProjectState, Resource, State};
use warren_platform_windows::ShownWindow;
use warren_platform_windows::apps::InstalledApp;
use warren_platform_windows::parse::{exe_name, file_name, program_to_add};
use warren_store::Store;

/// A program or folder with a window here that is not part of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loose {
    /// What people call it, e.g. "Spotify".
    pub name: String,
    /// `App` for a program, `Open` for a folder open in Explorer.
    pub kind: RawKind,
    /// What an app action would run, or the folder to open.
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
    let (handles, processes) = owned(state.project(&project.id));
    // Its apps and folders, even when Warren lost track of their windows.
    let apps: BTreeSet<String> = project
        .actions
        .iter()
        .filter_map(|a| match &a.kind {
            ActionKind::App { program, .. } => Some(exe_name(program)),
            ActionKind::Open { path } => Some(folder_key(path)),
            _ => None,
        })
        .collect();

    pick(shown, installed, &handles, &processes, &apps)
}

/// The programs with a window on this desktop that no project opened, for
/// a new project made from them.
pub fn open_here(state: &State, shown: Vec<ShownWindow>, installed: &[InstalledApp]) -> Vec<Loose> {
    let mut handles = HashSet::new();
    let mut processes = HashSet::new();
    for record in state.projects.values() {
        let (h, p) = owned(Some(record));
        handles.extend(h);
        processes.extend(p);
    }
    pick(shown, installed, &handles, &processes, &BTreeSet::new())
}

/// The windows and processes a project's record says are its own.
fn owned(record: Option<&ProjectState>) -> (HashSet<u64>, HashSet<ProcessIdentity>) {
    let mut handles = HashSet::new();
    let mut processes = HashSet::new();
    let resources = record
        .into_iter()
        .flat_map(|r| r.actions.values())
        .filter_map(|action| match action {
            ActionState::Applied { resources } => Some(resources),
            _ => None,
        })
        .flatten();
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
    (handles, processes)
}

/// One `Loose` per program among `shown`, leaving out the given windows,
/// processes and programs.
fn pick(
    shown: Vec<ShownWindow>,
    installed: &[InstalledApp],
    handles: &HashSet<u64>,
    processes: &HashSet<ProcessIdentity>,
    apps: &BTreeSet<String>,
) -> Vec<Loose> {
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for window in shown {
        if handles.contains(&window.handle) {
            continue;
        }
        // Every Explorer window shares one process, so only the window
        // says whether a folder belongs to a project.
        if let Some(folder) = &window.folder {
            let key = folder_key(folder);
            if apps.contains(&key) || !seen.insert(key) {
                continue;
            }
            found.push(Loose {
                name: folder_name(folder),
                kind: RawKind::Open,
                program: folder.clone(),
                window: window.handle,
                process: window.process,
            });
            continue;
        }
        if processes.contains(&window.process) {
            continue;
        }
        let Some(program) = program_to_add(&window.program, window.app_id.as_deref()) else {
            continue;
        };
        if apps.contains(&exe_name(&program)) || apps.contains(&exe_name(&window.program)) {
            continue;
        }
        if !seen.insert(program.to_ascii_lowercase()) {
            continue;
        }
        found.push(Loose {
            name: name_of(&program, &window.program, &window.title, installed),
            kind: RawKind::App,
            program,
            window: window.handle,
            process: window.process,
        });
    }
    found.sort_by_key(|l| l.name.to_lowercase());
    found
}

/// How folders are compared: `C:\Code\` and `c:\code` are the same.
fn folder_key(path: &str) -> String {
    path.trim_end_matches(['\\', '/']).to_lowercase()
}

/// A folder's own name, e.g. "my-app" for `C:\Code\my-app`.
fn folder_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    let name = file_name(trimmed);
    if name.is_empty() { path } else { name }.to_owned()
}

/// The Start menu name of the program, else its file name. `program` is
/// what the action runs, `path` the executable behind the window.
fn name_of(program: &str, path: &str, title: &str, installed: &[InstalledApp]) -> String {
    if let Some(app) = installed
        .iter()
        .find(|a| a.program.eq_ignore_ascii_case(program) || a.program.eq_ignore_ascii_case(path))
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
    let mut action = RawAction::empty(loose.kind);
    match loose.kind {
        RawKind::Open => action.path = Some(loose.program.clone()),
        _ => action.program = Some(loose.program.clone()),
    }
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

/// Records the windows of a project just made from this desktop as its
/// own, so it counts as open and as the one the user is on. Each app
/// action whose program is one of `adopt` gets that program's window.
/// Warren never closes them: they stay open when the user leaves.
pub fn adopt(store: &Store, project: &Project, adopt: &[Loose]) -> Result<(), String> {
    let mut actions = std::collections::BTreeMap::new();
    for (index, action) in project.actions.iter().enumerate() {
        let (kind, program) = match &action.kind {
            ActionKind::App { program, .. } => (RawKind::App, program),
            ActionKind::Open { path } => (RawKind::Open, path),
            _ => continue,
        };
        if let Some(loose) = adopt
            .iter()
            .find(|l| l.kind == kind && l.program.eq_ignore_ascii_case(program))
        {
            actions.insert(
                ActionIndex(index),
                ActionState::Applied {
                    resources: vec![Resource::Window {
                        process: loose.process,
                        window: loose.window,
                        adopted: true,
                    }],
                },
            );
        }
    }
    if actions.is_empty() {
        return Ok(());
    }
    let _lock = store.lock().map_err(|e| e.to_string())?;
    let mut state = store.state().map_err(|e| e.to_string())?;
    state.projects.insert(
        project.id.clone(),
        ProjectState {
            desktop: None,
            actions,
        },
    );
    // The user is here, with these windows in front of them.
    state.current = Some(project.id.clone());
    store.save_state(&state).map_err(|e| e.to_string())
}
