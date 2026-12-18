//! Time tracking in the background: every few seconds, which project's
//! desktop is in front, which app has the focus and whether the user is
//! at the computer. Finished stretches go to the month files in
//! `~/.config/warren/time`.

use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use warren_core::state::State;
use warren_core::time::{Sample, Segment, Tracker, UNASSIGNED};
use warren_platform_windows::WindowsPlatform;
use warren_platform_windows::parse::{STORE_APP_PREFIX, file_name};
use warren_store::{Settings, Store};

/// How often to look.
const EVERY: Duration = Duration::from_secs(2);

/// How often to read the state and settings files again.
const REREAD: Duration = Duration::from_secs(10);

/// Windows' own screens that are not an app the user works in.
const NOT_APPS: &[&str] = &[
    "lockapp.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "textinputhost.exe",
];

/// The running tracker. Dropping it writes down the stretch in progress.
pub struct Tracking {
    stop: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Tracking {
    pub fn start(store: Store) -> Option<Self> {
        let (stop, stopped) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("time tracking".into())
            .spawn(move || {
                let mut watch = Watch::new(store);
                loop {
                    watch.look();
                    match stopped.recv_timeout(EVERY) {
                        Err(RecvTimeoutError::Timeout) => {}
                        _ => break,
                    }
                }
                watch.finish();
            })
            .ok()?;
        Some(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Tracking {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Watch {
    store: Store,
    dir: PathBuf,
    platform: WindowsPlatform,
    tracker: Tracker,
    settings: Settings,
    state: State,
    read_at: Option<Instant>,
    /// The desktop seen last time, to notice the user's own desktop.
    last_desktop: Option<String>,
    /// The desktop written down as home.
    home: Option<String>,
}

impl Watch {
    fn new(store: Store) -> Self {
        let settings = Settings::load(&store.settings_file());
        Self {
            dir: warren_store::time::time_dir(),
            tracker: Tracker::new(settings.idle_seconds()),
            platform: WindowsPlatform::new(),
            state: State::default(),
            read_at: None,
            last_desktop: None,
            home: std::fs::read_to_string(warren_store::home_desktop_file())
                .ok()
                .map(|t| t.trim().to_owned()),
            settings,
            store,
        }
    }

    fn look(&mut self) {
        let desktop = self.platform.current_desktop();
        let moved = desktop != self.last_desktop;
        if moved || self.read_at.is_none_or(|at| at.elapsed() >= REREAD) {
            self.read_at = Some(Instant::now());
            let settings = Settings::load(&self.store.settings_file());
            if settings.idle_seconds() != self.settings.idle_seconds() {
                let done = self.tracker.finish();
                self.write(done.into_iter().collect());
                self.tracker = Tracker::new(settings.idle_seconds());
            }
            self.settings = settings;
            if let Ok(state) = self.store.state() {
                self.state = state;
            }
        }
        // Home is a desktop of no project, seen twice in a row: a new
        // project desktop shows up in the state file a moment after Warren
        // switches to it.
        if !moved
            && let Some(desktop) = &desktop
            && self.home.as_ref() != Some(desktop)
            && !self.state.is_project_desktop(desktop)
        {
            // Check again with the state as it is now.
            if let Ok(state) = self.store.state() {
                self.state = state;
            }
            if !self.state.is_project_desktop(desktop)
                && std::fs::write(warren_store::home_desktop_file(), desktop).is_ok()
            {
                self.home = Some(desktop.clone());
            }
        }
        self.last_desktop = desktop;
        if !self.settings.time_tracking() {
            let done = self.tracker.finish();
            self.write(done.into_iter().collect());
            return;
        }
        let app = self
            .app()
            .filter(|app| !Settings::lists(&self.settings.untracked_apps, app));
        let mut idle = self.platform.idle_seconds();
        // Watching, listening or in a call: no input, still working. The
        // microphone and camera are only checked once the user is quiet.
        if idle > 30
            && (app
                .as_deref()
                .is_some_and(|app| Settings::lists(&self.settings.no_idle_apps, app))
                || self.platform.microphone_or_camera_in_use())
        {
            idle = 0;
        }
        let sample = Sample {
            now: unix_now(),
            idle,
            project: self.project(),
            app,
            utc_offset_minutes: self.platform.utc_offset_minutes(),
        };
        let done = self.tracker.sample(&sample);
        self.write(done);
    }

    fn finish(&mut self) {
        let done = self.tracker.finish();
        self.write(done.into_iter().collect());
    }

    /// The project whose desktop the user is on, or [`UNASSIGNED`].
    fn project(&self) -> Option<String> {
        let desktop = self.platform.current_desktop()?;
        let project = self
            .state
            .projects
            .iter()
            .find(|(_, record)| record.desktop.as_deref() == Some(desktop.as_str()))
            .map_or(UNASSIGNED, |(id, _)| id.as_str());
        Some(project.to_owned())
    }

    /// What people call the app in focus.
    fn app(&self) -> Option<String> {
        // Names only once the Start menu is read, so one app never shows
        // up under two names.
        crate::programs::installed()?;
        let (program, app_id) = self.platform.focused_program()?;
        let exe = file_name(&program).to_ascii_lowercase();
        if NOT_APPS.contains(&exe.as_str()) {
            return None;
        }
        Some(match app_id {
            Some(id) => crate::programs::name_of(&format!("{STORE_APP_PREFIX}{id}")),
            None => crate::programs::name_of(&program),
        })
    }

    fn write(&self, segments: Vec<Segment>) {
        // Losing a stretch is better than stopping the tracker.
        let _ = warren_store::time::append_segments(&self.dir, &segments);
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
