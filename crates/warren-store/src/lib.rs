//! Warren's files, shared by the tray app and the command line:
//!
//! - project configs, one `<id>.toml` per project in the projects folder;
//! - the state file, Warren's record of what it opened;
//! - [`run`], which loads both, plans, executes and saves after every step.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

mod favorites;
mod settings;
pub mod time;
pub use favorites::{FavoriteApp, Favorites};
pub use settings::{DEFAULT_HOTKEY, DEFAULT_IDLE_MINUTES, Hotkey, Key, Settings};

use warren_core::config::{ConfigError, RawProject, parse_project};
use warren_core::exec::{self, Platform, Report, StepReport};
use warren_core::model::{Project, ProjectId};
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
    #[error("cannot write the project file")]
    Serialize(#[source] toml::ser::Error),
    #[error("cannot check which ports are in use")]
    Snapshot(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Held while Warren reads and changes the state file, so the tray app and
/// the command line never run a switch at the same time. Released on drop.
#[derive(Debug)]
pub struct StateLock(#[allow(dead_code)] File);

/// Warren's folder: `WARREN_DIR` if set (for testing), otherwise
/// `~/.config/warren`.
///
/// Not under `AppData`: Windows redirects what packaged programs (the
/// Command Palette extension, or a tool started from one) write there, so
/// they would each see their own copy.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("WARREN_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".config").join("warren")
}

/// Holds the path of the tray app, so the Command Palette extension can
/// start it.
pub fn app_path_file() -> PathBuf {
    data_dir().join("app-path")
}

/// Holds the id of the desktop the user last used outside every project,
/// their way back home.
pub fn home_desktop_file() -> PathBuf {
    data_dir().join("home-desktop")
}

/// Switch to a project, or stop one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Switch,
    Stop,
}

impl Store {
    /// The usual places, in Warren's folder (see [`data_dir`]):
    /// `projects\` and `state.json`.
    pub fn default_locations() -> Self {
        let dir = data_dir();
        Self {
            projects_dir: dir.join("projects"),
            state_file: dir.join("state.json"),
        }
    }

    /// Copies projects and state from where Warren kept them before
    /// `~/.config/warren`, once: only while this store has no projects
    /// folder yet. The old files stay where they are. Returns whether it
    /// copied anything.
    pub fn adopt(&self, old_projects: &Path, old_state: &Path) -> io::Result<bool> {
        if self.projects_dir.exists() || !old_projects.is_dir() {
            return Ok(false);
        }
        fs::create_dir_all(&self.projects_dir)?;
        for entry in fs::read_dir(old_projects)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "toml")
                && path.is_file()
                && let Some(name) = path.file_name()
            {
                fs::copy(&path, self.projects_dir.join(name))?;
            }
        }
        if old_state.is_file() && !self.state_file.exists() {
            if let Some(dir) = self.state_file.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::copy(old_state, &self.state_file)?;
        }
        Ok(true)
    }

    /// [`Store::adopt`] from the folders older versions used on Windows.
    pub fn adopt_old_locations(&self) -> io::Result<bool> {
        let (Some(roaming), Some(local)) = (
            std::env::var_os("APPDATA"),
            std::env::var_os("LOCALAPPDATA"),
        ) else {
            return Ok(false);
        };
        self.adopt(
            &Path::new(&roaming).join("Warren").join("projects"),
            &Path::new(&local).join("Warren").join("state.json"),
        )
    }

    /// All projects. One broken file fails the whole load, so a typo never
    /// silently hides a project.
    pub fn catalog(&self) -> Result<Catalog, StoreError> {
        let dir = &self.projects_dir;
        let mut catalog = Catalog::new();
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            // No folder yet means no projects yet, not a problem.
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(catalog),
            Err(source) => {
                return Err(StoreError::ProjectsDir {
                    path: dir.clone(),
                    source,
                });
            }
        };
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

    fn lock_file(&self) -> Result<File, StoreError> {
        let path = self.state_file.with_extension("lock");
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(|source| StoreError::Write {
                path: dir.to_owned(),
                source,
            })?;
        }
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|source| StoreError::Write { path, source })
    }

    /// Waits until no other Warren works on the state.
    pub fn lock(&self) -> Result<StateLock, StoreError> {
        let file = self.lock_file()?;
        file.lock().map_err(|source| StoreError::Write {
            path: self.state_file.with_extension("lock"),
            source,
        })?;
        Ok(StateLock(file))
    }

    /// The lock, or `None` if another Warren holds it right now.
    pub fn try_lock(&self) -> Result<Option<StateLock>, StoreError> {
        let file = self.lock_file()?;
        match file.try_lock() {
            Ok(()) => Ok(Some(StateLock(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(source)) => Err(StoreError::Write {
                path: self.state_file.with_extension("lock"),
                source,
            }),
        }
    }

    /// Loads the state and notices what the user closed by hand. While
    /// another Warren is switching, the state is only read.
    pub fn refreshed_state<P: Platform>(&self, platform: &mut P) -> Result<State, StoreError> {
        let Some(_lock) = self.try_lock()? else {
            return self.state();
        };
        let mut state = self.state()?;
        if exec::reconcile(&mut state, platform) {
            self.save_state(&state)?;
        }
        Ok(state)
    }

    /// The user's favorite programs, next to the projects folder.
    pub fn favorites_file(&self) -> PathBuf {
        self.projects_dir
            .parent()
            .unwrap_or(&self.projects_dir)
            .join("favorites.toml")
    }

    /// App settings, next to the projects folder.
    pub fn settings_file(&self) -> PathBuf {
        self.projects_dir
            .parent()
            .unwrap_or(&self.projects_dir)
            .join("settings.toml")
    }

    /// Path of a project's config file.
    pub fn project_file(&self, id: &ProjectId) -> PathBuf {
        self.projects_dir.join(format!("{id}.toml"))
    }

    /// Validates and saves a project. Returns it as Warren will read it.
    pub fn save_project(&self, id: &ProjectId, raw: &RawProject) -> Result<Project, StoreError> {
        let path = self.project_file(id);
        let text = raw.to_toml().map_err(StoreError::Serialize)?;
        let project = parse_project(id.as_str(), &text).map_err(|source| StoreError::Config {
            path: path.clone(),
            source,
        })?;
        let write = |path: &Path, source| StoreError::Write {
            path: path.to_owned(),
            source,
        };
        fs::create_dir_all(&self.projects_dir).map_err(|e| write(&self.projects_dir, e))?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, text).map_err(|e| write(&tmp, e))?;
        fs::rename(&tmp, &path).map_err(|e| write(&path, e))?;
        Ok(project)
    }

    /// Moves a project's file into `projects/deleted/`, so a mistake can be
    /// undone by moving it back.
    pub fn delete_project(&self, id: &ProjectId) -> Result<(), StoreError> {
        let from = self.project_file(id);
        let bin = self.projects_dir.join("deleted");
        let write = |path: &Path, source| StoreError::Write {
            path: path.to_owned(),
            source,
        };
        fs::create_dir_all(&bin).map_err(|e| write(&bin, e))?;
        let mut to = bin.join(format!("{id}.toml"));
        let mut n = 2;
        while to.exists() {
            to = bin.join(format!("{id}-{n}.toml"));
            n += 1;
        }
        fs::rename(&from, &to).map_err(|e| write(&from, e))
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
        let _lock = self.lock()?;
        let catalog = self.catalog()?;
        let mut state = self.state()?;
        if exec::reconcile(&mut state, platform) {
            self.save_state(&state)?;
        }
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
    fn projects_move_over_from_the_old_folders_once() {
        let dir = tempfile::tempdir().expect("temp dir");
        let old = dir.path().join("old");
        fs::create_dir_all(old.join("projects")).expect("old folder");
        fs::write(
            old.join("projects").join("my-app.toml"),
            "name = \"My App\"\n",
        )
        .expect("write");
        fs::write(old.join("projects").join("notes.txt"), "not a project").expect("write");
        fs::write(old.join("state.json"), "{}").expect("write");
        let store = Store {
            projects_dir: dir.path().join("new").join("projects"),
            state_file: dir.path().join("new").join("state.json"),
        };
        let adopted = store.adopt(&old.join("projects"), &old.join("state.json"));
        assert!(adopted.expect("copied"));
        assert!(store.projects_dir.join("my-app.toml").is_file());
        assert!(!store.projects_dir.join("notes.txt").exists());
        assert!(store.state_file.is_file());
        // The second time the new folder exists, so nothing happens.
        let again = store.adopt(&old.join("projects"), &old.join("state.json"));
        assert!(!again.expect("checked"));
    }

    #[test]
    fn missing_projects_folder_means_no_projects() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert!(store(dir.path()).catalog().expect("catalog").is_empty());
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

    #[test]
    fn only_one_warren_holds_the_lock() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        let held = store.lock().expect("lock");
        assert!(store.try_lock().expect("try").is_none());
        drop(held);
        assert!(store.try_lock().expect("try").is_some());
    }

    #[test]
    fn saved_projects_load_and_deleted_ones_are_kept_aside() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = store(dir.path());
        let id = ProjectId::new("notes").expect("id");
        let mut raw = RawProject {
            name: "Notes".into(),
            ..RawProject::default()
        };
        raw.actions.push(warren_core::config::RawAction {
            url: Some("https://example.dev".into()),
            ..warren_core::config::RawAction::empty(warren_core::config::RawKind::Website)
        });
        let saved = store.save_project(&id, &raw).expect("save");
        assert_eq!(store.catalog().expect("catalog").get(&id), Some(&saved));

        raw.name = String::new();
        assert!(
            store.save_project(&id, &raw).is_err(),
            "invalid project is refused"
        );
        assert_eq!(store.catalog().expect("catalog").get(&id), Some(&saved));

        store.delete_project(&id).expect("delete");
        assert!(store.catalog().expect("catalog").is_empty());
        assert!(
            store
                .projects_dir
                .join("deleted")
                .join("notes.toml")
                .exists()
        );
    }
}
