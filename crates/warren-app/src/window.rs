//! The main window: every project in a list, the chosen one in detail,
//! the editor, and Settings. It is a second window of the same app, so it
//! shares the projects, the state and the running switch with the flyout.

use eframe::egui::{
    self, Align, Align2, CentralPanel, Color32, Frame, Layout, Pos2, Rect, RichText, ScrollArea,
    Sense, Stroke, TextEdit, Ui, UiBuilder, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};
use warren_core::model::{Host, Project, ProjectId};
use warren_core::plan::Catalog;
use warren_core::state::ProjectStatus;
use warren_ipc::burrow::{Burrow, STORE_URL};
use warren_store::{Favorites, Hotkey, Settings};

use super::{App, Mode, Request};
use crate::ai::{AiAction, AiPage};
use crate::editor::{self, Draft, Editor, EditorAction};
use crate::flyout;
use crate::hotkey::Binding;
use crate::{icons, system, theme};

const SIDEBAR: f32 = 270.0;
const BACKGROUND: Color32 = Color32::from_rgb(0x2b, 0x2b, 0x2b);
const SIDEBAR_BACKGROUND: Color32 = Color32::from_rgb(0x20, 0x20, 0x20);

#[derive(Default)]
pub struct MainWindow {
    pub open: bool,
    /// Bring the window to the front on the next frame.
    raise: bool,
    selected: Option<ProjectId>,
    page: WindowPage,
    search: String,
    /// The Settings page's form.
    settings: Option<SettingsForm>,
    /// The AI page was opened from Add project, not from Settings.
    ai_from_add: bool,
    /// The window Mica was put behind, as a number.
    mica_on: Option<isize>,
}

#[derive(Default)]
enum WindowPage {
    #[default]
    Project,
    Settings,
    Time(Box<super::time_page::TimePage>),
    Add,
    Ai(Box<AiPage>),
    Edit(Box<Editor>),
}

/// What the Settings page shows and edits, read when it opens.
struct SettingsForm {
    hotkey: String,
    time_tracking: bool,
    idle_minutes: String,
    no_idle_apps: String,
    untracked_apps: String,
    starts_with_windows: bool,
    favorites: Favorites,
    burrow: Burrow,
    computers: Vec<Computer>,
    /// The last thing Settings did, in words, and whether it went wrong.
    note: Option<(String, bool)>,
}

/// Another computer projects can run things on.
struct Computer {
    /// Its alias in `~/.ssh/config`.
    alias: String,
    /// Names of the projects that run something there.
    projects: Vec<String>,
    in_config: bool,
    /// The last test: what it found, or why it failed.
    result: Option<Result<String, String>>,
    testing: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
}

/// SSH hosts from `~/.ssh/config` and from the projects, with the projects
/// that use each.
fn computers(catalog: Option<&Catalog>) -> Vec<Computer> {
    let configured = warren_mcp::ssh_hosts();
    let mut found: std::collections::BTreeMap<String, Vec<String>> = configured
        .iter()
        .map(|alias| (alias.clone(), Vec::new()))
        .collect();
    for project in catalog.into_iter().flat_map(|c| c.values()) {
        for action in &project.actions {
            if let Host::Ssh(alias) = &action.host {
                let users = found.entry(alias.clone()).or_default();
                if !users.contains(&project.name) {
                    users.push(project.name.clone());
                }
            }
        }
    }
    found
        .into_iter()
        .map(|(alias, projects)| Computer {
            in_config: configured.contains(&alias),
            alias,
            projects,
            result: None,
            testing: None,
        })
        .collect()
}

/// What a page of the window wants done.
enum WindowAction {
    Select(ProjectId),
    Run(ProjectId, Mode),
    Edit(ProjectId),
    Page(WindowPage),
    NewProject(Draft),
    Save,
    Delete,
    Dismiss,
    SaveHotkey,
    TimeTracking(bool),
    SaveIdle,
    SaveTimeApps,
    StartWithWindows(bool),
    RemoveFavorite(String),
    OpenFolder,
    /// Connect to another computer to see that it works.
    TestComputer(String),
    /// Add a program open on the project's desktop to the project.
    AddHere(ProjectId, super::also_here::Loose),
}

impl App {
    /// Opens the main window, or brings it to the front.
    pub(super) fn open_window(&mut self, ctx: &egui::Context) {
        if self.visible {
            self.hide(ctx);
        }
        // Start menu names for the actions.
        crate::programs::load(ctx);
        self.reload();
        self.check_desktop();
        self.main.open = true;
        self.main.raise = true;
        if self.main.selected.is_none() {
            self.main.selected = self.state.current.clone();
        }
    }

    /// Draws the main window while it is open. Called every frame.
    pub(super) fn window(&mut self, ctx: &egui::Context) {
        if !self.main.open {
            return;
        }
        let id = ViewportId::from_hash_of("warren-main");
        let mut builder = ViewportBuilder::default()
            .with_title("Warren")
            .with_inner_size([1040.0, 700.0])
            .with_min_inner_size([780.0, 520.0]);
        if let Some(logo) = theme::logo() {
            builder = builder.with_icon(logo);
        }
        let mica = theme::has_mica();
        if mica {
            builder = builder.with_transparent(true);
        }
        let flyout = self.window;
        ctx.show_viewport_immediate(id, builder, |ctx, _class| {
            if mica
                && let Some(flyout) = flyout
                && let Some(window) = theme::other_window(flyout)
                && self.main.mica_on != Some(window.0 as isize)
            {
                theme::mica(window);
                self.main.mica_on = Some(window.0 as isize);
            }
            if std::mem::take(&mut self.main.raise) {
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            if ctx.input(|i| i.viewport().close_requested()) {
                self.main.open = false;
                return;
            }
            let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            let mut action = None;
            let fill = if mica {
                Color32::TRANSPARENT
            } else {
                BACKGROUND
            };
            CentralPanel::default()
                .frame(Frame::NONE.fill(fill))
                .show(ctx, |ui| {
                    let all = ui.max_rect();
                    let (side, content) = all.split_left_right_at_x(all.left() + SIDEBAR);
                    if mica {
                        // Like Windows 11 apps: the sidebar on Mica, the page
                        // on a lighter layer with a round corner.
                        ui.painter().rect(
                            content
                                .with_max_x(content.right() + 12.0)
                                .with_max_y(content.bottom() + 12.0),
                            egui::CornerRadius {
                                nw: 8,
                                ..Default::default()
                            },
                            theme::white(6),
                            Stroke::new(1.0, theme::white(12)),
                            egui::StrokeKind::Inside,
                        );
                    } else {
                        ui.painter().rect_filled(side, 0.0, SIDEBAR_BACKGROUND);
                        ui.painter().vline(
                            side.right(),
                            side.y_range(),
                            Stroke::new(1.0, theme::white(20)),
                        );
                    }
                    if let Some(a) = self.sidebar(ui, side.shrink2(Vec2::new(10.0, 14.0))) {
                        action = Some(a);
                    }
                    if let Some(a) = self.content(ui, content, escape) {
                        action = Some(a);
                    }
                });
            if let Some(action) = action {
                self.window_act(action);
                ctx.request_repaint();
            }
        });
        if self.main.open {
            // Desktop and job changes show up while the window is open.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    fn window_act(&mut self, action: WindowAction) {
        match action {
            WindowAction::Select(id) => {
                self.main.selected = Some(id);
                self.main.page = WindowPage::Project;
            }
            WindowAction::Run(id, mode) => self.start(id, mode),
            WindowAction::Edit(id) => {
                let Some(project) = self.catalog.as_ref().ok().and_then(|c| c.get(&id)) else {
                    return;
                };
                let open = self.state.status(project) != ProjectStatus::Stopped;
                let editor = Editor::new(Draft::edit(project), open, self.store.favorites_file());
                self.main.page = WindowPage::Edit(Box::new(editor));
            }
            WindowAction::Page(page) => {
                if matches!(page, WindowPage::Ai(_)) {
                    self.main.ai_from_add = matches!(self.main.page, WindowPage::Add);
                }
                if matches!(page, WindowPage::Settings) {
                    self.main.settings = Some(self.settings_form());
                }
                self.main.page = page;
            }
            WindowAction::NewProject(draft) => {
                let editor = Editor::new(draft, false, self.store.favorites_file());
                self.main.page = WindowPage::Edit(Box::new(editor));
            }
            WindowAction::Save => {
                let page = std::mem::take(&mut self.main.page);
                let WindowPage::Edit(mut editor) = page else {
                    self.main.page = page;
                    return;
                };
                match self.save_draft(&mut editor) {
                    Some(id) => {
                        self.main.selected = Some(id);
                        self.main.page = WindowPage::Project;
                    }
                    None => self.main.page = WindowPage::Edit(editor),
                }
            }
            WindowAction::Delete => {
                let page = std::mem::take(&mut self.main.page);
                let WindowPage::Edit(mut editor) = page else {
                    self.main.page = page;
                    return;
                };
                if self.delete_draft(&mut editor) {
                    self.main.selected = None;
                    self.main.page = WindowPage::Project;
                } else {
                    self.main.page = WindowPage::Edit(editor);
                }
            }
            WindowAction::Dismiss => self.job = None,
            WindowAction::SaveHotkey => self.save_hotkey(),
            WindowAction::TimeTracking(on) => {
                let note = match self.set_time_tracking(on) {
                    Ok(()) if on => ("Warren keeps track of time.".to_owned(), false),
                    Ok(()) => ("Time tracking is paused.".to_owned(), false),
                    Err(err) => (format!("Could not save the settings: {err}"), true),
                };
                let on = Settings::load(&self.store.settings_file()).time_tracking();
                if let Some(form) = &mut self.main.settings {
                    form.time_tracking = on;
                    form.note = Some(note);
                }
            }
            WindowAction::SaveTimeApps => {
                let split = |text: &str| -> Vec<String> {
                    text.split(',')
                        .map(str::trim)
                        .filter(|a| !a.is_empty())
                        .map(str::to_owned)
                        .collect()
                };
                let Some(form) = &self.main.settings else {
                    return;
                };
                let (no_idle, untracked) = (split(&form.no_idle_apps), split(&form.untracked_apps));
                self.change_settings(
                    |s| {
                        s.no_idle_apps = no_idle;
                        s.untracked_apps = untracked;
                    },
                    || "Saved.".to_owned(),
                );
            }
            WindowAction::SaveIdle => {
                let text = self
                    .main
                    .settings
                    .as_ref()
                    .map(|f| f.idle_minutes.trim().to_owned())
                    .unwrap_or_default();
                match text.parse::<u64>() {
                    Ok(minutes) if (1..=120).contains(&minutes) => {
                        self.change_settings(
                            |s| s.idle_minutes = Some(minutes),
                            || format!("Idle time is taken back after {minutes} min."),
                        );
                    }
                    _ => {
                        if let Some(form) = &mut self.main.settings {
                            form.note =
                                Some(("Idle minutes are a number from 1 to 120.".to_owned(), true));
                        }
                    }
                }
            }
            WindowAction::StartWithWindows(on) => {
                let result = system::set_start_with_windows(on);
                if let Some(form) = &mut self.main.settings {
                    form.starts_with_windows = system::starts_with_windows();
                    form.note = Some(match result {
                        Ok(()) if on => ("Warren starts when you sign in.".to_owned(), false),
                        Ok(()) => ("Warren no longer starts on its own.".to_owned(), false),
                        Err(err) => (format!("Could not change it: {err}"), true),
                    });
                }
            }
            WindowAction::RemoveFavorite(program) => {
                let file = self.store.favorites_file();
                let mut favorites = Favorites::load(&file);
                favorites.apps.retain(|a| a.program != program);
                let result = favorites.save(&file);
                if let Some(form) = &mut self.main.settings {
                    form.favorites = Favorites::load(&file);
                    if let Err(err) = result {
                        form.note = Some((format!("Could not save favorites: {err}"), true));
                    }
                }
            }
            WindowAction::AddHere(id, loose) => {
                self.act_add_here(id, loose);
            }
            WindowAction::TestComputer(alias) => self.test_computer(alias),
            WindowAction::OpenFolder => {
                let dir = self.store.projects_dir.clone();
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
            }
        }
    }

    fn settings_form(&self) -> SettingsForm {
        let settings = Settings::load(&self.store.settings_file());
        SettingsForm {
            hotkey: settings.hotkey_text(),
            time_tracking: settings.time_tracking(),
            idle_minutes: (settings.idle_seconds() / 60).to_string(),
            no_idle_apps: settings.no_idle_apps.join(", "),
            untracked_apps: settings.untracked_apps.join(", "),
            starts_with_windows: system::starts_with_windows(),
            favorites: Favorites::load(&self.store.favorites_file()),
            burrow: Burrow::look(),
            computers: computers(self.catalog.as_ref().ok()),
            note: None,
        }
    }

    /// Registers the global hotkey from the settings file and every
    /// project's own hotkey again.
    pub(super) fn start_hotkey(&mut self) {
        // Frees the old keys first, so the same keys can be taken again.
        self.hotkey = None;
        self.project_keys = project_keys(self.catalog.as_ref().ok());
        let settings = Settings::load(&self.store.settings_file());
        let mut problems = Vec::new();
        let mut bindings = Vec::new();
        match settings.hotkey() {
            None => {}
            Some(Err(problem)) => problems.push(format!("The hotkey does not work: {problem}.")),
            Some(Ok(hotkey)) => bindings.push(Binding {
                hotkey,
                request: Request::ToggleAtPointer,
                taken: format!(
                    "{} is taken by another app, so it does not open Warren. Pick another in Settings.",
                    settings.hotkey_text()
                ),
            }),
        }
        if let Ok(catalog) = &self.catalog {
            for (id, text) in &self.project_keys {
                let name = catalog.get(id).map_or(id.as_str(), |p| p.name.as_str());
                // The project file was checked when it was read.
                let Ok(hotkey) = Hotkey::parse(text) else {
                    continue;
                };
                bindings.push(Binding {
                    hotkey,
                    request: Request::Run(id.clone(), Mode::Switch),
                    taken: format!("{text} for {name} is taken by another app or project."),
                });
            }
        }
        let (listener, taken) = crate::hotkey::listen(bindings, self.requests.clone());
        problems.extend(taken);
        self.hotkey = listener;
        self.hotkey_problem = (!problems.is_empty()).then(|| problems.join(" "));
    }

    /// Registers the keys again when a project's hotkey changed.
    pub(super) fn check_project_keys(&mut self) {
        if project_keys(self.catalog.as_ref().ok()) != self.project_keys {
            self.start_hotkey();
        }
    }

    /// Connects to a computer in the background; Settings shows the result.
    fn test_computer(&mut self, alias: String) {
        let ctx = self.requests.context();
        let Some(form) = &mut self.main.settings else {
            return;
        };
        let Some(computer) = form.computers.iter_mut().find(|c| c.alias == alias) else {
            return;
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        let host = Host::Ssh(alias);
        let spawned = std::thread::Builder::new()
            .name("test computer".into())
            .spawn(move || {
                let result = warren_platform_windows::WindowsPlatform::new().check_host(&host);
                let _ = sender.send(result);
                ctx.request_repaint();
            });
        if spawned.is_ok() {
            computer.result = None;
            computer.testing = Some(receiver);
        }
    }

    /// Changes the settings file and says how it went on the Settings page.
    fn change_settings(
        &mut self,
        change: impl FnOnce(&mut Settings),
        done: impl FnOnce() -> String,
    ) {
        let file = self.store.settings_file();
        let mut settings = Settings::load(&file);
        change(&mut settings);
        let note = match settings.save(&file) {
            Ok(()) => (done(), false),
            Err(err) => (format!("Could not save the settings: {err}"), true),
        };
        let settings = Settings::load(&file);
        if let Some(form) = &mut self.main.settings {
            form.time_tracking = settings.time_tracking();
            form.idle_minutes = (settings.idle_seconds() / 60).to_string();
            form.no_idle_apps = settings.no_idle_apps.join(", ");
            form.untracked_apps = settings.untracked_apps.join(", ");
            form.note = Some(note);
        }
    }

    fn save_hotkey(&mut self) {
        let Some(form) = &self.main.settings else {
            return;
        };
        let text = form.hotkey.trim().to_owned();
        // Keep the other settings as they are.
        let mut settings = Settings::load(&self.store.settings_file());
        settings.hotkey = Some(text.clone());
        if let Some(Err(problem)) = settings.hotkey() {
            if let Some(form) = &mut self.main.settings {
                form.note = Some((format!("{problem}."), true));
            }
            return;
        }
        if let Err(err) = settings.save(&self.store.settings_file()) {
            if let Some(form) = &mut self.main.settings {
                form.note = Some((format!("Could not save the settings: {err}"), true));
            }
            return;
        }
        self.start_hotkey();
        let note = match (&self.hotkey_problem, text.is_empty()) {
            (Some(problem), _) => (problem.clone(), true),
            (None, true) => ("The hotkey is off.".to_owned(), false),
            (None, false) => (format!("{text} now opens Warren."), false),
        };
        if let Some(form) = &mut self.main.settings {
            form.note = Some(note);
        }
    }

    // ---- sidebar ----------------------------------------------------------

    fn sidebar(&mut self, ui: &mut Ui, area: Rect) -> Option<WindowAction> {
        let mut action = None;
        let (top, bottom) = area.split_top_bottom_at_y(area.bottom() - 40.0);
        ui.scope_builder(UiBuilder::new().max_rect(top), |ui| {
            ui.label(RichText::new("Warren").font(theme::bold(17.0)));
            ui.add_space(8.0);
            theme::field_frame().show(ui, |ui| {
                ui.add(
                    TextEdit::singleline(&mut self.main.search)
                        .hint_text("Search projects")
                        .frame(Frame::NONE)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(6.0);
            let Ok(catalog) = &self.catalog else {
                return;
            };
            let query = self.main.search.trim().to_lowercase();
            let mut projects: Vec<&Project> = catalog
                .values()
                .filter(|p| query.is_empty() || p.name.to_lowercase().contains(&query))
                .collect();
            projects.sort_by_key(|p| p.name.to_lowercase());
            let (open, stopped): (Vec<&Project>, Vec<&Project>) = projects
                .into_iter()
                .partition(|p| self.state.status(p) != ProjectStatus::Stopped);
            ScrollArea::vertical().id_salt("sidebar").show(ui, |ui| {
                for (heading, group) in [("Open", open), ("Stopped", stopped)] {
                    if group.is_empty() {
                        continue;
                    }
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(heading)
                            .font(theme::regular(12.5))
                            .color(theme::QUIET),
                    );
                    for project in group {
                        if self.sidebar_row(ui, project) {
                            action = Some(WindowAction::Select(project.id.clone()));
                        }
                    }
                }
            });
        });
        ui.scope_builder(UiBuilder::new().max_rect(bottom), |ui| {
            ui.horizontal_centered(|ui| {
                let new =
                    egui::Button::new(RichText::new("+ New project").font(theme::regular(14.0)))
                        .min_size(Vec2::new(0.0, 32.0));
                if ui.add(new).clicked() {
                    action = Some(WindowAction::Page(WindowPage::Add));
                }
                let time = egui::Button::new(RichText::new("Time").font(theme::regular(14.0)))
                    .min_size(Vec2::new(0.0, 32.0));
                if ui.add(time).clicked() {
                    action = Some(WindowAction::Page(WindowPage::Time(Box::default())));
                }
                let settings =
                    egui::Button::new(RichText::new("Settings").font(theme::regular(14.0)))
                        .min_size(Vec2::new(0.0, 32.0));
                if ui.add(settings).clicked() {
                    action = Some(WindowAction::Page(WindowPage::Settings));
                }
            });
        });
        action
    }

    /// One project in the sidebar. True when clicked.
    fn sidebar_row(&self, ui: &mut Ui, project: &Project) -> bool {
        let width = ui.available_width();
        let (row, response) = ui.allocate_exact_size(Vec2::new(width, 40.0), Sense::click());
        let selected = matches!(self.main.page, WindowPage::Project)
            && self.main.selected.as_ref() == Some(&project.id);
        let painter = ui.painter();
        if selected {
            painter.rect_filled(row, 4.0, theme::white(15));
            painter.rect_filled(
                Rect::from_min_size(
                    row.left_center() - Vec2::new(0.0, 9.0),
                    Vec2::new(3.0, 18.0),
                ),
                2.0,
                theme::ACCENT,
            );
        } else if response.hovered() {
            painter.rect_filled(row, 4.0, theme::white(9));
        }
        let badge =
            Rect::from_center_size(row.left_center() + Vec2::new(22.0, 0.0), Vec2::splat(28.0));
        painter.rect_filled(badge, 6.0, theme::project_color(&project.color));
        painter.text(
            badge.center(),
            Align2::CENTER_CENTER,
            &project.initials,
            theme::bold(11.0),
            Color32::WHITE,
        );
        let status = self.state.status(project);
        let (mark, mark_color) = match status {
            ProjectStatus::Here => ("HERE", theme::ACCENT),
            ProjectStatus::Running => ("●", theme::GREEN),
            ProjectStatus::NeedsAttention => ("●", theme::YELLOW),
            ProjectStatus::Stopped => ("", theme::QUIET),
        };
        let name_color = if status == ProjectStatus::Stopped {
            theme::QUIET
        } else {
            theme::TEXT
        };
        let name = flyout::one_line(
            ui,
            &project.name,
            theme::regular(14.0),
            name_color,
            row.width() - 90.0,
        );
        painter.galley(
            Pos2::new(badge.right() + 10.0, row.center().y - name.size().y / 2.0),
            name,
            name_color,
        );
        painter.text(
            row.right_center() - Vec2::new(8.0, 0.0),
            Align2::RIGHT_CENTER,
            mark,
            theme::regular(11.0),
            mark_color,
        );
        response.clicked()
    }

    // ---- content ----------------------------------------------------------

    fn content(&mut self, ui: &mut Ui, area: Rect, escape: bool) -> Option<WindowAction> {
        let inner = area.shrink2(Vec2::new(28.0, 22.0));
        match &mut self.main.page {
            WindowPage::Project => self.project_page(ui, inner),
            WindowPage::Settings => self.settings_page(ui, inner),
            WindowPage::Time(page) => {
                let settings = Settings::load(&self.store.settings_file());
                page.show(
                    ui,
                    inner,
                    self.catalog.as_ref().ok(),
                    settings.time_tracking(),
                    settings.idle_seconds() / 60,
                );
                None
            }
            WindowPage::Add => match editor::templates(ui, inner) {
                Some(editor::Picked::Template(draft)) => Some(WindowAction::NewProject(draft)),
                Some(editor::Picked::FromDesktop) => {
                    Some(WindowAction::NewProject(self.desktop_draft()))
                }
                Some(editor::Picked::Ai) => {
                    Some(WindowAction::Page(WindowPage::Ai(Box::default())))
                }
                Some(editor::Picked::Cancel) => Some(WindowAction::Page(WindowPage::Project)),
                None if escape => Some(WindowAction::Page(WindowPage::Project)),
                None => None,
            },
            WindowPage::Ai(page) => {
                let exe = crate::system::own_exe();
                let back = if self.main.ai_from_add {
                    WindowPage::Add
                } else {
                    WindowPage::Settings
                };
                match page.show(ui, inner, exe.as_deref()) {
                    Some(AiAction::Back) => Some(WindowAction::Page(back)),
                    None if escape => Some(WindowAction::Page(back)),
                    None => None,
                }
            }
            WindowPage::Edit(editor) => {
                let mut picked = None;
                ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                    picked = editor.show(ui, escape);
                });
                match picked? {
                    EditorAction::Save => Some(WindowAction::Save),
                    EditorAction::Delete => Some(WindowAction::Delete),
                    EditorAction::Cancel => Some(WindowAction::Page(WindowPage::Project)),
                }
            }
        }
    }

    fn project_page(&self, ui: &mut Ui, area: Rect) -> Option<WindowAction> {
        let Ok(catalog) = &self.catalog else {
            let err = self.catalog.as_ref().err().cloned().unwrap_or_default();
            ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                ui.label(
                    RichText::new(format!("Can't read the projects.\n\n{err}"))
                        .font(theme::regular(13.0))
                        .color(theme::RED),
                );
            });
            return None;
        };
        let project = self
            .main
            .selected
            .as_ref()
            .and_then(|id| catalog.get(id))
            .or_else(|| self.state.current.as_ref().and_then(|id| catalog.get(id)))
            .or_else(|| catalog.values().next());
        let Some(project) = project else {
            ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                ui.label(RichText::new("No projects yet").font(theme::bold(20.0)));
                ui.label(
                    RichText::new("Add one with + New project, or let an AI assistant set it up from Settings.")
                        .font(theme::regular(14.0))
                        .color(theme::QUIET),
                );
            });
            return None;
        };
        let width = area.width().min(720.0);
        let area = Rect::from_min_size(area.min, Vec2::new(width, area.height()));
        let busy = self.job.as_ref().is_some_and(super::Job::running);
        let mut action = None;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical().id_salt("project").show(ui, |ui| {
                ui.set_width(width);
                if let Some(job) = self.job.as_ref().filter(|j| j.target == project.id) {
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
                    action = match flyout::job(ui, catalog, &view) {
                        Some(flyout::JobAction::TryAgain) => {
                            Some(WindowAction::Run(job.target.clone(), job.mode))
                        }
                        Some(flyout::JobAction::Edit) => {
                            Some(WindowAction::Edit(job.target.clone()))
                        }
                        Some(flyout::JobAction::Dismiss) => Some(WindowAction::Dismiss),
                        None => None,
                    };
                    return;
                }
                let status = self.state.status(project);
                if status == ProjectStatus::Stopped {
                    action = stopped_card(ui, project, busy);
                    return;
                }
                let place = self.place_of(&project.id);
                action = match flyout::card(ui, project, &self.state, place, busy, &self.health) {
                    Some(flyout::CardAction::Switch) => {
                        Some(WindowAction::Run(project.id.clone(), Mode::Switch))
                    }
                    Some(flyout::CardAction::Stop) => {
                        Some(WindowAction::Run(project.id.clone(), Mode::Stop))
                    }
                    Some(flyout::CardAction::Edit) => Some(WindowAction::Edit(project.id.clone())),
                    None => None,
                };
                if place != flyout::Where::Away
                    && self.on_desktop_of.as_ref() == Some(&project.id)
                    && !self.also_here.is_empty()
                    && let Some(loose) = flyout::also_here(ui, &self.also_here, busy)
                {
                    action = Some(WindowAction::AddHere(project.id.clone(), loose));
                }
            });
        });
        action
    }

    // ---- settings ---------------------------------------------------------

    fn settings_page(&mut self, ui: &mut Ui, area: Rect) -> Option<WindowAction> {
        let mut action = None;
        let projects_dir = self.store.projects_dir.clone();
        let hotkey_problem = self.hotkey_problem.clone();
        let Some(form) = &mut self.main.settings else {
            return Some(WindowAction::Page(WindowPage::Settings));
        };
        let width = area.width().min(720.0);
        let area = Rect::from_min_size(area.min, Vec2::new(width, area.height()));
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical().id_salt("settings").show(ui, |ui| {
                ui.set_width(width);
                ui.label(RichText::new("Settings").font(theme::bold(22.0)));
                if let Some((note, problem)) = &form.note {
                    ui.add_space(6.0);
                    let color = if *problem { theme::RED } else { theme::GREEN };
                    ui.label(RichText::new(note).font(theme::regular(13.0)).color(color));
                }

                section(ui, "General");
                ui.label(RichText::new("Hotkey").font(theme::regular(14.0)));
                ui.horizontal(|ui| {
                    theme::field_frame().show(ui, |ui| {
                        ui.add(
                            TextEdit::singleline(&mut form.hotkey)
                                .hint_text("Ctrl+Alt+W")
                                .frame(Frame::NONE)
                                .desired_width(220.0),
                        );
                    });
                    if ui.add(tall("Save")).clicked() {
                        action = Some(WindowAction::SaveHotkey);
                    }
                });
                quiet(ui, "Opens Warren at the mouse pointer from any app, e.g. Ctrl+Alt+W or Win+Shift+Space. Leave it empty to turn it off.");
                if let Some(problem) = &hotkey_problem {
                    ui.label(RichText::new(problem).font(theme::regular(13.0)).color(theme::RED));
                }
                ui.add_space(10.0);
                let mut starts = form.starts_with_windows;
                if ui
                    .checkbox(&mut starts, "Start Warren when you sign in to Windows")
                    .changed()
                {
                    action = Some(WindowAction::StartWithWindows(starts));
                }

                section(ui, "Time tracking");
                let mut tracking = form.time_tracking;
                if ui
                    .checkbox(&mut tracking, "Keep track of time per project and app (also in the tray menu)")
                    .changed()
                {
                    action = Some(WindowAction::TimeTracking(tracking));
                }
                quiet(ui, "Only on this PC, in ~/.config/warren/time: project, app name and times. No window titles.");
                ui.add_space(8.0);
                ui.label(RichText::new("Idle minutes").font(theme::regular(14.0)));
                ui.horizontal(|ui| {
                    theme::field_frame().show(ui, |ui| {
                        ui.add(
                            TextEdit::singleline(&mut form.idle_minutes)
                                .frame(Frame::NONE)
                                .desired_width(60.0),
                        );
                    });
                    if ui.add(tall("Save")).clicked() {
                        action = Some(WindowAction::SaveIdle);
                    }
                });
                quiet(ui, "After this long without a key press or mouse move, the idle time is taken back. Not while an app uses the microphone or camera: a call or meeting counts.");
                ui.add_space(8.0);
                ui.label(RichText::new("Apps that count without input").font(theme::regular(14.0)));
                theme::field_frame().show(ui, |ui| {
                    ui.add(
                        TextEdit::singleline(&mut form.no_idle_apps)
                            .hint_text("e.g. VLC media player")
                            .frame(Frame::NONE)
                            .desired_width(f32::INFINITY),
                    );
                });
                ui.add_space(6.0);
                ui.label(RichText::new("Apps never tracked").font(theme::regular(14.0)));
                theme::field_frame().show(ui, |ui| {
                    ui.add(
                        TextEdit::singleline(&mut form.untracked_apps)
                            .hint_text("e.g. Signal")
                            .frame(Frame::NONE)
                            .desired_width(f32::INFINITY),
                    );
                });
                ui.horizontal(|ui| {
                    quiet(ui, "App names as the Time page shows them, separated by commas.");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(tall("Save")).clicked() {
                            action = Some(WindowAction::SaveTimeApps);
                        }
                    });
                });

                section(ui, "Favorite programs");
                if form.favorites.apps.is_empty() {
                    quiet(ui, "None yet. In the project editor, pick a program and choose Add to favorites; favorites come first in the program list.");
                }
                for app in &form.favorites.apps {
                    ui.horizontal(|ui| {
                        icon_slot(ui, icons::get(ui.ctx(), &app.program));
                        ui.label(RichText::new(&app.name).font(theme::regular(14.0)));
                        ui.label(
                            RichText::new(&app.program)
                                .font(theme::regular(12.0))
                                .color(theme::QUIET),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(tall("Remove")).clicked() {
                                action = Some(WindowAction::RemoveFavorite(app.program.clone()));
                            }
                        });
                    });
                }

                section(ui, "AI assistants");
                quiet(ui, "Claude and Codex can create, edit, open and stop projects for you through Warren's MCP server.");
                ui.add_space(4.0);
                if ui.add(tall("Connect an AI assistant…")).clicked() {
                    action = Some(WindowAction::Page(WindowPage::Ai(Box::default())));
                }

                section(ui, "Computers");
                quiet(ui, "Projects can run containers, commands and services on other computers over SSH. They come from ~/.ssh/config; Warren signs in with your SSH keys.");
                if form.computers.is_empty() {
                    ui.add_space(4.0);
                    quiet(ui, "None yet. Add a Host to ~/.ssh/config to use one.");
                }
                for computer in &mut form.computers {
                    if let Some(receiver) = &computer.testing
                        && let Ok(result) = receiver.try_recv()
                    {
                        computer.result = Some(result);
                        computer.testing = None;
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&computer.alias).font(theme::bold(14.0)));
                        if !computer.projects.is_empty() {
                            ui.label(
                                RichText::new(format!("used by {}", computer.projects.join(", ")))
                                    .font(theme::regular(12.5))
                                    .color(theme::QUIET),
                            );
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let testing = computer.testing.is_some();
                            let button = ui.add_enabled(!testing, tall(if testing { "Testing…" } else { "Test" }));
                            if button.clicked() {
                                action = Some(WindowAction::TestComputer(computer.alias.clone()));
                            }
                        });
                    });
                    if !computer.in_config {
                        ui.label(
                            RichText::new("Not in ~/.ssh/config, so Warren cannot reach it.")
                                .font(theme::regular(12.5))
                                .color(theme::RED),
                        );
                    }
                    match &computer.result {
                        Some(Ok(words)) => {
                            ui.label(RichText::new(words).font(theme::regular(12.5)).color(theme::GREEN));
                        }
                        Some(Err(why)) => {
                            ui.label(RichText::new(why).font(theme::regular(12.5)).color(theme::RED));
                        }
                        None => {}
                    }
                }

                section(ui, "Tunnels");
                match &form.burrow {
                    Burrow::Installed { tunnels } => quiet(
                        ui,
                        &format!(
                            "Burrow SSH is installed with {} tunnel{}. Projects can open them.",
                            tunnels.len(),
                            if tunnels.len() == 1 { "" } else { "s" }
                        ),
                    ),
                    Burrow::NotInstalled => {
                        quiet(ui, "Projects can open SSH tunnels with Burrow SSH, a free app from the Microsoft Store.");
                        ui.add_space(4.0);
                        if ui.add(tall("Get Burrow SSH")).clicked() {
                            editor::open_link(STORE_URL);
                        }
                    }
                }

                section(ui, "Projects");
                quiet(ui, &format!("Each project is a file in {}.", projects_dir.display()));
                ui.add_space(4.0);
                if ui.add(tall("Open the projects folder")).clicked() {
                    action = Some(WindowAction::OpenFolder);
                }

                section(ui, "About");
                quiet(
                    ui,
                    &format!(
                        "Warren Workspaces {}. No accounts and no telemetry: everything stays on this PC.",
                        env!("CARGO_PKG_VERSION")
                    ),
                );
                ui.add_space(20.0);
            });
        });
        action
    }
}

/// A stopped project: what it opens, and a button to open it.
fn stopped_card(ui: &mut Ui, project: &Project, busy: bool) -> Option<WindowAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        let (badge, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
        ui.painter()
            .rect_filled(badge, 6.0, theme::project_color(&project.color));
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            &project.initials,
            theme::bold(16.0),
            Color32::WHITE,
        );
        ui.vertical(|ui| {
            ui.label(RichText::new(&project.name).font(theme::bold(20.0)));
            ui.label(
                RichText::new("Not open")
                    .font(theme::regular(13.0))
                    .color(theme::QUIET),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !busy {
                let open = egui::Button::new(
                    RichText::new("Open project")
                        .font(theme::regular(14.0))
                        .color(Color32::from_gray(20)),
                )
                .fill(theme::ACCENT)
                .min_size(Vec2::new(0.0, 32.0));
                if ui.add(open).clicked() {
                    action = Some(WindowAction::Run(project.id.clone(), Mode::Switch));
                }
            }
            if ui
                .add(
                    egui::Button::new(RichText::new("Edit").font(theme::regular(14.0)))
                        .min_size(Vec2::new(0.0, 32.0)),
                )
                .clicked()
            {
                action = Some(WindowAction::Edit(project.id.clone()));
            }
        });
    });
    ui.add_space(14.0);
    ui.label(
        RichText::new("What it opens")
            .font(theme::regular(12.5))
            .color(theme::QUIET),
    );
    ui.add_space(4.0);
    if project.actions.is_empty() {
        quiet(
            ui,
            "Nothing yet. Edit the project to add apps and websites.",
        );
    }
    for step in &project.actions {
        let (title, detail) = flyout::describe(step);
        ui.horizontal(|ui| {
            icon_slot(ui, icons::for_action(ui.ctx(), &step.kind));
            ui.vertical(|ui| {
                ui.label(RichText::new(title).font(theme::regular(14.0)));
                ui.label(
                    RichText::new(detail)
                        .font(theme::regular(12.0))
                        .color(theme::QUIET),
                );
            });
        });
        ui.add_space(4.0);
    }
    action
}

/// A 20 px square with the icon in it, or empty, so text lines up either way.
fn icon_slot(ui: &mut Ui, icon: Option<egui::TextureHandle>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
    if let Some(icon) = icon {
        flyout::draw_icon(ui, rect, &icon);
    }
}

fn tall(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).font(theme::regular(13.5))).min_size(Vec2::new(0.0, 32.0))
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(20.0);
    ui.label(RichText::new(title).font(theme::bold(16.0)));
    ui.add_space(4.0);
}

fn quiet(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(theme::regular(13.0))
            .color(theme::QUIET),
    );
}

/// Every project that has its own hotkey, with the key as written.
fn project_keys(catalog: Option<&Catalog>) -> Vec<(ProjectId, String)> {
    catalog
        .into_iter()
        .flat_map(|c| c.values())
        .filter_map(|p| p.hotkey.clone().map(|key| (p.id.clone(), key)))
        .collect()
}
