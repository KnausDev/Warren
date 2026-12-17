//! Warren's files, shared by the tray app and the command line:
//!
//! - project configs, one `<id>.toml` per project in the projects folder;
//! - the state file, Warren's record of what it opened;
//! - [`run`], which loads both, plans, executes and saves after every step.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use warren_core::config::{ConfigError, parse_project};
use warren_core::exec::{self, Platform, Report, StepReport};
use warren_core::model::ProjectId;
use warren_core::plan::{Catalog, Plan, PlanError, plan_stop, plan_switch};
use warren_core::state::State;

/// Where Warren keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Store {
    pub projects_dir: PathBuf,
    pub state_file: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("cannot open the projects folder {path}")]
    ProjectsDir {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path}")]
    Config {
        path: PathBuf,
        #[source]
        source: ConfigError,
    },
    #[error("project file name is not valid UTF-8: {0}")]
    FileName(PathBuf),
    #[error("{path} is damaged")]
    State {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error(transparent)]
    Plan(#[from] PlanError),
    #[error("cannot check which ports are in use")]
    Snapshot(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Switch to a project, or stop one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Switch,
    Stop,
}

impl Store {
    /// The usual places: `%APPDATA%\Warren\projects` and
    /// `%LOCALAPPDATA%\Warren\state.json` on Windows, the current folder
    /// elsewhere.
    pub fn default_locations() -> Self {
        let under = |var: &str, parts: &[&str], fallback: &str| match std::env::var_os(var) {
            Some(dir) if cfg!(windows) => parts.iter().fold(PathBuf::from(dir), |p, s| p.join(s)),
            _ => PathBuf::from(fallback),
        };
        Self {
            projects_dir: under("APPDATA", &["Warren", "projects"], "projects"),
            state_file: under("LOCALAPPDATA", &["Warren", "state.json"], "state.json"),
        }
    }

    /// All projects. One broken file fails the whole load, so a typo never
    /// silently hides a project.
    pub fn catalog(&self) -> Result<Catalog, StoreError> {
        let dir = &self.projects_dir;
        let entries = fs::read_dir(dir).map_err(|source| StoreError::ProjectsDir {
            path: dir.clone(),
            source,
        })?;
        let mut catalog = Catalog::new();
        for entry in entries {
            let path = entry
                .map_err(|source| StoreError::ProjectsDir {
                    path: dir.clone(),
                    source,
                })?
                .path();
            if path.extension().is_none_or(|ext| ext != "toml") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                return Err(StoreError::FileName(path));
            };
            let text = fs::read_to_string(&path).map_err(|source| StoreError::Read {
                path: path.clone(),
                source,
            })?;
            let project =
                parse_project(id, &text).map_err(|source| StoreError::Config { path, source })?;
            catalog.insert(project.id.clone(), project);
        }
        Ok(catalog)
    }

    /// The saved state; a missing file means nothing is open.
    pub fn state(&self) -> Result<State, StoreError> {
        let path = &self.state_file;
        match fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|source| StoreError::State {
                path: path.clone(),
                source,
            }),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(State::default()),
            Err(source) => Err(StoreError::Read {
                path: path.clone(),
                source,
            }),
        }
    }

    /// Saves through a temporary file, so a crash never leaves half a record.
    pub fn save_state(&self, state: &State) -> Result<(), StoreError> {
        let path = &self.state_file;
        let write = |path: &Path, source| StoreError::Write {
            path: path.to_owned(),
            source,
        };
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(|e| write(dir, e))?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(state).map_err(|e| StoreError::State {
            path: path.clone(),
            source: e,
        })?;
        fs::write(&tmp, text).map_err(|e| write(&tmp, e))?;
        fs::rename(&tmp, path).map_err(|e| write(path, e))
    }

    /// Loads the state and notices what the user closed by hand.
    pub fn refreshed_state<P: Platform>(&self, platform: &mut P) -> Result<State, StoreError> {
        let mut state = self.state()?;
        if exec::reconcile(&mut state, platform) {
            self.save_state(&state)?;
        }
        Ok(state)
    }

    /// The plan for `mode` on `target`, with a fresh port snapshot.
    pub fn plan<P: Platform>(
        &self,
        platform: &mut P,
        catalog: &Catalog,
        state: &State,
        target: &ProjectId,
        mode: Mode,
    ) -> Result<Plan, StoreError> {
        Ok(match mode {
            Mode::Stop => plan_stop(target, catalog, state)?,
            Mode::Switch => {
                let project = catalog
                    .get(target)
                    .ok_or_else(|| PlanError::UnknownProject(target.clone()))?;
                let world = platform
                    .snapshot(&exec::hosts_to_check(project))
                    .map_err(|e| StoreError::Snapshot(Box::new(e)))?;
                plan_switch(target, catalog, state, &world)?
            }
        })
    }

    /// Switches to or stops a project: refreshes the state, plans, executes,
    /// and saves the state after every step. `on_step` sees every step.
    pub fn run<P: Platform>(
        &self,
        platform: &mut P,
        target: &ProjectId,
        mode: Mode,
        mut on_step: impl FnMut(&StepReport),
    ) -> Result<Report, StoreError> {
        let catalog = self.catalog()?;
        let mut state = self.refreshed_state(platform)?;
        let plan = self.plan(platform, &catalog, &state, target, mode)?;
        let mut save_error = None;
        let report = exec::execute(&plan, &catalog, &mut state, platform, |step, state| {
            on_step(step);
            if let Err(err) = self.save_state(state) {
                save_error.get_or_insert(err);
            }
        });
        match save_error {
            Some(err) => Err(err),
            None => Ok(report),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &Path) -> Store {
        Store {
            projects_dir: dir.join("projects"),
            state_file: dir.join("state").join("state.json"),
        }
    }

    #[test]
    fn missing_state_means_nothing_is_open() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(store(dir.path()).state().expect("state"), State::default());
    }

    #[test]
    fn state_survives_a_save_and_load() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        let state = State {
            current: Some(ProjectId::new("my-app").expect("id")),
            ..State::default()
        };
        store.save_state(&state).expect("save");
        assert_eq!(store.state().expect("load"), state);
    }

    #[test]
    fn catalog_reads_toml_files_only_and_names_the_broken_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        fs::create_dir_all(&store.projects_dir).expect("dir");
        fs::write(store.projects_dir.join("notes.md"), "ignored").expect("write");
        fs::write(
            store.projects_dir.join("my-app.toml"),
            "name = \"My App\"\n[[actions]]\nkind = \"website\"\nurl = \"https://example.dev\"\n",
        )
        .expect("write");
        assert_eq!(store.catalog().expect("catalog").len(), 1);

        fs::write(store.projects_dir.join("broken.toml"), "name = 3").expect("write");
        let err = store.catalog().expect_err("broken file");
        assert!(err.to_string().contains("broken.toml"), "{err}");
    }
}
