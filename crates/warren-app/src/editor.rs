//! The project editor and the "Add project" templates.
//!
//! The editor works on a [`Draft`]: plain text fields the user can type
//! into freely. Saving turns the draft into a config file and runs the same
//! validation as loading one, so there is exactly one set of rules.

use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, Layout, Rect, RichText, ScrollArea, Sense, Stroke,
    StrokeKind, TextEdit, Ui, UiBuilder, Vec2,
};
use std::path::PathBuf;
use warren_core::config::{ConfigError, RawAction, RawKind, RawProject};
use warren_core::model::{Project, ProjectId, Shutdown, WhenLeaving};

use warren_ipc::burrow::{self, Burrow};
use warren_store::{FavoriteApp, Favorites};

use crate::also_here::Loose;
use crate::theme;

/// Colours offered for a project, the same set Warren picks defaults from.
pub const COLORS: [&str; 8] = [
    "#c2410c", "#b45309", "#15803d", "#0f766e", "#0369a1", "#4f46e5", "#7e22ce", "#be185d",
];

/// One action as the user edits it.
#[derive(Debug, Clone)]
pub struct DraftAction {
    pub kind: RawKind,
    /// The one field every kind has: program, address, app id, path, ...
    pub main: String,
    pub args: String,
    /// The folder a service runs in.
    pub dir: String,
    pub when_leaving: WhenLeaving,
    pub shutdown: Shutdown,
    pub on: String,
    pub ports: String,
    pub start_command: String,
    pub stop_command: String,
    pub health_url: String,
    pub advanced: bool,
}

impl DraftAction {
    pub fn new(kind: RawKind) -> Self {
        Self {
            kind,
            main: String::new(),
            args: String::new(),
            dir: String::new(),
            // A service nobody stops keeps running forever.
            when_leaving: if kind == RawKind::Service {
                WhenLeaving::Stop
            } else {
                WhenLeaving::Keep
            },
            shutdown: Shutdown::Graceful,
            on: String::new(),
            ports: String::new(),
            start_command: String::new(),
            stop_command: String::new(),
            health_url: String::new(),
            advanced: false,
        }
    }

    fn with(kind: RawKind, main: &str, when_leaving: WhenLeaving) -> Self {
        Self {
            main: main.to_owned(),
            when_leaving,
            ..Self::new(kind)
        }
    }

    fn from_raw(raw: &RawAction) -> Self {
        let main = match raw.kind {
            RawKind::App => raw.program.clone(),
            RawKind::Website => raw.url.clone(),
            RawKind::SteamGame => raw.app_id.map(|id| id.to_string()),
            RawKind::Open => raw.path.clone(),
            RawKind::Tunnel => raw.tunnel.clone(),
            RawKind::Compose => raw.dir.clone(),
            RawKind::Command | RawKind::Service => raw.run.clone(),
        };
        let draft = Self {
            kind: raw.kind,
            main: main.unwrap_or_default(),
            args: join_args(&raw.args),
            dir: if raw.kind == RawKind::Service {
                raw.dir.clone().unwrap_or_default()
            } else {
                String::new()
            },
            when_leaving: raw.when_leaving.unwrap_or(WhenLeaving::Keep),
            shutdown: raw.shutdown.unwrap_or(Shutdown::Graceful),
            on: raw.on.clone().unwrap_or_default(),
            ports: raw
                .ports
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            start_command: raw.start_command.clone().unwrap_or_default(),
            stop_command: raw.stop_command.clone().unwrap_or_default(),
            health_url: raw.health_url.clone().unwrap_or_default(),
            advanced: false,
        };
        Self {
            advanced: draft.has_advanced(),
            ..draft
        }
    }

    /// Whether anything under "Advanced" is set, so it opens by itself.
    fn has_advanced(&self) -> bool {
        !(self.args.trim().is_empty()
            && self.on.trim().is_empty()
            && self.ports.trim().is_empty()
            && self.start_command.trim().is_empty()
            && self.stop_command.trim().is_empty()
            && self.health_url.trim().is_empty())
    }

    fn to_raw(&self) -> Result<RawAction, String> {
        let main = some(&self.main);
        let mut raw = RawAction::empty(self.kind);
        match self.kind {
            RawKind::App => raw.program = main,
            RawKind::Website => raw.url = main,
            RawKind::SteamGame => {
                raw.app_id = match main {
                    None => None,
                    Some(text) => Some(
                        text.parse()
                            .map_err(|_| format!("`{text}` is not a Steam app id (a number)"))?,
                    ),
                }
            }
            RawKind::Open => raw.path = main,
            RawKind::Tunnel => raw.tunnel = main,
            RawKind::Compose => raw.dir = main,
            RawKind::Command => raw.run = main,
            RawKind::Service => {
                raw.run = main;
                raw.dir = some(&self.dir);
            }
        }
        if self.kind == RawKind::App {
            raw.args = split_args(&self.args);
        }
        raw.on = some(&self.on);
        raw.when_leaving = (self.when_leaving != WhenLeaving::Keep).then_some(self.when_leaving);
        raw.shutdown = (self.shutdown != Shutdown::Graceful && shows_shutdown(self.kind))
            .then_some(self.shutdown);
        raw.ports = self
            .ports
            .split([',', ' '])
            .filter(|p| !p.trim().is_empty())
            .map(|p| {
                p.trim()
                    .parse()
                    .map_err(|_| format!("`{}` is not a port number", p.trim()))
            })
            .collect::<Result<_, _>>()?;
        raw.start_command = some(&self.start_command);
        raw.stop_command = some(&self.stop_command);
        if has_health_url(self.kind) {
            raw.health_url = some(&self.health_url);
        }
        Ok(raw)
    }

    /// A short name for the action list, like "Zed" or "example.dev".
    fn title(&self) -> String {
        let main = self.main.trim();
        if main.is_empty() {
            return kind_label(self.kind).to_owned();
        }
        let last = |text: &str| {
            text.trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(text)
                .to_owned()
        };
        match self.kind {
            RawKind::App => crate::programs::name_of(main),
            RawKind::Website => main
                .split("://")
                .nth(1)
                .unwrap_or(main)
                .split('/')
                .next()
                .unwrap_or(main)
                .to_owned(),
            RawKind::SteamGame => format!("Steam game {main}"),
            RawKind::Open => last(main),
            RawKind::Compose => "Docker containers".to_owned(),
            RawKind::Tunnel | RawKind::Command | RawKind::Service => main.to_owned(),
        }
    }

    /// What it is, where it runs, and what happens when leaving.
    fn detail(&self) -> String {
        let kind = match self.kind {
            RawKind::App => "App",
            RawKind::Website => "Website",
            RawKind::SteamGame => "Steam",
            RawKind::Open => "File or folder",
            RawKind::Tunnel => "SSH tunnel",
            RawKind::Compose => "Containers",
            RawKind::Command => "Command",
            RawKind::Service => "Service",
        };
        let on = self.on.trim();
        let on = if on.is_empty() || !runs_elsewhere(self.kind) {
            String::new()
        } else {
            format!(" on {on}")
        };
        format!(
            "{kind}{on} · {}",
            crate::flyout::leaving_words(self.when_leaving)
        )
    }
}

fn some(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Arguments as typed: separated by spaces, `"quoted parts"` kept together.
fn split_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.contains(' ') {
                format!("\"{a}\"")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The initials the badge shows: typed ones, else made from the name.
fn badge_initials(draft: &Draft) -> String {
    let typed = draft.initials.trim();
    if typed.is_empty() {
        warren_core::config::initials_from(&draft.name)
    } else {
        typed.to_owned()
    }
}

/// Words for the action kinds, for people who are not developers.
pub fn kind_label(kind: RawKind) -> &'static str {
    match kind {
        RawKind::App => "Open an app",
        RawKind::Website => "Open a website",
        RawKind::SteamGame => "Start a Steam game",
        RawKind::Open => "Open a file or folder",
        RawKind::Tunnel => "SSH tunnel (Burrow SSH)",
        RawKind::Compose => "Start Docker containers",
        RawKind::Command => "Run a command",
        RawKind::Service => "Keep a command running",
    }
}

fn main_label(kind: RawKind) -> (&'static str, &'static str) {
    match kind {
        RawKind::App => ("Program", "notepad, or C:\\Program Files\\App\\app.exe"),
        RawKind::Website => ("Web address", "https://example.com"),
        RawKind::SteamGame => ("Steam app id", "the number in the game's store address"),
        RawKind::Open => ("File or folder", "~\\Documents\\Invoices"),
        RawKind::Tunnel => ("Tunnel name", "as named in Burrow SSH"),
        RawKind::Compose => ("Folder with the compose file", "~/src/my-app"),
        RawKind::Command => ("Command", "make up"),
        RawKind::Service => ("Command", "npm run dev"),
    }
}

fn leaving_label(choice: WhenLeaving) -> &'static str {
    match choice {
        WhenLeaving::Keep => "Leave it open",
        WhenLeaving::Close => "Close it",
        WhenLeaving::Stop => "Stop it",
        WhenLeaving::Remove => "Stop and remove the containers",
    }
}

fn allowed_leaving(kind: RawKind) -> &'static [WhenLeaving] {
    use WhenLeaving::{Close, Keep, Remove, Stop};
    match kind {
        RawKind::App | RawKind::Website | RawKind::SteamGame | RawKind::Open => &[Keep, Close],
        RawKind::Tunnel | RawKind::Command | RawKind::Service => &[Keep, Stop],
        RawKind::Compose => &[Keep, Stop, Remove],
    }
}

fn shows_shutdown(kind: RawKind) -> bool {
    matches!(kind, RawKind::App | RawKind::Website | RawKind::Open)
}

fn runs_elsewhere(kind: RawKind) -> bool {
    matches!(kind, RawKind::Compose | RawKind::Command | RawKind::Service)
}

/// Kinds that can name a web address to check.
fn has_health_url(kind: RawKind) -> bool {
    matches!(kind, RawKind::Compose | RawKind::Service)
}

/// Kinds with a stop command of their own. A service is stopped by ending it.
fn has_stop_command(kind: RawKind) -> bool {
    matches!(kind, RawKind::Compose | RawKind::Command)
}

/// A whole project as the user edits it.
#[derive(Debug, Clone)]
pub struct Draft {
    /// `None` for a new project.
    pub id: Option<ProjectId>,
    pub name: String,
    pub initials: String,
    pub color: String,
    /// An image or a program whose icon to show. Empty for the initials.
    pub icon: String,
    pub own_desktop: bool,
    /// Goes straight to this project, e.g. "Ctrl+Alt+1". Empty for none.
    pub hotkey: String,
    /// Environment variables, one `NAME=value` per line.
    pub env: String,
    pub actions: Vec<DraftAction>,
    /// Windows already open that become the project's own when it is
    /// saved: for a project made from this desktop.
    pub adopt: Vec<Loose>,
}

impl Draft {
    pub fn edit(project: &Project) -> Self {
        let raw = RawProject::from_project(project);
        Self {
            id: Some(project.id.clone()),
            name: raw.name,
            initials: raw.initials.unwrap_or_default(),
            color: raw.color.unwrap_or_else(|| COLORS[0].to_owned()),
            icon: raw.icon.unwrap_or_default(),
            own_desktop: raw.own_desktop.unwrap_or(true),
            hotkey: raw.hotkey.unwrap_or_default(),
            env: raw
                .env
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
                .join("\n"),
            actions: raw.actions.iter().map(DraftAction::from_raw).collect(),
            adopt: Vec::new(),
        }
    }

    fn new(name: &str, color: &str, actions: Vec<DraftAction>) -> Self {
        Self {
            id: None,
            name: name.to_owned(),
            initials: String::new(),
            color: color.to_owned(),
            icon: String::new(),
            own_desktop: true,
            hotkey: String::new(),
            env: String::new(),
            actions,
            adopt: Vec::new(),
        }
    }

    /// A project made of the apps open on this desktop. They stay open
    /// when the user leaves, and it opens on whatever desktop the user is on.
    pub fn from_desktop(open: Vec<Loose>) -> Self {
        let actions = open
            .iter()
            .map(|l| DraftAction::with(l.kind, &l.program, WhenLeaving::Keep))
            .collect();
        let mut draft = Self::new("New project", COLORS[1], actions);
        draft.own_desktop = false;
        draft.adopt = open;
        draft
    }

    /// What switching to and away from the project does, in one paragraph.
    fn story(&self) -> String {
        if self.actions.is_empty() {
            return "Nothing opens yet.".to_owned();
        }
        let names = |items: Vec<String>| match items.len() {
            0 => String::new(),
            1 => items[0].clone(),
            n => format!("{} and {}", items[..n - 1].join(", "), items[n - 1]),
        };
        let all = names(self.actions.iter().map(DraftAction::title).collect());
        let mut text = format!("When you switch here: {all} open.");
        let undone: Vec<String> = self
            .actions
            .iter()
            .filter(|a| a.when_leaving.undoes())
            .map(DraftAction::title)
            .collect();
        if undone.is_empty() {
            text.push_str(" When you leave, everything stays open.");
        } else if undone.len() == self.actions.len() {
            text.push_str(" When you leave, everything closes.");
        } else {
            text.push_str(&format!(
                " When you leave: {} close, the rest stays.",
                names(undone)
            ));
        }
        text
    }

    pub fn to_raw(&self) -> Result<RawProject, (Option<usize>, String)> {
        let actions = self
            .actions
            .iter()
            .enumerate()
            .map(|(i, a)| a.to_raw().map_err(|e| (Some(i), e)))
            .collect::<Result<_, _>>()?;
        Ok(RawProject {
            name: self.name.trim().to_owned(),
            initials: some(&self.initials),
            color: Some(self.color.clone()),
            icon: some(&self.icon),
            own_desktop: (!self.own_desktop).then_some(false),
            hotkey: some(&self.hotkey),
            env: parse_env(&self.env).map_err(|e| (None, e))?,
            actions,
        })
    }

    /// How many variables the text sets.
    fn env_count(&self) -> usize {
        self.env.lines().filter(|l| l.contains('=')).count()
    }
}

/// `NAME=value` lines as variables. Blank lines and `#` comments are
/// skipped; the value is everything after the first `=`, as written.
fn parse_env(text: &str) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut env = std::collections::BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim_start();
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            return Err(format!(
                "Environment variables, line {}: write it as NAME=value.",
                n + 1
            ));
        };
        env.insert(name.trim().to_owned(), value.to_owned());
    }
    Ok(env)
}

/// The project's icon: an image, a program's icon, or the initials.
fn icon_detail(ui: &mut Ui, draft: &mut Draft) {
    ui.label(RichText::new("Icon").font(theme::bold(15.0)));
    ui.add_space(4.0);
    ui.label(
        RichText::new(
            "Shown instead of the initials. A .png or .ico file, or a program whose icon to use.",
        )
        .font(theme::regular(13.0))
        .color(theme::QUIET),
    );
    ui.add_space(8.0);
    field(
        ui,
        &mut draft.icon,
        ui.available_width(),
        r"e.g. C:\Icons\my-app.png",
    );
    ui.add_space(12.0);
    let programs: Vec<String> = draft
        .actions
        .iter()
        .filter(|a| a.kind == RawKind::App && !a.main.trim().is_empty())
        .map(|a| a.main.trim().to_owned())
        .collect();
    if !programs.is_empty() {
        ui.label(
            RichText::new("Or use the icon of an app in this project")
                .font(theme::regular(13.0))
                .color(theme::QUIET),
        );
        ui.add_space(4.0);
        for program in programs {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                if let Some(icon) = crate::icons::get(ui.ctx(), &program) {
                    crate::flyout::draw_icon(ui, rect, &icon);
                }
                let name = crate::programs::name_of(&program);
                if ui
                    .selectable_label(
                        draft.icon.trim().eq_ignore_ascii_case(&program),
                        RichText::new(name).font(theme::regular(13.5)),
                    )
                    .clicked()
                {
                    draft.icon = program.clone();
                }
            });
        }
        ui.add_space(8.0);
    }
    if !draft.icon.trim().is_empty() && ui.button("Use the initials").clicked() {
        draft.icon.clear();
    }
}

/// The project's environment variables, as text.
fn env_detail(ui: &mut Ui, env: &mut String) {
    ui.label(RichText::new("Environment variables").font(theme::bold(15.0)));
    ui.add_space(4.0);
    ui.label(
        RichText::new(
            "For every program, command, service and container this project starts, \
             here or on another computer. One NAME=value per line.",
        )
        .font(theme::regular(13.0))
        .color(theme::QUIET),
    );
    ui.add_space(8.0);
    ui.add(
        TextEdit::multiline(env)
            .font(egui::TextStyle::Monospace)
            .desired_width(f32::INFINITY)
            .desired_rows(10)
            .hint_text("APP_ENV=local\nDATABASE_URL=postgres://localhost/my_app"),
    );
    ui.add_space(6.0);
    ui.label(
        RichText::new(
            "They are saved in the project file as plain text, so keep passwords and keys out.",
        )
        .font(theme::regular(12.0))
        .color(theme::HINT),
    );
}

/// The action a validation error is about, to select it.
pub fn error_action(err: &ConfigError) -> Option<usize> {
    match err {
        ConfigError::Action { index, .. } => Some(index.0),
        _ => None,
    }
}

/// Ready-made starting points for "Add project".
pub struct Template {
    pub title: &'static str,
    pub blurb: &'static str,
    pub draft: fn() -> Draft,
}

pub const TEMPLATES: [Template; 5] = [
    Template {
        title: "Empty",
        blurb: "Start from nothing and add what you need.",
        draft: || Draft::new("New project", COLORS[4], Vec::new()),
    },
    Template {
        title: "Office",
        blurb: "A website and a folder, for accounting or admin work.",
        draft: || {
            Draft::new(
                "Office",
                COLORS[3],
                vec![
                    DraftAction::with(RawKind::Website, "https://", WhenLeaving::Close),
                    DraftAction::with(RawKind::Open, "~\\Documents", WhenLeaving::Close),
                ],
            )
        },
    },
    Template {
        title: "Gaming",
        blurb: "Steam, a game and music in the browser.",
        draft: || {
            Draft::new(
                "Gaming",
                COLORS[2],
                vec![
                    DraftAction::with(RawKind::App, "steam", WhenLeaving::Keep),
                    DraftAction::with(RawKind::SteamGame, "", WhenLeaving::Keep),
                    DraftAction::with(
                        RawKind::Website,
                        "https://music.youtube.com",
                        WhenLeaving::Close,
                    ),
                ],
            )
        },
    },
    Template {
        title: "Communication",
        blurb: "Chat and mail apps together on one desktop.",
        draft: || {
            Draft::new(
                "Communication",
                COLORS[6],
                vec![
                    DraftAction::with(RawKind::App, "", WhenLeaving::Keep),
                    DraftAction::with(RawKind::Website, "https://", WhenLeaving::Keep),
                ],
            )
        },
    },
    Template {
        title: "Web development",
        blurb: "Containers, an editor and the app in the browser.",
        draft: || {
            let mut compose =
                DraftAction::with(RawKind::Compose, "~/src/my-app", WhenLeaving::Stop);
            compose.ports = "8000".to_owned();
            compose.advanced = true;
            let mut editor = DraftAction::with(RawKind::App, "code", WhenLeaving::Close);
            editor.args = "~/src/my-app".to_owned();
            editor.advanced = true;
            Draft::new(
                "My App",
                COLORS[0],
                vec![
                    compose,
                    editor,
                    DraftAction::with(
                        RawKind::Website,
                        "http://localhost:8000",
                        WhenLeaving::Close,
                    ),
                ],
            )
        },
    },
];

/// What the editor wants done.
pub enum EditorAction {
    Save,
    Cancel,
    Delete,
}

/// The editor page.
pub struct Editor {
    pub draft: Draft,
    selected: Option<usize>,
    pub error: Option<String>,
    /// The project is open; only edits that keep its actions in place work.
    pub open: bool,
    confirm_delete: bool,
    /// The right side shows the project's environment variables.
    env_open: bool,
    /// The right side shows the project's icon.
    icon_open: bool,
    /// What the forms offer to pick from.
    sources: Sources,
}

/// What the forms offer to pick from: Burrow's tunnels, the user's favorite
/// programs and the installed ones.
struct Sources {
    burrow: Burrow,
    favorites: Favorites,
    favorites_file: PathBuf,
    /// The search text in the program list.
    filter: String,
}

impl Editor {
    pub fn new(draft: Draft, open: bool, favorites_file: PathBuf) -> Self {
        let selected = (!draft.actions.is_empty()).then_some(0);
        Self {
            draft,
            selected,
            error: None,
            open,
            confirm_delete: false,
            env_open: false,
            icon_open: false,
            sources: Sources {
                burrow: Burrow::look(),
                favorites: Favorites::load(&favorites_file),
                favorites_file,
                filter: String::new(),
            },
        }
    }

    pub fn refuse(&mut self, message: String, action: Option<usize>) {
        if action.is_some() {
            self.selected = action;
        }
        self.error = Some(message);
    }

    pub fn show(&mut self, ui: &mut Ui, escape: bool) -> Option<EditorAction> {
        let all = ui.max_rect();
        let header_h = 124.0;
        let footer_h = 56.0;
        let (header, rest) = all.split_top_bottom_at_y(all.top() + header_h);
        let (body, footer) = rest.split_top_bottom_at_y(all.bottom() - footer_h);
        let painter = ui.painter().clone();
        painter.rect_filled(footer, 0.0, Color32::from_black_alpha(36));
        let line = Stroke::new(1.0, theme::white(26));
        painter.hline(all.x_range(), header.bottom(), line);
        painter.hline(all.x_range(), footer.top(), line);

        self.header(ui, header.shrink2(Vec2::new(18.0, 12.0)));
        let body = body.shrink(10.0);
        let (left, right) = body.split_left_right_at_x(body.left() + 300.0);
        self.action_list(ui, left);
        let right = right.with_min_x(right.left() + 10.0);
        theme_card(ui, right);
        if self.icon_open {
            ui.scope_builder(
                UiBuilder::new().max_rect(right.shrink2(Vec2::new(16.0, 14.0))),
                |ui| icon_detail(ui, &mut self.draft),
            );
        } else if self.env_open {
            ui.scope_builder(
                UiBuilder::new().max_rect(right.shrink2(Vec2::new(16.0, 14.0))),
                |ui| env_detail(ui, &mut self.draft.env),
            );
        } else if let Some(index) = self.selected.filter(|i| *i < self.draft.actions.len()) {
            let open = self.open;
            let sources = &mut self.sources;
            ui.scope_builder(
                UiBuilder::new().max_rect(right.shrink2(Vec2::new(16.0, 14.0))),
                |ui| {
                    ScrollArea::vertical()
                        .id_salt("action detail")
                        .show(ui, |ui| {
                            action_detail(ui, &mut self.draft.actions[index], open, sources);
                        });
                },
            );
        } else {
            painter.text(
                right.center(),
                Align2::CENTER_CENTER,
                "Add something this project should open.",
                theme::regular(13.0),
                theme::QUIET,
            );
        }
        self.footer(ui, footer.shrink2(Vec2::new(14.0, 0.0)))
            .or(escape.then_some(EditorAction::Cancel))
    }

    fn header(&mut self, ui: &mut Ui, area: Rect) {
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            let title = if self.draft.id.is_some() {
                "Edit project"
            } else {
                "New project"
            };
            ui.label(RichText::new(title).font(theme::bold(17.0)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let (badge, response) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
                let icon = self.draft.icon.trim();
                match (!icon.is_empty())
                    .then(|| crate::icons::get(ui.ctx(), icon))
                    .flatten()
                {
                    Some(texture) => crate::flyout::draw_icon(ui, badge, &texture),
                    None => {
                        ui.painter().rect_filled(
                            badge,
                            6.0,
                            theme::project_color(&self.draft.color),
                        );
                        ui.painter().text(
                            badge.center(),
                            Align2::CENTER_CENTER,
                            badge_initials(&self.draft),
                            theme::bold(14.0),
                            Color32::WHITE,
                        );
                    }
                }
                if self.icon_open || response.hovered() {
                    ui.painter().rect_stroke(
                        badge.expand(2.0),
                        7.0,
                        Stroke::new(1.0, theme::white(90)),
                        StrokeKind::Outside,
                    );
                }
                if response.on_hover_text("Change the icon").clicked() {
                    self.icon_open = true;
                    self.env_open = false;
                }
                ui.add_space(4.0);
                field(ui, &mut self.draft.name, 240.0, "Name");
                field(ui, &mut self.draft.initials, 56.0, "AB");
                ui.add_space(8.0);
                for color in COLORS {
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
                    ui.painter()
                        .rect_filled(rect, 5.0, theme::project_color(color));
                    if self.draft.color == color {
                        ui.painter().rect_stroke(
                            rect.expand(2.0),
                            6.0,
                            Stroke::new(2.0, theme::TEXT),
                            StrokeKind::Outside,
                        );
                    }
                    if response.clicked() {
                        self.draft.color = color.to_owned();
                    }
                }
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut self.draft.own_desktop,
                    RichText::new("Open on its own desktop").font(theme::regular(13.0)),
                );
                ui.add_space(16.0);
                ui.label(RichText::new("Hotkey").font(theme::regular(13.0)));
                field(ui, &mut self.draft.hotkey, 120.0, "e.g. Ctrl+Alt+1");
                ui.add_space(16.0);
                let label = match self.draft.env_count() {
                    0 => "Environment variables".to_owned(),
                    n => format!("Environment variables ({n})"),
                };
                if ui
                    .selectable_label(
                        self.env_open,
                        RichText::new(label).font(theme::regular(13.0)),
                    )
                    .clicked()
                {
                    self.env_open = true;
                    self.icon_open = false;
                }
            });
        });
    }

    fn action_list(&mut self, ui: &mut Ui, area: Rect) {
        let open = self.open;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.label(
                RichText::new("What opens, in this order")
                    .font(theme::regular(13.0))
                    .color(theme::QUIET),
            );
            ui.add_space(4.0);
            let list_height = area.height() - 150.0;
            ScrollArea::vertical()
                .id_salt("actions")
                .max_height(list_height)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for (i, action) in self.draft.actions.iter().enumerate() {
                        let size = Vec2::new(ui.available_width(), 48.0);
                        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                        let selected = self.selected == Some(i);
                        let fill = if selected {
                            theme::white(30)
                        } else if response.hovered() {
                            theme::white(18)
                        } else {
                            theme::white(8)
                        };
                        ui.painter().rect_filled(rect, 5.0, fill);
                        if selected {
                            ui.painter().rect_filled(
                                Rect::from_min_size(
                                    rect.left_top() + Vec2::new(0.0, 12.0),
                                    Vec2::new(3.0, 24.0),
                                ),
                                2.0,
                                theme::ACCENT,
                            );
                        }
                        let width = rect.width() - 36.0;
                        let title = crate::flyout::one_line(
                            ui,
                            &format!("{}. {}", i + 1, action.title()),
                            theme::bold(13.5),
                            theme::TEXT,
                            width,
                        );
                        let detail = crate::flyout::one_line(
                            ui,
                            &action.detail(),
                            theme::regular(12.0),
                            theme::QUIET,
                            width,
                        );
                        let p = ui.painter();
                        p.galley(rect.left_top() + Vec2::new(12.0, 6.0), title, theme::TEXT);
                        p.galley(
                            rect.left_top() + Vec2::new(12.0, 27.0),
                            detail,
                            theme::QUIET,
                        );
                        if response.clicked() {
                            self.selected = Some(i);
                            self.env_open = false;
                            self.icon_open = false;
                        }
                    }
                });
            ui.add_space(6.0);
            ui.add_enabled_ui(!open, |ui| {
                ui.horizontal(|ui| {
                    let mut added = None;
                    ComboBox::from_id_salt("add action")
                        .selected_text(
                            RichText::new("+ Add something to open").font(theme::regular(13.0)),
                        )
                        .width(180.0)
                        .show_ui(ui, |ui| {
                            for kind in RawKind::ALL {
                                if ui.selectable_label(false, kind_label(kind)).clicked() {
                                    added = Some(DraftAction::new(kind));
                                }
                            }
                            if !self.sources.favorites.apps.is_empty() {
                                ui.separator();
                                ui.label(
                                    RichText::new("Favorites")
                                        .font(theme::regular(12.0))
                                        .color(theme::HINT),
                                );
                            }
                            for favorite in &self.sources.favorites.apps {
                                if picker_item(ui, &favorite.name, &favorite.program).clicked() {
                                    let mut action = DraftAction::new(RawKind::App);
                                    action.main.clone_from(&favorite.program);
                                    action.args.clone_from(&favorite.arguments);
                                    added = Some(action);
                                }
                            }
                        });
                    if let Some(action) = added {
                        self.draft.actions.push(action);
                        self.selected = Some(self.draft.actions.len() - 1);
                    }
                });
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    if let Some(i) = self.selected.filter(|i| *i < self.draft.actions.len()) {
                        if ui
                            .add_enabled(i > 0, egui::Button::new("Move up"))
                            .on_hover_text("Run earlier")
                            .clicked()
                        {
                            self.draft.actions.swap(i, i - 1);
                            self.selected = Some(i - 1);
                        }
                        let last = self.draft.actions.len() - 1;
                        if ui
                            .add_enabled(i < last, egui::Button::new("Move down"))
                            .on_hover_text("Run later")
                            .clicked()
                        {
                            self.draft.actions.swap(i, i + 1);
                            self.selected = Some(i + 1);
                        }
                        if ui.button("Remove").clicked() {
                            self.draft.actions.remove(i);
                            self.selected = if self.draft.actions.is_empty() {
                                None
                            } else {
                                Some(i.min(self.draft.actions.len() - 1))
                            };
                        }
                    }
                });
            });
            ui.add_space(8.0);
            ui.label(
                RichText::new(self.draft.story())
                    .font(theme::regular(12.0))
                    .color(theme::QUIET),
            );
            if open {
                ui.label(
                    RichText::new(
                        "The project is open. Stop it to add, remove or reorder actions.",
                    )
                    .font(theme::regular(12.0))
                    .color(theme::QUIET),
                );
            }
        });
    }

    fn footer(&mut self, ui: &mut Ui, area: Rect) -> Option<EditorAction> {
        let mut action = None;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.horizontal_centered(|ui| {
                if self.draft.id.is_some() {
                    let text = if self.confirm_delete {
                        "Really delete?"
                    } else {
                        "Delete project"
                    };
                    let response = ui.add_enabled(!self.open, button(text));
                    let response = if self.open {
                        response.on_disabled_hover_text("Stop the project first")
                    } else {
                        response
                    };
                    if response.clicked() {
                        if self.confirm_delete {
                            action = Some(EditorAction::Delete);
                        } else {
                            self.confirm_delete = true;
                        }
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let save = egui::Button::new(
                        RichText::new("Save")
                            .font(theme::regular(13.0))
                            .color(Color32::from_gray(20)),
                    )
                    .fill(Color32::from_gray(230))
                    .min_size(Vec2::new(80.0, 34.0));
                    if ui.add(save).clicked() {
                        action = Some(EditorAction::Save);
                    }
                    if ui.add(button("Cancel")).clicked() {
                        action = Some(EditorAction::Cancel);
                    }
                    if let Some(error) = &self.error {
                        let width = ui.available_width() - 8.0;
                        ui.add_sized(
                            [width, 40.0],
                            egui::Label::new(
                                RichText::new(error)
                                    .font(theme::regular(12.5))
                                    .color(theme::RED),
                            )
                            .wrap(),
                        );
                    }
                });
            });
        });
        action
    }
}

fn button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).font(theme::regular(13.0))).min_size(Vec2::new(0.0, 34.0))
}

fn theme_card(ui: &Ui, rect: Rect) {
    ui.painter().rect(
        rect,
        6.0,
        theme::white(12),
        Stroke::new(1.0, theme::white(22)),
        StrokeKind::Inside,
    );
}

fn field(ui: &mut Ui, value: &mut String, width: f32, hint: &str) -> egui::Response {
    ui.add_sized(
        [width, 32.0],
        TextEdit::singleline(value)
            .font(theme::regular(14.0))
            .hint_text(RichText::new(hint).color(theme::HINT))
            .frame(theme::field_frame()),
    )
}

/// A program from the favorites or the Start menu, or any typed in.
fn program_field(ui: &mut Ui, action: &mut DraftAction, width: f32, sources: &mut Sources) {
    crate::programs::load(ui.ctx());
    let installed = crate::programs::installed();
    let mut picked: Option<(String, String)> = None;
    ComboBox::from_id_salt("pick program")
        .selected_text(RichText::new("Choose a program…").font(theme::regular(14.0)))
        .width(width)
        .height(360.0)
        .show_ui(ui, |ui| {
            ui.add(
                TextEdit::singleline(&mut sources.filter)
                    .hint_text("Search")
                    .desired_width(f32::INFINITY),
            )
            .request_focus();
            let filter = sources.filter.trim().to_lowercase();
            let matches = |name: &str| filter.is_empty() || name.to_lowercase().contains(&filter);
            let heading = |ui: &mut Ui, text: &str| {
                ui.label(
                    RichText::new(text)
                        .font(theme::regular(12.0))
                        .color(theme::HINT),
                );
            };
            let favorites: Vec<_> = sources
                .favorites
                .apps
                .iter()
                .filter(|f| matches(&f.name))
                .collect();
            if !favorites.is_empty() {
                heading(ui, "Favorites");
                for favorite in favorites {
                    if ui.selectable_label(false, &favorite.name).clicked() {
                        picked = Some((favorite.program.clone(), favorite.arguments.clone()));
                    }
                }
            }
            heading(ui, "Installed");
            match installed {
                None => {
                    ui.label("Reading the Start menu…");
                }
                Some(apps) => {
                    for app in apps.iter().filter(|a| matches(&a.name)) {
                        let response =
                            picker_item(ui, &app.name, &app.program).on_hover_text(&app.program);
                        if response.clicked() {
                            picked = Some((app.program.clone(), app.arguments.clone()));
                        }
                    }
                }
            }
        });
    if let Some((program, arguments)) = picked {
        action.main = program;
        if action.args.trim().is_empty() {
            action.args = arguments;
        }
        sources.filter.clear();
    }

    caption(ui, "Or type a program on PATH or a full path");
    let (_, hint) = main_label(action.kind);
    field(ui, &mut action.main, width, hint);
    let program = action.main.trim().to_owned();
    if program.is_empty() {
        return;
    }
    let known = installed
        .and_then(|apps| {
            apps.iter()
                .find(|a| a.program.eq_ignore_ascii_case(&program))
        })
        .map(|app| app.name.clone());
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let favorite = sources.favorites.contains(&program);
        let text = if favorite {
            "Remove from favorites"
        } else {
            "Add to favorites"
        };
        if ui.add(button(text)).clicked() {
            sources.favorites.toggle(FavoriteApp {
                name: known.clone().unwrap_or_else(|| action.title()),
                program: program.clone(),
                arguments: action.args.trim().to_owned(),
            });
            let _ = sources.favorites.save(&sources.favorites_file);
        }
        if let Some(name) = &known {
            ui.label(
                RichText::new(name)
                    .font(theme::regular(12.5))
                    .color(theme::QUIET),
            );
        }
    });
}

/// Burrow's tunnels to pick from, or a way to get Burrow.
fn tunnel_field(ui: &mut Ui, action: &mut DraftAction, width: f32, burrow: &Burrow) {
    let tunnels = burrow.tunnels();
    if tunnels.is_empty() {
        let (_, hint) = main_label(action.kind);
        field(ui, &mut action.main, width, hint);
        if *burrow == Burrow::NotInstalled {
            caption(ui, "Tunnels come from Burrow SSH, which is not installed.");
            ui.add_space(4.0);
            if ui.add(button("Get Burrow SSH")).clicked() {
                open_link(burrow::STORE_URL);
            }
        } else {
            caption(ui, "Burrow SSH has no tunnels yet. Add one there first.");
        }
        return;
    }
    let shown = if action.main.trim().is_empty() {
        "Pick a tunnel".to_owned()
    } else {
        action.main.clone()
    };
    ComboBox::from_id_salt("burrow tunnel")
        .selected_text(RichText::new(shown).font(theme::regular(14.0)))
        .width(width)
        .height(320.0)
        .show_ui(ui, |ui| {
            for tunnel in tunnels {
                let text = format!("{}   {}", tunnel.name, tunnel.route());
                ui.selectable_value(
                    &mut action.main,
                    tunnel.name.clone(),
                    RichText::new(text).font(theme::regular(13.0)),
                );
            }
        });
    let name = action.main.trim();
    match tunnels.iter().find(|t| t.name == name) {
        Some(tunnel) => caption(ui, &tunnel.route()),
        None if !name.is_empty() => {
            caption(ui, &format!("Burrow SSH has no tunnel named “{name}”."));
        }
        None => {}
    }
}

/// Opens a link with whatever Windows has for it, e.g. the Store.
pub fn open_link(url: &str) {
    let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
}

fn caption(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(
        RichText::new(text)
            .font(theme::regular(12.5))
            .color(theme::QUIET),
    );
}

/// The form for one action: the essentials first, the rest under Advanced.
fn action_detail(ui: &mut Ui, action: &mut DraftAction, open: bool, sources: &mut Sources) {
    let width = ui.available_width();
    ui.label(RichText::new(kind_label(action.kind)).font(theme::bold(15.0)));
    let (label, hint) = main_label(action.kind);
    caption(ui, label);
    if action.kind == RawKind::Tunnel {
        tunnel_field(ui, action, width, &sources.burrow);
    } else if action.kind == RawKind::App {
        program_field(ui, action, width, sources);
    } else {
        field(ui, &mut action.main, width, hint);
    }
    if action.kind == RawKind::Service {
        caption(ui, "Folder to run it in");
        field(ui, &mut action.dir, width, "~/src/my-app");
        ui.label(
            RichText::new("Its output goes to ~/.config/warren/logs.")
                .font(theme::regular(12.0))
                .color(theme::HINT),
        );
    }

    caption(ui, "When you switch to another project");
    let allowed = allowed_leaving(action.kind);
    if !allowed.contains(&action.when_leaving) {
        action.when_leaving = WhenLeaving::Keep;
    }
    for choice in allowed {
        ui.radio_value(
            &mut action.when_leaving,
            *choice,
            RichText::new(leaving_label(*choice)).font(theme::regular(13.0)),
        );
    }
    if shows_shutdown(action.kind) && action.when_leaving == WhenLeaving::Close {
        ui.add_space(2.0);
        let mut force = action.shutdown == Shutdown::Force;
        ui.checkbox(
            &mut force,
            RichText::new("Close it even if it doesn't respond").font(theme::regular(13.0)),
        )
        .on_hover_text("After 5 seconds Warren ends the app, but only if Warren started it.");
        action.shutdown = if force {
            Shutdown::Force
        } else {
            Shutdown::Graceful
        };
    }

    ui.add_space(10.0);
    let text = if action.advanced {
        "Hide advanced options"
    } else {
        "Advanced options"
    };
    if ui
        .add(
            egui::Label::new(
                RichText::new(text)
                    .font(theme::regular(13.0))
                    .color(theme::ACCENT),
            )
            .sense(Sense::click()),
        )
        .clicked()
    {
        action.advanced = !action.advanced;
    }
    if !action.advanced {
        return;
    }
    if action.kind == RawKind::App {
        caption(ui, "Arguments");
        field(
            ui,
            &mut action.args,
            width,
            "--new-window \"a folder with spaces\"",
        );
    }
    if runs_elsewhere(action.kind) {
        caption(
            ui,
            "Run on another computer (its name in ~/.ssh/config, empty for this PC)",
        );
        ui.add_enabled_ui(!open, |ui| {
            field(ui, &mut action.on, width, "devbox");
        });
    }
    caption(
        ui,
        "Ports it needs free (Warren frees them from other projects first)",
    );
    field(ui, &mut action.ports, width, "5432, 8000");
    if action.kind == RawKind::Compose {
        caption(ui, "Start command instead of `docker compose up -d`");
        field(
            ui,
            &mut action.start_command,
            width,
            "./vendor/bin/sail up -d",
        );
    }
    if has_health_url(action.kind) {
        caption(
            ui,
            "Address that answers when it is up (checked every 30 s)",
        );
        field(
            ui,
            &mut action.health_url,
            width,
            "http://localhost:8000/up",
        );
    }
    if has_stop_command(action.kind) {
        caption(ui, "Stop command");
        let hint = if action.kind == RawKind::Compose {
            "docker compose stop"
        } else {
            "make down"
        };
        field(ui, &mut action.stop_command, width, hint);
    }
}

/// What the template picker wants.
pub enum Picked {
    Template(Box<Draft>),
    /// Make it from the apps open on this desktop.
    FromDesktop,
    /// Let an AI assistant write it.
    Ai,
    Cancel,
}

/// The template picker for "Add project".
pub fn templates(ui: &mut Ui, area: Rect) -> Option<Picked> {
    let mut chosen = None;
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        ui.label(RichText::new("Add project").font(theme::bold(17.0)));
        ui.label(
            RichText::new("Pick a starting point. You can change everything afterwards.")
                .font(theme::regular(13.0))
                .color(theme::QUIET),
        );
        ui.add_space(8.0);
        let cards = std::iter::once((
            "From this desktop",
            "The apps open here now. Remove what does not belong.",
            None,
        ))
        .chain(TEMPLATES.iter().map(|t| (t.title, t.blurb, Some(t.draft))));
        for (title, blurb, draft) in cards {
            let size = Vec2::new(ui.available_width(), 56.0);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let fill = if response.hovered() {
                theme::white(24)
            } else {
                theme::white(10)
            };
            ui.painter().rect(
                rect,
                6.0,
                fill,
                Stroke::new(1.0, theme::white(20)),
                StrokeKind::Inside,
            );
            let p = ui.painter();
            p.text(
                rect.left_top() + Vec2::new(14.0, 18.0),
                Align2::LEFT_CENTER,
                title,
                theme::bold(14.0),
                theme::TEXT,
            );
            p.text(
                rect.left_top() + Vec2::new(14.0, 38.0),
                Align2::LEFT_CENTER,
                blurb,
                theme::regular(12.5),
                theme::QUIET,
            );
            if response.clicked() {
                chosen = Some(match draft {
                    Some(draft) => Picked::Template(Box::new(draft())),
                    None => Picked::FromDesktop,
                });
            }
            ui.add_space(4.0);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add(button("Cancel")).clicked() {
                chosen = Some(Picked::Cancel);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(button("Let AI set it up…")).clicked() {
                    chosen = Some(Picked::Ai);
                }
            });
        });
    });
    chosen
}

/// A program in the picker: its icon, once read, and its name.
fn picker_item(ui: &mut Ui, name: &str, program: &str) -> egui::Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        match crate::icons::get(ui.ctx(), program) {
            Some(icon) => {
                ui.add(egui::Image::new((icon.id(), Vec2::splat(16.0))));
            }
            None => {
                ui.add_space(16.0);
            }
        }
        ui.selectable_label(false, name)
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_split_on_spaces_but_keep_quotes_together() {
        assert_eq!(split_args(r#"--new "a b"  c"#), vec!["--new", "a b", "c"]);
        assert_eq!(join_args(&["--new".into(), "a b".into()]), r#"--new "a b""#);
    }
}
