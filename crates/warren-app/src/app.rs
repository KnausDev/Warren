//! The flyout: projects, their status, and what Warren is doing.

use std::mem;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use eframe::egui::{
    self, Align2, Color32, Id, Key, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind,
    TextEdit, Ui, UiBuilder, Vec2, ViewportBuilder, ViewportCommand,
};
use warren_core::config::{RawKind, new_id, parse_project};
use warren_core::exec::{Outcome, Report, StepReport};
use warren_core::model::{ActionIndex, Project, ProjectId};
use warren_core::plan::Catalog;
use warren_core::state::{ActionState, ProjectStatus, State};
use warren_platform_windows::WindowsPlatform;
use warren_store::{Mode, Store};
use windows::Win32::Foundation::HWND;

use crate::ai::{AiAction, AiPage};
use crate::also_here::{self, Loose};
use crate::editor::{self, Draft, Editor, EditorAction};
use crate::flyout::{self, one_line};
use crate::programs;

#[path = "time_page.rs"]
mod time_page;
#[path = "window.rs"]
mod window;
use crate::system::{self, Instance};
use crate::theme;
use crate::tray::{Light, Tray};

const SIZE: Vec2 = Vec2::new(460.0, 600.0);
const EDITOR_SIZE: Vec2 = Vec2::new(780.0, 620.0);
/// Distance from the taskbar and the edge of the screen.
const MARGIN: f32 = 12.0;
const OUT_OF_SIGHT: Pos2 = Pos2::new(-20_000.0, -20_000.0);
/// eframe shows the window once at the start; these frames undo that.
const STARTING_FRAMES: u64 = 3;
const HEADER: f32 = 56.0;
const FOOTER: f32 = 52.0;
const ROW: f32 = 58.0;

/// Requests from outside the window: the tray and a second start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Toggle,
    /// Open the flyout at the mouse pointer, or close it (the Dock button).
    ToggleAtPointer,
    Show,
    /// Open the main window.
    OpenWindow,
    Run(ProjectId, Mode),
    /// A project file changed outside the app, e.g. an AI assistant wrote it.
    ProjectsChanged,
    /// Pause time tracking, or go on with it (the tray menu).
    ToggleTimeTracking,
    Quit,
}

/// Sends a request and wakes the app to read it.
#[derive(Clone)]
pub struct Requests {
    sender: Sender<Request>,
    ctx: egui::Context,
}

impl Requests {
    /// The app's context, to wake it from another thread.
    pub fn context(&self) -> egui::Context {
        self.ctx.clone()
    }

    pub fn send(&self, request: Request) {
        // Fails only while the app shuts down.
        let _ = self.sender.send(request);
        self.ctx.request_repaint();
    }
}

/// Messages from the worker thread that runs a switch.
enum Progress {
    Step(StepReport),
    Finished(Result<Report, String>),
}

/// A switch or stop that is running, or the last one that finished.
struct Job {
    project: String,
    target: ProjectId,
    mode: Mode,
    steps: Vec<StepReport>,
    /// `None` while running.
    result: Option<Result<(), String>>,
    inbox: Receiver<Progress>,
}

impl Job {
    fn running(&self) -> bool {
        self.result.is_none()
    }

    fn problems(&self) -> Vec<String> {
        let mut problems: Vec<String> = self
            .steps
            .iter()
            .filter_map(|s| match &s.outcome {
                Outcome::Blocked(why) | Outcome::Failed(why) => Some(format!("{}: {why}", s.step)),
                _ => None,
            })
            .collect();
        if let Some(Err(err)) = &self.result {
            problems.push(err.clone());
        }
        problems
    }
}

/// What the page wants done.
enum Action {
    Run(ProjectId, Mode),
    Dismiss,
    OpenWindow,
    Add,
    Edit(ProjectId),
    /// Add a program that is open on the project's desktop to the project.
    AddToProject(ProjectId, Loose),
    /// Back to the user's own desktop, outside every project.
    Home,
    Quit,
    Hide,
}

enum Page {
    List,
    Add,
    Ai(Box<AiPage>),
    Edit(Box<Editor>),
}

struct App {
    store: Store,
    /// Dropped last-ish with the app, which writes down the stretch in
    /// progress.
    time: Option<crate::time::Tracking>,
    catalog: Result<Catalog, String>,
    state: State,
    job: Option<Job>,
    page: Page,
    /// Something running that works against Warren, like a tiling window manager.
    warning: Option<String>,
    /// Today's time for the flyout, and when it was read.
    today: Option<(Instant, Vec<warren_core::time::ProjectTime>)>,
    /// Why the global hotkey does not work, shown with the other warnings.
    hotkey_problem: Option<String>,
    /// The global hotkey, while it is registered.
    hotkey: Option<crate::hotkey::Listener>,
    /// The project hotkeys `hotkey` registered, to notice changes.
    project_keys: Vec<(ProjectId, String)>,
    /// Regular checks of open containers and services.
    health: crate::health::Checker,
    /// The main window.
    main: window::MainWindow,
    /// Where the flyout was asked to open; `None` means next to the tray.
    around: Option<(i32, i32)>,
    /// The project whose desktop the user is on, and when that was checked.
    on_desktop_of: Option<ProjectId>,
    /// Programs open on that project's desktop that it did not open.
    also_here: Vec<Loose>,
    /// The user is on a desktop that belongs to no project (like the
    /// desktop they started on).
    on_other_desktop: bool,
    desktop_checked: Option<Instant>,
    query: String,
    wants_focus: bool,
    tray: Tray,
    /// Missing only if the pipe could not be created.
    server: Option<warren_ipc::Server>,
    requests: Requests,
    inbox: Receiver<Request>,
    window: Option<HWND>,
    visible: bool,
    had_focus: bool,
    hidden_at: Option<Instant>,
    quitting: bool,
    /// Set by `WARREN_SNAPSHOTS=<folder>`: render each page once, save it
    /// as PNG and quit. Only Warren's own pixels are saved.
    snapshots: Option<Snapshots>,
}

struct Snapshots {
    dir: PathBuf,
    step: usize,
    frames: u32,
    pending: Arc<AtomicBool>,
}

const SNAPSHOT_STEPS: [&str; 22] = [
    "list",
    "demo",
    "demo-away",
    "demo-search",
    "demo-switching",
    "demo-problem",
    "add",
    "ai",
    "editor",
    "editor-advanced",
    "template-web-dev",
    "template-tunnel",
    "template-program",
    // A switch from Gaming to Burrow SSH, frame by frame, for the website.
    "demo-pick",
    "demo-switch-1",
    "demo-switch-2",
    "demo-switch-3",
    "demo-switch-4",
    "demo-switch-5",
    "demo-switch-6",
    "demo-switched",
    "demo-today",
];

pub fn run() -> anyhow::Result<()> {
    let snapshots = std::env::var_os("WARREN_SNAPSHOTS").map(PathBuf::from);
    let instance = match snapshots {
        Some(_) => None,
        None => match Instance::acquire()? {
            Some(instance) => Some(instance),
            // The running copy has been asked to show itself.
            None => return Ok(()),
        },
    };
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Warren")
            .with_inner_size(SIZE)
            .with_resizable(false)
            .with_decorations(false)
            .with_transparent(true)
            .with_taskbar(false)
            .with_always_on_top()
            .with_position(OUT_OF_SIGHT)
            .with_active(false),
        ..Default::default()
    };
    eframe::run_native(
        "warren",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, instance, snapshots)?))),
    )
    .map_err(|e| anyhow!("{e}"))
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        instance: Option<Instance>,
        snapshots: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        theme::apply(&cc.egui_ctx);
        theme::make_translucent(cc);
        let (sender, inbox) = mpsc::channel();
        let requests = Requests {
            sender,
            ctx: cc.egui_ctx.clone(),
        };
        let store = default_store(snapshots.is_some());
        let tracking = warren_store::Settings::load(&store.settings_file()).time_tracking();
        let tray = Tray::new(&requests, tracking)?;
        if let Some(instance) = instance {
            instance.on_second_start({
                let requests = requests.clone();
                move || requests.send(Request::OpenWindow)
            });
        }
        let server = match &snapshots {
            Some(_) => None,
            None => serve_others(&requests),
        };
        if snapshots.is_none()
            && let Some(exe) = crate::system::own_exe()
        {
            let file = warren_store::app_path_file();
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(file, exe.to_string_lossy().as_bytes());
        }
        let mut app = Self {
            store,
            time: None,
            catalog: Ok(Catalog::new()),
            state: State::default(),
            job: None,
            page: Page::List,
            warning: None,
            today: None,
            hotkey_problem: None,
            hotkey: None,
            project_keys: Vec::new(),
            health: crate::health::Checker::default(),
            main: window::MainWindow::default(),
            around: None,
            on_desktop_of: None,
            also_here: Vec::new(),
            on_other_desktop: false,
            desktop_checked: None,
            query: String::new(),
            wants_focus: false,
            tray,
            server,
            requests,
            inbox,
            window: theme::hwnd(cc),
            visible: false,
            had_focus: false,
            hidden_at: None,
            quitting: false,
            snapshots: snapshots.map(|dir| Snapshots {
                dir,
                step: 0,
                frames: 0,
                pending: Arc::new(AtomicBool::new(false)),
            }),
        };
        app.reload();
        if app.snapshots.is_none() {
            watch_projects(app.store.projects_dir.clone(), app.requests.clone());
            app.start_hotkey();
            programs::load(&cc.egui_ctx);
            app.time = crate::time::Tracking::start(app.store.clone());
        }
        Ok(app)
    }

    /// Reads the project files and the state again, and notices windows
    /// the user closed.
    fn reload(&mut self) {
        self.catalog = self.store.catalog().map_err(|e| describe(&e));
        if self.job.as_ref().is_some_and(Job::running) {
            // The worker owns the state file right now.
            return;
        }
        match self.store.refreshed_state(&mut WindowsPlatform::new()) {
            Ok(state) => self.state = state,
            Err(err) => self.catalog = Err(describe(&err)),
        }
    }

    fn show(&mut self, ctx: &egui::Context, around: Option<(i32, i32)>) {
        // Names for "Also on this desktop".
        programs::load(ctx);
        self.reload();
        self.warning = WindowsPlatform::new()
            .conflicts()
            .or_else(|| self.hotkey_problem.clone());
        self.check_desktop();
        self.around = around;
        self.place(ctx);
        // Visible on every desktop, so it stays in front while switching.
        if let Some(window) = self.window {
            let _ = winvd::pin_window(window);
        }
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        self.visible = true;
        self.had_focus = false;
        self.wants_focus = true;
    }

    /// Finds the project whose desktop the user is on. The user may have
    /// switched desktops by hand since Warren last switched.
    /// Adds a program open on the project's desktop to the project.
    fn act_add_here(&mut self, id: ProjectId, loose: Loose) {
        let project = self.catalog.as_ref().ok().and_then(|c| c.get(&id)).cloned();
        if let Some(project) = project {
            if let Err(err) = also_here::add(&self.store, &project, &loose) {
                self.warning = Some(err);
            }
            self.reload();
            self.check_desktop();
        }
    }

    /// A new project made of the apps open on this desktop.
    pub(crate) fn desktop_draft(&self) -> Draft {
        Draft::from_desktop(also_here::open_here(
            &self.state,
            WindowsPlatform::new().windows_here(),
            programs::installed().unwrap_or_default(),
        ))
    }

    /// How an open project relates to the desktop the user is on.
    fn place_of(&self, id: &ProjectId) -> flyout::Where {
        let on_its_desktop = self.on_desktop_of.as_ref() == Some(id);
        let current = self.state.current.as_ref() == Some(id);
        let shares_desktop = self
            .state
            .project(id)
            .is_some_and(|record| record.desktop.is_none());
        match (on_its_desktop, current) {
            (true, true) => flyout::Where::Here,
            (true, false) => flyout::Where::OnItsDesktop,
            // A project without a desktop of its own is wherever the user is.
            (false, true) if shares_desktop => flyout::Where::Here,
            // Without knowing the desktop, trust Warren's record.
            (false, _) if self.on_other_desktop => flyout::Where::Away,
            (false, true) => flyout::Where::Here,
            (false, false) => flyout::Where::Away,
        }
    }

    fn check_desktop(&mut self) {
        self.desktop_checked = Some(Instant::now());
        let current = WindowsPlatform::new().current_desktop();
        self.on_desktop_of = current.as_ref().and_then(|desktop| {
            self.state
                .projects
                .iter()
                .find(|(_, record)| record.desktop.as_deref() == Some(desktop.as_str()))
                .map(|(id, _)| id.clone())
        });
        self.on_other_desktop = current.is_some() && self.on_desktop_of.is_none();
        self.also_here = match (&self.on_desktop_of, &self.catalog) {
            (Some(id), Ok(catalog)) if self.snapshots.is_none() => {
                catalog.get(id).map_or_else(Vec::new, |project| {
                    also_here::loose(
                        project,
                        &self.state,
                        WindowsPlatform::new().windows_here(),
                        programs::installed().unwrap_or_default(),
                    )
                })
            }
            _ => Vec::new(),
        };
    }

    fn size(&self) -> Vec2 {
        match self.page {
            Page::Edit(_) => EDITOR_SIZE,
            Page::List | Page::Add | Page::Ai(_) => SIZE,
        }
    }

    /// Size and position for the current page, next to the tray.
    fn place(&self, ctx: &egui::Context) {
        let size = self.size();
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        if let Some((x, y)) = system::place(size.into(), MARGIN, self.around) {
            let position = Pos2::new(x as f32, y as f32) / ctx.pixels_per_point();
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(position));
        }
    }

    fn go(&mut self, ctx: &egui::Context, page: Page) {
        let before = self.size();
        self.page = page;
        if self.size() != before {
            self.place(ctx);
        }
        self.wants_focus = matches!(self.page, Page::List);
    }

    fn edit(&mut self, ctx: &egui::Context, id: &ProjectId) {
        let Some(project) = self.catalog.as_ref().ok().and_then(|c| c.get(id)) else {
            return;
        };
        let open = self.state.status(project) != ProjectStatus::Stopped;
        let editor = Editor::new(Draft::edit(project), open, self.store.favorites_file());
        self.go(ctx, Page::Edit(Box::new(editor)));
    }

    /// Validates and saves the draft in the editor; stays in the editor
    /// with the reason when that fails.
    fn save(&mut self, ctx: &egui::Context) {
        let Page::Edit(mut editor) = std::mem::replace(&mut self.page, Page::List) else {
            return;
        };
        if self.save_draft(&mut editor).is_some() {
            self.go(ctx, Page::List);
        } else {
            self.page = Page::Edit(editor);
        }
    }

    /// Saves the editor's draft and returns the project's id. None, with
    /// the reason in the editor, when it can't be saved.
    fn save_draft(&mut self, editor: &mut Editor) -> Option<ProjectId> {
        let raw = match editor.draft.to_raw() {
            Ok(raw) => raw,
            Err((action, message)) => {
                editor.refuse(message, action);
                return None;
            }
        };
        let catalog = self.catalog.as_ref().ok();
        let id = editor.draft.id.clone().unwrap_or_else(|| {
            new_id(&raw.name, |id| {
                catalog.is_some_and(|c| c.keys().any(|k| k.as_str() == id))
                    || self.store.projects_dir.join(format!("{id}.toml")).exists()
            })
        });
        let text = match raw.to_toml() {
            Ok(text) => text,
            Err(err) => {
                editor.refuse(err.to_string(), None);
                return None;
            }
        };
        let project = match parse_project(id.as_str(), &text) {
            Ok(project) => project,
            Err(err) => {
                editor.refuse(err.to_string(), editor::error_action(&err));
                return None;
            }
        };
        let original = catalog.and_then(|c| c.get(&id));
        if editor.open && original.is_some_and(|o| !o.same_layout(&project)) {
            editor.refuse(
                "The project is open. Stop it to add, remove or reorder actions or change where they run.".to_owned(),
                None,
            );
            return None;
        }
        if let Err(err) = self.store.save_project(&id, &raw) {
            editor.refuse(describe(&err), None);
            return None;
        }
        let adopt = std::mem::take(&mut editor.draft.adopt);
        if let Err(err) = also_here::adopt(&self.store, &project, &adopt) {
            self.warning = Some(err);
        }
        self.reload();
        Some(id)
    }

    fn delete(&mut self, ctx: &egui::Context) {
        let Page::Edit(mut editor) = std::mem::replace(&mut self.page, Page::List) else {
            return;
        };
        if self.delete_draft(&mut editor) {
            self.go(ctx, Page::List);
        } else {
            self.page = Page::Edit(editor);
        }
    }

    /// Moves the edited project to the bin. False, with the reason in the
    /// editor, when that fails.
    fn delete_draft(&mut self, editor: &mut Editor) -> bool {
        let Some(id) = editor.draft.id.clone() else {
            return false;
        };
        if let Err(err) = self.store.delete_project(&id) {
            editor.refuse(describe(&err), None);
            return false;
        }
        self.reload();
        true
    }

    /// Steps through the pages for `WARREN_SNAPSHOTS`, off screen.
    fn snapshot_tick(&mut self, ctx: &egui::Context) {
        let Some(snap) = &mut self.snapshots else {
            return;
        };
        ctx.request_repaint();
        if snap.pending.load(Ordering::SeqCst) {
            return;
        }
        if snap.frames == 0 {
            let Some(name) = SNAPSHOT_STEPS.get(snap.step).copied() else {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            };
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            let first = self
                .catalog
                .as_ref()
                .ok()
                .and_then(|c| c.values().next())
                .cloned();
            if name.starts_with("demo") {
                let demo = demo(name);
                self.catalog = Ok(demo.catalog);
                self.state = demo.state;
                self.on_desktop_of = demo.on_desktop_of;
                self.on_other_desktop = demo.on_other_desktop;
                self.also_here = demo.also_here;
                self.query = demo.query;
                self.job = demo.job;
            }
            let page = match (name, first) {
                ("add", _) => Page::Add,
                ("ai", _) => Page::Ai(Box::default()),
                ("editor", Some(p)) => Page::Edit(Box::new(Editor::new(
                    Draft::edit(&p),
                    false,
                    self.store.favorites_file(),
                ))),
                ("editor-advanced", Some(p)) => {
                    let mut draft = Draft::edit(&p);
                    if let Some(a) = draft.actions.first_mut() {
                        a.advanced = true;
                    }
                    Page::Edit(Box::new(Editor::new(
                        draft,
                        true,
                        self.store.favorites_file(),
                    )))
                }
                ("template-web-dev", _) => {
                    let draft = (editor::TEMPLATES[4].draft)();
                    Page::Edit(Box::new(Editor::new(
                        draft,
                        false,
                        self.store.favorites_file(),
                    )))
                }
                ("template-program", _) => {
                    let mut draft = (editor::TEMPLATES[0].draft)();
                    let mut app = editor::DraftAction::new(RawKind::App);
                    app.main = "zed".into();
                    draft.actions.insert(0, app);
                    Page::Edit(Box::new(Editor::new(
                        draft,
                        false,
                        self.store.favorites_file(),
                    )))
                }
                ("template-tunnel", _) => {
                    let mut draft = (editor::TEMPLATES[0].draft)();
                    let mut tunnel = editor::DraftAction::new(RawKind::Tunnel);
                    tunnel.main = "db".into();
                    draft.actions.insert(0, tunnel);
                    Page::Edit(Box::new(Editor::new(
                        draft,
                        false,
                        self.store.favorites_file(),
                    )))
                }
                _ => Page::List,
            };
            let size = match page {
                Page::Edit(_) => EDITOR_SIZE,
                _ => SIZE,
            };
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            snap.frames += 1;
            self.page = page;
            return;
        }
        snap.frames += 1;
        if snap.frames < 8 {
            return;
        }
        let path = snap.dir.join(format!(
            "{}-{}.png",
            snap.step + 1,
            SNAPSHOT_STEPS[snap.step]
        ));
        let pending = snap.pending.clone();
        pending.store(true, Ordering::SeqCst);
        snap.step += 1;
        snap.frames = 0;
        let repaint = ctx.clone();
        ctx.request_screenshot(move |image| {
            let _ = save_png(&path, &image);
            pending.store(false, Ordering::SeqCst);
            repaint.request_repaint();
        });
    }

    fn hide(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        self.visible = false;
        self.hidden_at = Some(Instant::now());
    }

    fn handle(&mut self, ctx: &egui::Context, request: Request) {
        // Clicking the tray icon takes the focus, which hides the flyout
        // before the click arrives. That click meant "close".
        let just_hidden = self
            .hidden_at
            .is_some_and(|at| at.elapsed() < Duration::from_millis(400));
        match request {
            Request::Toggle | Request::ToggleAtPointer if self.visible => self.hide(ctx),
            Request::Toggle | Request::ToggleAtPointer if just_hidden => {}
            Request::Toggle | Request::Show => self.show(ctx, None),
            Request::ToggleAtPointer => self.show(ctx, system::pointer()),
            Request::OpenWindow => self.open_window(ctx),
            Request::Run(project, mode) => self.start(project, mode),
            Request::ProjectsChanged => {
                self.reload();
                if self.snapshots.is_none() {
                    self.check_project_keys();
                }
            }
            Request::ToggleTimeTracking => {
                let file = self.store.settings_file();
                let on = !warren_store::Settings::load(&file).time_tracking();
                let _ = self.set_time_tracking(on);
            }
            Request::Quit => {
                // Writes down the stretch in progress.
                self.time = None;
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn act(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Run(project, mode) => self.start(project, mode),
            Action::Dismiss => self.job = None,
            Action::OpenWindow => self.open_window(ctx),
            Action::Add => self.go(ctx, Page::Add),
            Action::Edit(id) => self.edit(ctx, &id),
            Action::AddToProject(id, loose) => self.act_add_here(id, loose),
            Action::Quit => self.handle(ctx, Request::Quit),
            Action::Hide => self.hide(ctx),
            Action::Home => self.go_home(ctx),
        }
    }

    /// Shows the desktop the user last used outside every project. Opens
    /// and closes nothing.
    fn go_home(&mut self, ctx: &egui::Context) {
        let platform = WindowsPlatform::new();
        let last = std::fs::read_to_string(warren_store::home_desktop_file()).ok();
        let home = self
            .state
            .home_desktop(&platform.desktops(), last.as_deref().map(str::trim));
        match home.map(|desktop| platform.switch_to(&desktop)) {
            Some(Ok(())) => {
                self.warning = None;
                self.hide(ctx);
            }
            Some(Err(err)) => self.warning = Some(format!("Can't go home: {err}")),
            None => self.warning = Some("Every desktop belongs to a project.".to_owned()),
        }
    }

    /// Runs a switch or stop on a worker thread; the UI follows its steps.
    fn start(&mut self, project: ProjectId, mode: Mode) {
        if self.job.as_ref().is_some_and(Job::running) {
            return;
        }
        // A project written a moment ago (e.g. by an AI assistant that
        // switches to it right away) may be newer than the last reload.
        if self
            .catalog
            .as_ref()
            .is_ok_and(|c| c.get(&project).is_none())
        {
            self.catalog = self.store.catalog().map_err(|e| describe(&e));
        }
        let name = self.project_name(&project);
        let project_id = project.clone();
        let (sender, inbox) = mpsc::channel();
        let store = self.store.clone();
        let ctx = self.requests.ctx.clone();
        thread::spawn(move || run_job(&store, &project, mode, &sender, &ctx));
        self.job = Some(Job {
            project: name,
            target: project_id,
            mode,
            steps: Vec::new(),
            result: None,
            inbox,
        });
    }

    fn project_name(&self, id: &ProjectId) -> String {
        self.catalog
            .as_ref()
            .ok()
            .and_then(|c| c.get(id))
            .map_or_else(|| id.to_string(), |p| p.name.clone())
    }

    fn poll_job(&mut self) {
        let Some(job) = &mut self.job else { return };
        let mut finished = false;
        loop {
            match job.inbox.try_recv() {
                Ok(Progress::Step(step)) => job.steps.push(step),
                Ok(Progress::Finished(result)) => {
                    job.result = Some(result.map(|_| ()));
                    finished = true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                // The worker ended without a result: it crashed. Without
                // this, Warren would count as busy for ever and ignore
                // every later switch.
                Err(mpsc::TryRecvError::Disconnected) => {
                    if job.result.is_none() {
                        job.result = Some(Err(
                            "Warren stopped working on this unexpectedly. Try again.".to_owned(),
                        ));
                        finished = true;
                    }
                    break;
                }
            }
        }
        if finished {
            self.health.soon();
            let clean = job.problems().is_empty();
            if let Ok(state) = self.store.state() {
                self.state = state;
            }
            if clean {
                self.job = None;
            }
        }
    }

    /// Tells the Command Palette extension what the projects look like.
    fn publish(&self) {
        let Some(server) = &self.server else { return };
        let projects = self
            .catalog
            .as_ref()
            .map(|c| c.values().collect::<Vec<_>>())
            .unwrap_or_default();
        let projects = projects
            .into_iter()
            .map(|project| {
                let status = self.state.status(project);
                let (_, words) = status_words(project, &self.state, status);
                warren_ipc::ProjectInfo {
                    id: project.id.to_string(),
                    name: project.name.clone(),
                    initials: project.initials.clone(),
                    color: project.color.clone(),
                    status: match status {
                        ProjectStatus::Here => warren_ipc::Status::Here,
                        ProjectStatus::Running => warren_ipc::Status::Running,
                        ProjectStatus::Stopped => warren_ipc::Status::Stopped,
                        ProjectStatus::NeedsAttention => warren_ipc::Status::NeedsAttention,
                    },
                    words,
                }
            })
            .collect();
        let busy = self
            .job
            .as_ref()
            .filter(|j| j.running())
            .map(|j| j.target.to_string());
        server.publish(warren_ipc::Snapshot { projects, busy });
    }

    /// Turns time tracking on or off in the settings file; the tracker
    /// reads it within seconds.
    pub(crate) fn set_time_tracking(&mut self, on: bool) -> std::io::Result<()> {
        let file = self.store.settings_file();
        let mut settings = warren_store::Settings::load(&file);
        settings.time_tracking = Some(on);
        let result = settings.save(&file);
        self.tray
            .set_tracking(warren_store::Settings::load(&file).time_tracking());
        result
    }

    fn update_tray(&mut self) {
        let current = self.state.current.as_ref().map(|id| self.project_name(id));
        let (light, text) = match &self.job {
            Some(job) if job.running() => (Light::Busy, format!("Warren: opening {}", job.project)),
            Some(_) => (
                Light::Problem,
                "Warren: something needs attention".to_owned(),
            ),
            None => match (self.health.problem(self.catalog.as_ref().ok()), current) {
                (Some(problem), _) => (Light::Problem, format!("Warren: {problem}")),
                (None, Some(name)) => (Light::Off, format!("Warren: {name}")),
                (None, None) => (Light::Off, "Warren".to_owned()),
            },
        };
        self.tray.show(light, text);
    }

    fn list_page(&mut self, ui: &mut Ui) -> Option<Action> {
        let all = ui.max_rect();
        paint_background(ui);
        let painter = ui.painter().clone();
        let (header, rest) = all.split_top_bottom_at_y(all.top() + HEADER);
        let (body, footer) = rest.split_top_bottom_at_y(all.bottom() - FOOTER);
        let line = Stroke::new(1.0, theme::white(14));
        painter.hline(all.x_range(), header.bottom(), line);
        painter.hline(all.x_range(), footer.top(), line);

        let mut action = self.header(ui, header);
        let mut body = body.shrink2(Vec2::new(14.0, 10.0));
        if let Some(warning) = &self.warning {
            let (top, rest) = body.split_top_bottom_at_y(body.top() + 44.0);
            ui.painter().rect(
                top,
                6.0,
                Color32::from_rgba_unmultiplied(252, 225, 0, 24),
                Stroke::new(1.0, theme::YELLOW),
                StrokeKind::Inside,
            );
            ui.scope_builder(
                UiBuilder::new().max_rect(top.shrink2(Vec2::new(10.0, 4.0))),
                |ui| {
                    ui.label(
                        RichText::new(warning)
                            .font(theme::regular(12.0))
                            .color(theme::TEXT),
                    );
                },
            );
            body = rest.with_min_y(rest.top() + 8.0);
        }
        if let Some(a) = self.body(ui, body) {
            action = Some(a);
        }
        footer_bar(ui, footer.shrink2(Vec2::new(10.0, 0.0))).or(action)
    }

    /// The search field. Typing filters the projects; Enter switches to
    /// the first one found.
    fn header(&mut self, ui: &mut Ui, area: Rect) -> Option<Action> {
        let input = area.shrink2(Vec2::new(14.0, 11.0));
        let response = ui.put(
            input,
            TextEdit::singleline(&mut self.query)
                .id(Id::unique("search projects"))
                .font(theme::regular(14.0))
                .hint_text(RichText::new("Switch to…").color(theme::HINT))
                .align(Align2::LEFT_CENTER)
                .frame(theme::field_frame()),
        );
        if mem::take(&mut self.wants_focus) {
            response.request_focus();
        }
        let escape = ui.input(|i| i.key_pressed(Key::Escape));
        escape.then_some(Action::Hide)
    }

    /// The project the user is in, or the search results while typing.
    fn body(&mut self, ui: &mut Ui, area: Rect) -> Option<Action> {
        if self.snapshots.is_some() {
            self.today = Some((Instant::now(), demo_today()));
        } else if self
            .today
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(30))
        {
            self.today = Some((Instant::now(), time_page::today()));
        }
        let catalog = match &self.catalog {
            Ok(catalog) => catalog,
            Err(err) => {
                let text = format!("Can't read the projects.\n\n{err}");
                ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                    ui.label(
                        RichText::new(text)
                            .font(theme::regular(13.0))
                            .color(theme::RED),
                    );
                });
                return None;
            }
        };
        if catalog.is_empty() {
            ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                ui.label(
                    RichText::new("No projects yet. Add one below.")
                        .font(theme::regular(13.0))
                        .color(theme::QUIET),
                );
            });
            return None;
        }
        if let Some(job) = &self.job {
            let view = flyout::JobView {
                target: &job.target,
                stopping: job.mode == Mode::Stop,
                steps: &job.steps,
                running: job.running(),
                error: match &job.result {
                    Some(Err(err)) => Some(err),
                    _ => None,
                },
            };
            let target = job.target.clone();
            let mode = job.mode;
            let mut picked = None;
            ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                ScrollArea::vertical().id_salt("job").show(ui, |ui| {
                    ui.set_width(area.width());
                    picked = flyout::job(ui, catalog, &view);
                });
            });
            return match picked? {
                flyout::JobAction::TryAgain => Some(Action::Run(target, mode)),
                flyout::JobAction::Edit => Some(Action::Edit(target)),
                flyout::JobAction::Dismiss => Some(Action::Dismiss),
            };
        }
        let busy = false;
        let query = self.query.trim().to_lowercase();
        if !query.is_empty() {
            let found: Vec<&Project> = catalog
                .values()
                .filter(|p| {
                    p.name.to_lowercase().contains(&query) || p.id.as_str().contains(&query)
                })
                .collect();
            return self.results(ui, area, &found, busy);
        }

        // The project in the card: the one whose desktop the user is on,
        // else Warren's current one.
        let focus = self
            .on_desktop_of
            .clone()
            .or_else(|| self.state.current.clone())
            .and_then(|id| catalog.get(&id));
        let place = focus.map(|project| self.place_of(&project.id));
        let mut others: Vec<&Project> = catalog
            .values()
            .filter(|p| focus.is_none_or(|f| f.id != p.id))
            .collect();
        // Open projects first.
        others.sort_by_key(|p| self.state.status(p) == ProjectStatus::Stopped);

        let mut action = None;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical().id_salt("flyout").show(ui, |ui| {
                ui.set_width(area.width());
                if !others.is_empty() {
                    ui.label(
                        RichText::new(if focus.is_some() {
                            "Other projects"
                        } else {
                            "Projects"
                        })
                        .font(theme::regular(12.5))
                        .color(theme::QUIET),
                    );
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        if self.on_desktop_of.is_some() && flyout::home_chip(ui).clicked() {
                            action = Some(Action::Home);
                        }
                        for project in &others {
                            let open = self.state.status(project) != ProjectStatus::Stopped;
                            if flyout::chip(ui, project, open).clicked() && !busy {
                                action = Some(Action::Run(project.id.clone(), Mode::Switch));
                            }
                        }
                    });
                    ui.add_space(14.0);
                }
                match (focus, place) {
                    (Some(project), Some(place)) => {
                        let picked = flyout::card(ui, project, &self.state, place, busy, &self.health);
                        action = match picked {
                            Some(flyout::CardAction::Switch) => {
                                Some(Action::Run(project.id.clone(), Mode::Switch))
                            }
                            Some(flyout::CardAction::Stop) => {
                                Some(Action::Run(project.id.clone(), Mode::Stop))
                            }
                            Some(flyout::CardAction::Edit) => {
                                Some(Action::Edit(project.id.clone()))
                            }
                            None => action.take(),
                        };
                        if place != flyout::Where::Away
                            && !self.also_here.is_empty()
                            && let Some(loose) = flyout::also_here(ui, &self.also_here, busy)
                        {
                            action = Some(Action::AddToProject(project.id.clone(), loose));
                        }
                    }
                    _ => {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("No project open")
                                .font(theme::bold(16.0))
                                .color(theme::TEXT),
                        );
                        ui.label(
                            RichText::new(
                                "Pick a project above. Warren gives it its own desktop and opens everything it needs.",
                            )
                            .font(theme::regular(13.0))
                            .color(theme::QUIET),
                        );
                    }
                }
                if let Some((_, today)) = &self.today {
                    ui.add_space(16.0);
                    time_page::today_section(ui, catalog, today, focus.map(|p| &p.id));
                }
            });
        });
        action
    }

    /// Projects that match the search, one row each.
    fn results(&self, ui: &mut Ui, area: Rect, found: &[&Project], busy: bool) -> Option<Action> {
        let mut action = None;
        if !busy
            && ui.input(|i| i.key_pressed(Key::Enter))
            && let Some(first) = found.first()
        {
            action = Some(Action::Run(first.id.clone(), Mode::Switch));
        }
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            if found.is_empty() {
                ui.label(
                    RichText::new("No project matches.")
                        .font(theme::regular(13.0))
                        .color(theme::QUIET),
                );
            }
            ScrollArea::vertical().id_salt("results").show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for project in found {
                    let here = self.on_desktop_of.as_ref() == Some(&project.id)
                        && self.state.current.as_ref() != Some(&project.id);
                    // Warren's last project, while the user looks at another
                    // desktop: open, but not "here".
                    let away = self.on_desktop_of.as_ref() != Some(&project.id)
                        && (self.on_desktop_of.is_some() || self.on_other_desktop);
                    if let Some(a) = row(ui, project, &self.state, busy, here, away) {
                        action = Some(a);
                    }
                }
            });
        });
        action
    }
}

struct Demo {
    catalog: Catalog,
    state: State,
    on_desktop_of: Option<ProjectId>,
    on_other_desktop: bool,
    also_here: Vec<Loose>,
    query: String,
    job: Option<Job>,
}

/// Example projects and state for snapshots, the same on every PC.
fn demo(name: &str) -> Demo {
    let files = [
        (
            "burrow-ssh",
            "name = \"Burrow SSH\"\ncolor = \"#0369a1\"\n\
             [[actions]]\nkind = \"app\"\nprogram = \"zed\"\nargs = [\"~/Projects/burrow-ssh\"]\n\
             [[actions]]\nkind = \"app\"\nprogram = \"wt\"\nargs = [\"-d\", \"~/Projects/burrow-ssh\"]\nwhen_leaving = \"close\"\n\
             [[actions]]\nkind = \"website\"\nurl = \"https://github.com/KnausDev/burrow-ssh\"\n\
             [[actions]]\nkind = \"open\"\npath = \"~/Projects/burrow-ssh\"\n",
        ),
        (
            "ripgrep",
            "name = \"ripgrep\"\ncolor = \"#7c3aed\"\n\
             [[actions]]\nkind = \"app\"\nprogram = \"zed\"\nargs = [\"~/Projects/ripgrep\"]\n\
             [[actions]]\nkind = \"app\"\nprogram = \"wt\"\nargs = [\"-d\", \"~/Projects/ripgrep\"]\n\
             [[actions]]\nkind = \"website\"\nurl = \"https://github.com/BurntSushi/ripgrep\"\n",
        ),
        (
            "communication",
            include_str!("../../../examples/projects/communication.toml"),
        ),
        (
            "gaming",
            include_str!("../../../examples/projects/gaming.toml"),
        ),
        (
            "accounting",
            "name = \"Accounting 2026\"\ncolor = \"#4338ca\"\n[[actions]]\nkind = \"open\"\npath = \"~/Documents/Accounting\"\n",
        ),
    ];
    let mut catalog = Catalog::new();
    for (id, text) in files {
        if let Ok(project) = parse_project(id, text) {
            catalog.insert(project.id.clone(), project);
        }
    }
    let id = |s: &str| ProjectId::new(s).ok();
    let mut state = State::default();
    let applied = || ActionState::Applied {
        resources: Vec::new(),
    };
    let clean = name.starts_with("demo-switch") || name == "demo-today" || name == "demo-pick";
    if let Some(my_app) = id("burrow-ssh") {
        let record = state.projects.entry(my_app.clone()).or_default();
        record.desktop = Some("demo-1".to_owned());
        record.actions.insert(ActionIndex(0), applied());
        record.actions.insert(ActionIndex(1), applied());
        record.actions.insert(
            ActionIndex(2),
            ActionState::Failed {
                reason: "the browser did not open a window".to_owned(),
            },
        );
        record
            .actions
            .insert(ActionIndex(3), ActionState::ClosedByUser);
        if clean {
            record.actions.insert(ActionIndex(2), applied());
            record.actions.insert(ActionIndex(3), applied());
        }
        if name != "demo-today" {
            state.current = Some(my_app);
        }
    }
    if let Some(communication) = id("ripgrep") {
        let record = state.projects.entry(communication).or_default();
        record.desktop = Some("demo-2".to_owned());
        record.actions.insert(ActionIndex(0), applied());
        record.actions.insert(ActionIndex(1), applied());
    }
    let away = name == "demo-away" || name == "demo-today";
    Demo {
        catalog,
        on_desktop_of: if away { None } else { state.current.clone() },
        on_other_desktop: away,
        also_here: if name == "demo" {
            vec![Loose {
                name: "Spotify".to_owned(),
                kind: warren_core::config::RawKind::App,
                program: r"C:\Apps\Spotify\Spotify.exe".to_owned(),
                window: 0,
                process: warren_core::state::ProcessIdentity { pid: 0, started: 0 },
            }]
        } else {
            Vec::new()
        },
        state,
        job: demo_job(name),
        query: match name {
            "demo-search" => "a".to_owned(),
            "demo-pick" => "bur".to_owned(),
            _ => String::new(),
        },
    }
}

/// Made-up time for today, for snapshots.
fn demo_today() -> Vec<warren_core::time::ProjectTime> {
    use warren_core::time::{AppTime, ProjectTime};
    let app = |app: &str, minutes: u64| AppTime {
        app: app.to_owned(),
        seconds: minutes * 60,
    };
    let project = |project: &str, apps: Vec<AppTime>| ProjectTime {
        project: project.to_owned(),
        seconds: apps.iter().map(|a| a.seconds).sum(),
        apps,
    };
    vec![
        project(
            "burrow-ssh",
            vec![
                app("Zed", 154),
                app("Firefox", 47),
                app("Windows Terminal", 31),
            ],
        ),
        project("ripgrep", vec![app("Zed", 72), app("Windows Terminal", 18)]),
        project(
            "communication",
            vec![app("Discord", 24), app("Thunderbird", 16)],
        ),
        project("", vec![app("File Explorer", 12)]),
    ]
}

/// A made-up switch from Gaming to Burrow SSH, running or finished with a problem.
fn demo_job(name: &str) -> Option<Job> {
    use warren_core::plan::{Step, UndoReason};
    // `demo-switch-N`: the first N steps of a switch that goes well.
    let partial: Option<usize> = name
        .strip_prefix("demo-switch-")
        .and_then(|n| n.parse().ok());
    let running = name == "demo-switching" || partial.is_some();
    if !running && name != "demo-problem" {
        return None;
    }
    let target = ProjectId::new("burrow-ssh").ok()?;
    let gaming = ProjectId::new("gaming").ok()?;
    let done = |step| StepReport {
        step,
        outcome: Outcome::Done,
    };
    let apply = |action| Step::Apply {
        project: target.clone(),
        action: ActionIndex(action),
    };
    let mut steps = vec![
        done(Step::Undo {
            project: gaming,
            action: ActionIndex(2),
            reason: UndoReason::Leaving,
        }),
        done(Step::EnsureDesktop {
            project: target.clone(),
        }),
        done(Step::GoToDesktop {
            project: target.clone(),
        }),
        done(apply(0)),
        done(apply(1)),
    ];
    if let Some(n) = partial {
        steps.push(done(apply(2)));
        steps.push(done(apply(3)));
        steps.truncate(n);
    }
    if !running {
        steps.push(StepReport {
            step: apply(2),
            outcome: Outcome::Blocked(
                "Port 8000 on this PC is used by node.exe (PID 4120), which Warren did not start."
                    .to_owned(),
            ),
        });
        steps.push(done(apply(3)));
    }
    let (sender, inbox) = mpsc::channel();
    // Kept open, so the snapshot shows a switch at work, not one that
    // stopped answering.
    std::mem::forget(sender);
    Some(Job {
        project: "Burrow SSH".to_owned(),
        target,
        mode: Mode::Switch,
        steps,
        result: (!running).then_some(Ok(())),
        inbox,
    })
}

/// Where the projects are. Versions before 0.2 kept them in AppData; they
/// are copied over once.
fn default_store(snapshots: bool) -> Store {
    let store = Store::default_locations();
    if !snapshots && std::env::var_os("WARREN_DIR").is_none() {
        let _ = store.adopt_old_locations();
    }
    store
}

/// Takes commands from the Command Palette extension.
/// Tells the app when a project file appears, changes or goes away, so
/// projects an assistant writes show up without reopening anything.
fn watch_projects(dir: PathBuf, requests: Requests) {
    fn fingerprint(dir: &Path) -> Vec<(PathBuf, Option<std::time::SystemTime>, u64)> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut files: Vec<_> = entries
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "toml"))
            .map(|e| {
                let meta = e.metadata().ok();
                let modified = meta.as_ref().and_then(|m| m.modified().ok());
                (e.path(), modified, meta.map_or(0, |m| m.len()))
            })
            .collect();
        files.sort();
        files
    }
    std::thread::spawn(move || {
        let mut seen = fingerprint(&dir);
        loop {
            thread::sleep(Duration::from_secs(2));
            let now = fingerprint(&dir);
            if now != seen {
                seen = now;
                requests.send(Request::ProjectsChanged);
            }
        }
    });
}

fn serve_others(requests: &Requests) -> Option<warren_ipc::Server> {
    let requests = requests.clone();
    warren_ipc::Server::start(move |command| {
        let (project, mode) = match command {
            warren_ipc::Command::Switch { project } => (project, Mode::Switch),
            warren_ipc::Command::Stop { project } => (project, Mode::Stop),
            other => {
                let request = match other {
                    warren_ipc::Command::Show => Request::Show,
                    warren_ipc::Command::ToggleAtPointer => Request::ToggleAtPointer,
                    _ => return,
                };
                requests.send(request);
                return;
            }
        };
        let request = match ProjectId::new(project) {
            Ok(id) => Request::Run(id, mode),
            Err(_) => return,
        };
        requests.send(request);
    })
    .ok()
}

fn run_job(
    store: &Store,
    project: &ProjectId,
    mode: Mode,
    sender: &Sender<Progress>,
    ctx: &egui::Context,
) {
    let mut platform = WindowsPlatform::new();
    let result = store.run(&mut platform, project, mode, |step| {
        let _ = sender.send(Progress::Step(step.clone()));
        ctx.request_repaint();
    });
    let _ = sender.send(Progress::Finished(result.map_err(|e| describe(&e))));
    ctx.request_repaint();
}

/// One project: its colour and initials, name, status, and Stop when open.
/// `desktop_here`: the user is on this project's desktop, but Warren still
/// counts another project as current. The row then offers "Switch here".
fn row(
    ui: &mut Ui,
    project: &Project,
    state: &State,
    busy: bool,
    desktop_here: bool,
    away: bool,
) -> Option<Action> {
    let size = Vec2::new(ui.available_width(), ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let status = match state.status(project) {
        ProjectStatus::Here if away => ProjectStatus::Running,
        status => status,
    };
    let painter = ui.painter();
    if response.hovered() && !busy {
        painter.rect_filled(rect, 6.0, theme::white(18));
    }
    if status == ProjectStatus::Here {
        painter.rect_filled(
            Rect::from_min_size(
                rect.left_top() + Vec2::new(0.0, 16.0),
                Vec2::new(3.0, ROW - 32.0),
            ),
            2.0,
            theme::ACCENT,
        );
    }
    let badge = Rect::from_center_size(
        Pos2::new(rect.left() + 32.0, rect.center().y),
        Vec2::splat(34.0),
    );
    flyout::badge(ui, badge, project, 7.0, 14.0);

    // The text stops before the buttons; what does not fit ends in "…"
    // and the whole of it shows on hover.
    let buttons_left = match (busy, desktop_here) {
        (true, _) => rect.right() - 8.0,
        (false, true) => rect.right() - 242.0,
        (false, false) => rect.right() - 140.0,
    };
    let text_left = rect.left() + 60.0;
    let name = one_line(
        ui,
        &project.name,
        theme::bold(14.0),
        theme::TEXT,
        buttons_left - text_left,
    );
    painter.galley(
        Pos2::new(text_left, rect.center().y - 9.0 - name.size().y / 2.0),
        name,
        theme::TEXT,
    );
    let (dot, words) = if desktop_here {
        (theme::ACCENT, "You are on its desktop".to_owned())
    } else {
        status_words(project, state, status)
    };
    painter.circle_filled(Pos2::new(text_left + 4.0, rect.center().y + 11.0), 4.0, dot);
    let status_line = one_line(
        ui,
        &words,
        theme::regular(12.5),
        theme::QUIET,
        buttons_left - text_left - 14.0,
    );
    let cut = status_line.elided;
    painter.galley(
        Pos2::new(
            text_left + 14.0,
            rect.center().y + 11.0 - status_line.size().y / 2.0,
        ),
        status_line,
        theme::QUIET,
    );
    let response = if cut {
        response.on_hover_text(words)
    } else {
        response
    };

    let mut action = None;
    let open = status != ProjectStatus::Stopped;
    if desktop_here && !busy {
        let switch = Rect::from_center_size(
            Pos2::new(rect.right() - 186.0, rect.center().y),
            Vec2::new(96.0, 30.0),
        );
        let button = egui::Button::new(
            RichText::new("Switch here")
                .font(theme::regular(13.0))
                .color(Color32::from_gray(20)),
        )
        .fill(theme::ACCENT);
        if ui
            .put(switch, button)
            .on_hover_text("Finish the switch: leave the previous project as it is set up to")
            .clicked()
        {
            action = Some(Action::Run(project.id.clone(), Mode::Switch));
        }
    }
    if !busy {
        let edit = Rect::from_center_size(
            Pos2::new(rect.right() - 104.0, rect.center().y),
            Vec2::new(56.0, 30.0),
        );
        let edit_response = ui.put(
            edit,
            egui::Button::new(RichText::new("Edit").font(theme::regular(13.0))),
        );
        if edit_response.clicked() {
            action = Some(Action::Edit(project.id.clone()));
        }
    }
    if open && !busy {
        let stop = Rect::from_center_size(
            Pos2::new(rect.right() - 40.0, rect.center().y),
            Vec2::new(60.0, 30.0),
        );
        let stop_response = ui.put(
            stop,
            egui::Button::new(RichText::new("Stop").font(theme::regular(13.0))),
        );
        if stop_response
            .on_hover_text("Close everything Warren opened for this project")
            .clicked()
        {
            action = Some(Action::Run(project.id.clone(), Mode::Stop));
        }
    }
    if action.is_none() && response.clicked() && !busy {
        action = Some(Action::Run(project.id.clone(), Mode::Switch));
    }
    action
}

fn status_words(project: &Project, state: &State, status: ProjectStatus) -> (Color32, String) {
    match status {
        ProjectStatus::Here => (theme::GREEN, "You are here".to_owned()),
        ProjectStatus::Running => (theme::GREEN, "Open on its desktop".to_owned()),
        ProjectStatus::Stopped => (theme::GRAY, "Not open".to_owned()),
        ProjectStatus::NeedsAttention => {
            let record = state.project(&project.id);
            let first = record.and_then(|r| {
                r.actions.values().find_map(|a| match a {
                    ActionState::Failed { reason } => Some(reason.clone()),
                    ActionState::ClosedByUser => {
                        Some("something was closed outside Warren".to_owned())
                    }
                    ActionState::Applied { .. } => None,
                })
            });
            (
                theme::YELLOW,
                first.unwrap_or_else(|| "needs attention".to_owned()),
            )
        }
    }
}

fn footer_bar(ui: &mut Ui, area: Rect) -> Option<Action> {
    let mut action = None;
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        ui.horizontal_centered(|ui| {
            let button = |text: &str| {
                egui::Button::new(RichText::new(text).font(theme::regular(13.0)))
                    .min_size(Vec2::new(0.0, 32.0))
            };
            if ui.add(button("Open Warren")).clicked() {
                action = Some(Action::OpenWindow);
            }
            if ui.add(button("Add project")).clicked() {
                action = Some(Action::Add);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(button("Quit")).clicked() {
                    action = Some(Action::Quit);
                }
            });
        });
    });
    action
}

fn save_png(path: &std::path::Path, image: &egui::ColorImage) -> anyhow::Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let [width, height] = image.resolution();
    let mut encoder = png::Encoder::new(file, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
    writer.write_image_data(&bytes)?;
    Ok(())
}

fn paint_background(ui: &Ui) {
    // Snapshots have no blurred desktop behind them; an opaque fill shows
    // the contrast the user gets.
    let alpha = if std::env::var_os("WARREN_SNAPSHOTS").is_some() {
        255
    } else if theme::has_mica() {
        // Mica is already a blurred, dark tint.
        24
    } else {
        120
    };
    let fill = Color32::from_rgba_unmultiplied(32, 32, 32, alpha);
    ui.painter().rect_filled(ui.max_rect(), 0.0, fill);
}

/// An error with its causes, on one line.
fn describe(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(cause.to_string().lines().next().unwrap_or_default());
        source = cause.source();
    }
    text
}

impl eframe::App for App {
    /// Also runs while the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(request) = self.inbox.try_recv() {
            self.handle(ctx, request);
        }
        self.poll_job();
        if self.snapshots.is_none() {
            self.health
                .tick(ctx, self.catalog.as_ref().ok(), &self.state);
        }
        self.update_tray();
        self.publish();
        self.snapshot_tick(ctx);
        self.window(ctx);
        if (self.visible || self.main.open)
            && self
                .desktop_checked
                .is_none_or(|at| at.elapsed() > Duration::from_secs(1))
        {
            self.check_desktop();
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let (focused, close_requested) =
            ctx.input(|i| (i.viewport().focused, i.viewport().close_requested()));
        if close_requested && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide(&ctx);
        }
        if !self.visible {
            if ctx.cumulative_frame_nr() < STARTING_FRAMES {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
        } else {
            match focused {
                Some(true) => self.had_focus = true,
                // Switching desktops takes the focus too; keep the flyout
                // open while Warren works so the user sees the steps.
                Some(false) if self.had_focus && !self.job.as_ref().is_some_and(Job::running) => {
                    self.hide(&ctx)
                }
                _ => {}
            }
        }
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        match &mut self.page {
            Page::List => {
                if let Some(action) = self.list_page(ui) {
                    self.act(&ctx, action);
                    ctx.request_repaint();
                }
            }
            Page::Add => {
                paint_background(ui);
                let area = ui.max_rect().shrink2(Vec2::new(18.0, 16.0));
                match editor::templates(ui, area) {
                    Some(editor::Picked::Template(draft)) => {
                        self.go(
                            &ctx,
                            Page::Edit(Box::new(Editor::new(
                                *draft,
                                false,
                                self.store.favorites_file(),
                            ))),
                        );
                    }
                    Some(editor::Picked::FromDesktop) => {
                        let draft = self.desktop_draft();
                        self.go(
                            &ctx,
                            Page::Edit(Box::new(Editor::new(
                                draft,
                                false,
                                self.store.favorites_file(),
                            ))),
                        );
                    }
                    Some(editor::Picked::Ai) => self.go(&ctx, Page::Ai(Box::default())),
                    Some(editor::Picked::Cancel) => self.go(&ctx, Page::List),
                    None if escape => self.go(&ctx, Page::List),
                    None => {}
                }
            }
            Page::Ai(page) => {
                paint_background(ui);
                let area = ui.max_rect().shrink2(Vec2::new(18.0, 16.0));
                let exe = crate::system::own_exe();
                match page.show(ui, area, exe.as_deref()) {
                    Some(AiAction::Back) => self.go(&ctx, Page::Add),
                    None if escape => self.go(&ctx, Page::Add),
                    None => {}
                }
            }
            Page::Edit(editor) => {
                paint_background(ui);
                match editor.show(ui, escape) {
                    Some(EditorAction::Save) => self.save(&ctx),
                    Some(EditorAction::Cancel) => self.go(&ctx, Page::List),
                    Some(EditorAction::Delete) => self.delete(&ctx),
                    None => {}
                }
            }
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }
}
