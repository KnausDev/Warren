//! The flyout: projects, their status, and what Warren is doing.

use std::mem;
use std::path::PathBuf;
use std::process::Command;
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
use warren_core::config::{new_id, parse_project};
use warren_core::exec::{Outcome, Report, StepReport};
use warren_core::model::{ActionIndex, Project, ProjectId};
use warren_core::plan::Catalog;
use warren_core::state::{ActionState, ProjectStatus, State};
use warren_platform_windows::WindowsPlatform;
use warren_store::{Mode, Store};
use windows::Win32::Foundation::HWND;

use crate::editor::{self, Draft, Editor, EditorAction};
use crate::flyout::{self, one_line};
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
    Show,
    Quit,
}

/// Sends a request and wakes the app to read it.
#[derive(Clone)]
pub struct Requests {
    sender: Sender<Request>,
    ctx: egui::Context,
}

impl Requests {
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
    OpenFolder,
    Add,
    Edit(ProjectId),
    Quit,
    Hide,
}

enum Page {
    List,
    Add,
    Edit(Box<Editor>),
}

struct App {
    store: Store,
    catalog: Result<Catalog, String>,
    state: State,
    job: Option<Job>,
    page: Page,
    /// Something running that works against Warren, like a tiling window manager.
    warning: Option<String>,
    /// The project whose desktop the user is on, and when that was checked.
    on_desktop_of: Option<ProjectId>,
    /// The user is on a desktop that belongs to no project (like the
    /// desktop they started on).
    on_other_desktop: bool,
    desktop_checked: Option<Instant>,
    query: String,
    wants_focus: bool,
    tray: Tray,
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

const SNAPSHOT_STEPS: [&str; 8] = [
    "list",
    "demo",
    "demo-away",
    "demo-search",
    "add",
    "editor",
    "editor-advanced",
    "template-web-dev",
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
        let tray = Tray::new(&requests)?;
        if let Some(instance) = instance {
            instance.on_second_start({
                let requests = requests.clone();
                move || requests.send(Request::Show)
            });
        }
        let mut app = Self {
            store: Store::default_locations(),
            catalog: Ok(Catalog::new()),
            state: State::default(),
            job: None,
            page: Page::List,
            warning: None,
            on_desktop_of: None,
            on_other_desktop: false,
            desktop_checked: None,
            query: String::new(),
            wants_focus: false,
            tray,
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

    fn show(&mut self, ctx: &egui::Context) {
        self.reload();
        self.warning = WindowsPlatform::new().conflicts();
        self.check_desktop();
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
    }

    fn size(&self) -> Vec2 {
        match self.page {
            Page::Edit(_) => EDITOR_SIZE,
            Page::List | Page::Add => SIZE,
        }
    }

    /// Size and position for the current page, next to the tray.
    fn place(&self, ctx: &egui::Context) {
        let size = self.size();
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        if let Some((x, y)) = system::next_to_tray(size.into(), MARGIN) {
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
        let editor = Editor::new(Draft::edit(project), open);
        self.go(ctx, Page::Edit(Box::new(editor)));
    }

    /// Validates and saves the draft in the editor; stays in the editor
    /// with the reason when that fails.
    fn save(&mut self, ctx: &egui::Context) {
        let Page::Edit(editor) = &mut self.page else {
            return;
        };
        let raw = match editor.draft.to_raw() {
            Ok(raw) => raw,
            Err((action, message)) => return editor.refuse(message, action),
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
            Err(err) => return editor.refuse(err.to_string(), None),
        };
        let project = match parse_project(id.as_str(), &text) {
            Ok(project) => project,
            Err(err) => return editor.refuse(err.to_string(), editor::error_action(&err)),
        };
        let original = catalog.and_then(|c| c.get(&id));
        if editor.open && original.is_some_and(|o| !o.same_layout(&project)) {
            return editor.refuse(
                "The project is open. Stop it to add, remove or reorder actions or change where they run.".to_owned(),
                None,
            );
        }
        if let Err(err) = self.store.save_project(&id, &raw) {
            return editor.refuse(describe(&err), None);
        }
        self.reload();
        self.go(ctx, Page::List);
    }

    fn delete(&mut self, ctx: &egui::Context) {
        let Page::Edit(editor) = &mut self.page else {
            return;
        };
        let Some(id) = editor.draft.id.clone() else {
            return;
        };
        if let Err(err) = self.store.delete_project(&id) {
            return editor.refuse(describe(&err), None);
        }
        self.reload();
        self.go(ctx, Page::List);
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
                self.query = demo.query;
            }
            let page = match (name, first) {
                ("add", _) => Page::Add,
                ("editor", Some(p)) => Page::Edit(Box::new(Editor::new(Draft::edit(&p), false))),
                ("editor-advanced", Some(p)) => {
                    let mut draft = Draft::edit(&p);
                    if let Some(a) = draft.actions.first_mut() {
                        a.advanced = true;
                    }
                    Page::Edit(Box::new(Editor::new(draft, true)))
                }
                ("template-web-dev", _) => {
                    let draft = (editor::TEMPLATES[4].draft)();
                    Page::Edit(Box::new(Editor::new(draft, false)))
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
            Request::Toggle if self.visible => self.hide(ctx),
            Request::Toggle if just_hidden => {}
            Request::Toggle | Request::Show => self.show(ctx),
            Request::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn act(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Run(project, mode) => self.start(project, mode),
            Action::Dismiss => self.job = None,
            Action::OpenFolder => {
                let dir = self.store.projects_dir.clone();
                let _ = std::fs::create_dir_all(&dir);
                let _ = Command::new("explorer.exe").arg(dir).spawn();
            }
            Action::Add => self.go(ctx, Page::Add),
            Action::Edit(id) => self.edit(ctx, &id),
            Action::Quit => self.handle(ctx, Request::Quit),
            Action::Hide => self.hide(ctx),
        }
    }

    /// Runs a switch or stop on a worker thread; the UI follows its steps.
    fn start(&mut self, project: ProjectId, mode: Mode) {
        if self.job.as_ref().is_some_and(Job::running) {
            return;
        }
        let name = self.project_name(&project);
        let (sender, inbox) = mpsc::channel();
        let store = self.store.clone();
        let ctx = self.requests.ctx.clone();
        thread::spawn(move || run_job(&store, &project, mode, &sender, &ctx));
        self.job = Some(Job {
            project: name,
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
        while let Ok(progress) = job.inbox.try_recv() {
            match progress {
                Progress::Step(step) => job.steps.push(step),
                Progress::Finished(result) => {
                    job.result = Some(result.map(|_| ()));
                    finished = true;
                }
            }
        }
        if finished {
            let clean = job.problems().is_empty();
            if let Ok(state) = self.store.state() {
                self.state = state;
            }
            if clean {
                self.job = None;
            }
        }
    }

    fn update_tray(&mut self) {
        let current = self.state.current.as_ref().map(|id| self.project_name(id));
        let (light, text) = match &self.job {
            Some(job) if job.running() => (Light::Busy, format!("Warren: opening {}", job.project)),
            Some(_) => (
                Light::Problem,
                "Warren: something needs attention".to_owned(),
            ),
            None => match current {
                Some(name) => (Light::Off, format!("Warren: {name}")),
                None => (Light::Off, "Warren".to_owned()),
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
        painter.rect_filled(header, 0.0, Color32::from_black_alpha(36));
        painter.rect_filled(footer, 0.0, Color32::from_black_alpha(36));
        let line = Stroke::new(1.0, theme::white(26));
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
        let job_height = self.job.as_ref().map_or(0.0, job_height);
        let (main, job_area) = body.split_top_bottom_at_y(body.bottom() - job_height);
        if let Some(a) = self.body(ui, main) {
            action = Some(a);
        }
        if let Some(job) = &self.job
            && let Some(a) = job_card(ui, job_area, job)
        {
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
        let busy = self.job.as_ref().is_some_and(Job::running);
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
        let place = focus.map(|project| {
            let on_its_desktop = self.on_desktop_of.as_ref() == Some(&project.id);
            let current = self.state.current.as_ref() == Some(&project.id);
            match (on_its_desktop, current) {
                (true, true) => flyout::Where::Here,
                (true, false) => flyout::Where::OnItsDesktop,
                // Without knowing the desktop, trust Warren's record.
                (false, _) if self.on_other_desktop => flyout::Where::Away,
                (false, _) => flyout::Where::Here,
            }
        });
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
                        let picked = flyout::card(ui, project, &self.state, place, busy);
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
    query: String,
}

/// Example projects and state for snapshots, the same on every PC.
fn demo(name: &str) -> Demo {
    let files = [
        (
            "my-app",
            include_str!("../../../examples/projects/my-app.toml"),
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
    if let Some(my_app) = id("my-app") {
        let record = state.projects.entry(my_app.clone()).or_default();
        record.desktop = Some("demo-1".to_owned());
        record.actions.insert(ActionIndex(0), applied());
        record.actions.insert(ActionIndex(1), applied());
        record.actions.insert(
            ActionIndex(2),
            ActionState::Failed {
                reason: "port 8000 on this PC is used by another program".to_owned(),
            },
        );
        record
            .actions
            .insert(ActionIndex(3), ActionState::ClosedByUser);
        state.current = Some(my_app);
    }
    if let Some(communication) = id("communication") {
        let record = state.projects.entry(communication).or_default();
        record.desktop = Some("demo-2".to_owned());
        record.actions.insert(ActionIndex(0), applied());
        record.actions.insert(ActionIndex(1), applied());
    }
    let away = name == "demo-away";
    Demo {
        catalog,
        on_desktop_of: if away { None } else { state.current.clone() },
        on_other_desktop: away,
        state,
        query: if name == "demo-search" {
            "a".to_owned()
        } else {
            String::new()
        },
    }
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
    painter.rect_filled(badge, 7.0, theme::project_color(&project.color));
    painter.text(
        badge.center(),
        Align2::CENTER_CENTER,
        &project.initials,
        theme::bold(14.0),
        Color32::WHITE,
    );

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

fn job_height(job: &Job) -> f32 {
    let lines = if job.running() {
        job.steps.len().min(6) + 1
    } else {
        job.problems().len().min(5) + 1
    };
    40.0 + lines as f32 * 20.0 + if job.running() { 0.0 } else { 36.0 }
}

/// What the running switch is doing, or what went wrong in the last one.
fn job_card(ui: &mut Ui, area: Rect, job: &Job) -> Option<Action> {
    let card = area.shrink2(Vec2::new(2.0, 4.0));
    ui.painter().rect(
        card,
        6.0,
        theme::white(14),
        Stroke::new(1.0, theme::white(24)),
        StrokeKind::Inside,
    );
    let mut action = None;
    ui.scope_builder(
        UiBuilder::new().max_rect(card.shrink2(Vec2::new(14.0, 10.0))),
        |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let verb = match job.mode {
                Mode::Switch => "Opening",
                Mode::Stop => "Stopping",
            };
            if job.running() {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(theme::ACCENT));
                    ui.label(
                        RichText::new(format!("{verb} {}", job.project)).font(theme::bold(13.5)),
                    );
                });
                let skip = job.steps.len().saturating_sub(6);
                for step in &job.steps[skip..] {
                    let (color, mark) = match &step.outcome {
                        Outcome::Done => (theme::GREEN, "✓"),
                        Outcome::Skipped(_) => (theme::GRAY, "–"),
                        Outcome::Blocked(_) => (theme::YELLOW, "!"),
                        Outcome::Failed(_) => (theme::RED, "✕"),
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(mark).color(color).font(theme::bold(13.0)));
                        ui.label(
                            RichText::new(step.step.to_string())
                                .font(theme::regular(12.5))
                                .color(theme::QUIET),
                        );
                    });
                }
            } else {
                ui.label(
                    RichText::new(format!("{} {} needs your attention", verb, job.project))
                        .font(theme::bold(13.5))
                        .color(theme::YELLOW),
                );
                for problem in job.problems().iter().take(5) {
                    ui.label(
                        RichText::new(problem)
                            .font(theme::regular(12.5))
                            .color(theme::QUIET),
                    );
                }
                ui.add_space(6.0);
                if ui
                    .button(RichText::new("OK").font(theme::regular(13.0)))
                    .clicked()
                {
                    action = Some(Action::Dismiss);
                }
            }
        },
    );
    action
}

fn footer_bar(ui: &mut Ui, area: Rect) -> Option<Action> {
    let mut action = None;
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        ui.horizontal_centered(|ui| {
            let button = |text: &str| {
                egui::Button::new(RichText::new(text).font(theme::regular(13.0)))
                    .min_size(Vec2::new(0.0, 32.0))
            };
            if ui.add(button("Projects folder")).clicked() {
                action = Some(Action::OpenFolder);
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
        self.update_tray();
        self.snapshot_tick(ctx);
        if self.visible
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
                        self.go(&ctx, Page::Edit(Box::new(Editor::new(draft, false))));
                    }
                    Some(editor::Picked::Cancel) => self.go(&ctx, Page::List),
                    None if escape => self.go(&ctx, Page::List),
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
