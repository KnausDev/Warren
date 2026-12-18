//! The parts of the flyout's main page: the project the user is in, with
//! everything it opened, and the other projects as chips.

use std::path::Path;
use warren_platform_windows::Health;

use eframe::egui::{
    self, Align2, Color32, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use warren_core::exec::{Outcome, StepReport};
use warren_core::model::{Action as ProjectAction, ActionKind, Host, Project, WhenLeaving};
use warren_core::model::{ActionIndex, ProjectId};
use warren_core::plan::{Catalog, Step, UndoReason};
use warren_core::state::{ActionState, State};

use crate::also_here::Loose;
use crate::theme;

/// How the project in the card relates to the desktop the user is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where {
    /// On its desktop, and Warren's current project.
    Here,
    /// On its desktop, but Warren still counts another project as current.
    OnItsDesktop,
    /// Warren's current project, but the user looks at another desktop.
    Away,
}

/// What the user asked for in the card.
pub enum CardAction {
    /// Switch to the project (also reopens what is closed).
    Switch,
    Stop,
    Edit,
}

/// The project the user is in: name, where they are, Edit and Stop, and
/// one line per action with its state.
pub fn card(
    ui: &mut Ui,
    project: &Project,
    state: &State,
    place: Where,
    busy: bool,
    health: &crate::health::Checker,
) -> Option<CardAction> {
    let mut action = None;
    let width = ui.available_width();

    // Head: badge, name, where, buttons.
    let (head, _) = ui.allocate_exact_size(Vec2::new(width, 48.0), Sense::hover());
    let painter = ui.painter().clone();
    let badge = Rect::from_min_size(head.left_top() + Vec2::new(0.0, 4.0), Vec2::splat(40.0));
    self::badge(ui, badge, project, 6.0, 15.0);
    let (words, color) = match place {
        Where::Here => ("You are here", theme::GREEN),
        Where::OnItsDesktop => ("You are on its desktop", theme::ACCENT),
        Where::Away => ("Open, you are elsewhere", theme::QUIET),
    };
    let buttons = match place {
        Where::Here => 100.0,
        Where::OnItsDesktop | Where::Away => 206.0,
    };
    let text_left = badge.right() + 12.0;
    let text_width = head.right() - buttons - text_left;
    let name = one_line(
        ui,
        &project.name,
        theme::bold(17.0),
        theme::TEXT,
        text_width,
    );
    painter.galley(Pos2::new(text_left, head.top() + 4.0), name, theme::TEXT);
    let line = one_line(ui, words, theme::regular(13.0), color, text_width);
    painter.galley(Pos2::new(text_left, head.top() + 28.0), line, color);

    if !busy {
        let mut right = head.right();
        let mut put = |ui: &mut Ui, width: f32, button: egui::Button<'_>| {
            let rect = Rect::from_min_size(
                Pos2::new(right - width, head.center().y - 16.0),
                Vec2::new(width, 32.0),
            );
            right -= width + 6.0;
            ui.put(rect, button)
        };
        if put(ui, 56.0, button("Stop"))
            .on_hover_text("Close everything Warren opened for this project")
            .clicked()
        {
            action = Some(CardAction::Stop);
        }
        if put(ui, 50.0, button("Edit"))
            .on_hover_text("Edit project")
            .clicked()
        {
            action = Some(CardAction::Edit);
        }
        let go = match place {
            Where::Here => None,
            Where::OnItsDesktop => Some((
                "Switch here",
                "Finish the switch: leave the previous project as it is set up to",
            )),
            Where::Away => Some(("Go there", "Go to this project's desktop")),
        };
        if let Some((text, hover)) = go
            && put(ui, 94.0, accent_button(text))
                .on_hover_text(hover)
                .clicked()
        {
            action = Some(CardAction::Switch);
        }
    }

    ui.add_space(10.0);
    ui.label(
        RichText::new("This project opened")
            .font(theme::regular(12.5))
            .color(theme::QUIET),
    );
    ui.add_space(2.0);

    let record = state.project(&project.id);
    let rows = project.actions.len().max(1) as f32;
    let (list, _) = ui.allocate_exact_size(Vec2::new(width, rows * ACTION_ROW), Sense::hover());
    painter.rect(
        list,
        8.0,
        theme::white(6),
        Stroke::new(1.0, theme::white(12)),
        StrokeKind::Inside,
    );
    if project.actions.is_empty() {
        painter.text(
            list.left_center() + Vec2::new(14.0, 0.0),
            Align2::LEFT_CENTER,
            "Nothing yet. Edit the project to add apps and websites.",
            theme::regular(13.0),
            theme::QUIET,
        );
    }
    for (index, step) in project.indexed_actions() {
        let row = Rect::from_min_size(
            list.left_top() + Vec2::new(0.0, index.0 as f32 * ACTION_ROW),
            Vec2::new(width, ACTION_ROW),
        );
        if index.0 > 0 {
            painter.hline(
                row.x_range().shrink(12.0),
                row.top(),
                Stroke::new(1.0, theme::white(10)),
            );
        }
        let now = record.and_then(|r| r.actions.get(&index));
        if action_row(ui, row, step, now, health.of(&project.id, index), busy) {
            action = Some(CardAction::Switch);
        }
    }
    // A button put into a row moves the cursor back up to that row; what
    // comes next goes below the whole list.
    ui.advance_cursor_after_rect(list);
    action
}

const ACTION_ROW: f32 = 50.0;
const LOOSE_ROW: f32 = 36.0;
/// Program icons in lists.
const ICON: f32 = 20.0;

/// A project's badge: its icon if it has one, else its initials on its
/// colour. `round` makes it a circle.
pub fn badge(ui: &Ui, rect: Rect, project: &Project, radius: f32, font: f32) {
    let painter = ui.painter();
    if let Some(icon) = crate::icons::project(ui.ctx(), project) {
        draw_icon(ui, rect, &icon);
        return;
    }
    painter.rect_filled(rect, radius, theme::project_color(&project.color));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        &project.initials,
        theme::bold(font),
        Color32::WHITE,
    );
}

/// Draws a program icon into `rect`.
pub fn draw_icon(ui: &Ui, rect: Rect, icon: &egui::TextureHandle) {
    ui.painter().image(
        icon.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// Programs open on the project's desktop that the project did not open.
/// Returns the one the user wants added to the project.
pub fn also_here(ui: &mut Ui, loose: &[Loose], busy: bool) -> Option<Loose> {
    let mut picked = None;
    ui.add_space(12.0);
    ui.label(
        RichText::new("Also on this desktop")
            .font(theme::regular(12.5))
            .color(theme::QUIET),
    );
    ui.add_space(2.0);
    let width = ui.available_width();
    for item in loose {
        let (row, _) = ui.allocate_exact_size(Vec2::new(width, LOOSE_ROW), Sense::hover());
        let painter = ui.painter().clone();
        let button_width = if busy { 0.0 } else { 116.0 };
        if let Some(icon) = crate::icons::get(ui.ctx(), &item.program) {
            let rect = Rect::from_center_size(
                Pos2::new(row.left() + ICON / 2.0, row.center().y),
                Vec2::splat(ICON),
            );
            draw_icon(ui, rect, &icon);
        }
        let left = row.left() + ICON + 10.0;
        let text_width = row.right() - left - button_width - 8.0;
        let name = one_line(
            ui,
            &item.name,
            theme::regular(14.0),
            theme::TEXT,
            text_width,
        );
        let name_width = name.size().x;
        painter.galley(
            Pos2::new(left, row.center().y - name.size().y / 2.0),
            name,
            theme::TEXT,
        );
        let rest = text_width - name_width - 8.0;
        if rest > 60.0 {
            let note = one_line(
                ui,
                "not part of the project",
                theme::regular(12.0),
                theme::QUIET,
                rest,
            );
            painter.galley(
                Pos2::new(
                    left + name_width + 8.0,
                    row.center().y - note.size().y / 2.0,
                ),
                note,
                theme::QUIET,
            );
        }
        if !busy {
            let rect = Rect::from_min_size(
                Pos2::new(row.right() - 112.0, row.center().y - 14.0),
                Vec2::new(112.0, 28.0),
            );
            if ui
                .put(rect, small_button("Add to project"))
                .on_hover_text(format!(
                    "Open {} with this project from now on. It stays open when you leave.",
                    item.name
                ))
                .clicked()
            {
                picked = Some(item.clone());
            }
            ui.advance_cursor_after_rect(row);
        }
    }
    picked
}

fn health_words(health: Option<&Health>) -> String {
    match health {
        Some(Health::Starting(text) | Health::Down(text)) => text.clone(),
        Some(Health::Up) | None => String::new(),
    }
}

/// One action and its state. True when the user asks to open it again.
fn action_row(
    ui: &mut Ui,
    row: Rect,
    step: &ProjectAction,
    now: Option<&ActionState>,
    health: Option<&Health>,
    busy: bool,
) -> bool {
    let painter = ui.painter().clone();
    let (title, detail) = describe(step);
    let (dot, detail, detail_color, side, again) = match now {
        Some(ActionState::Applied { .. }) if matches!(health, Some(Health::Starting(_))) => (
            theme::YELLOW,
            health_words(health),
            theme::YELLOW,
            Some(leaving_words(step.when_leaving)),
            None,
        ),
        Some(ActionState::Applied { .. }) if matches!(health, Some(Health::Down(_))) => {
            (theme::RED, health_words(health), theme::RED, None, None)
        }
        Some(ActionState::Applied { .. }) => (
            theme::GREEN,
            detail,
            theme::QUIET,
            Some(leaving_words(step.when_leaving)),
            None,
        ),
        Some(ActionState::ClosedByUser) => (
            theme::YELLOW,
            "You closed it".to_owned(),
            theme::YELLOW,
            None,
            Some("Open again"),
        ),
        Some(ActionState::Failed { reason }) => (
            theme::RED,
            reason.clone(),
            theme::RED,
            None,
            Some("Try again"),
        ),
        None => (
            theme::GRAY,
            "Not open".to_owned(),
            theme::QUIET,
            None,
            Some("Open"),
        ),
    };
    painter.circle_filled(Pos2::new(row.left() + 16.0, row.center().y), 4.5, dot);
    let side_width = match (again, side) {
        (Some(_), _) if !busy => 112.0,
        (_, Some(_)) => 128.0,
        _ => 8.0,
    };
    if let Some(icon) = crate::icons::for_action(ui.ctx(), &step.kind) {
        let rect = Rect::from_center_size(
            Pos2::new(row.left() + 42.0, row.center().y),
            Vec2::splat(ICON),
        );
        draw_icon(ui, rect, &icon);
    }
    let text_left = row.left() + 62.0;
    let text_width = row.right() - side_width - text_left;
    let title = one_line(ui, &title, theme::regular(14.0), theme::TEXT, text_width);
    painter.galley(Pos2::new(text_left, row.top() + 7.0), title, theme::TEXT);
    let detail_line = one_line(ui, &detail, theme::regular(12.0), detail_color, text_width);
    let cut = detail_line.elided;
    let detail_rect =
        Rect::from_min_size(Pos2::new(text_left, row.top() + 27.0), detail_line.size());
    painter.galley(detail_rect.min, detail_line, detail_color);
    if cut {
        ui.interact(
            detail_rect,
            ui.scope_id().with(("detail", row.top() as i32)),
            Sense::hover(),
        )
        .on_hover_text(detail);
    }
    if let Some(text) = again
        && !busy
    {
        let rect = Rect::from_min_size(
            Pos2::new(row.right() - 104.0, row.center().y - 14.0),
            Vec2::new(96.0, 28.0),
        );
        return ui.put(rect, small_button(text)).clicked();
    }
    if let Some(words) = side {
        painter.text(
            Pos2::new(row.right() - 12.0, row.center().y),
            Align2::RIGHT_CENTER,
            words,
            theme::regular(12.0),
            theme::QUIET,
        );
    }
    false
}

pub fn leaving_words(when: WhenLeaving) -> &'static str {
    match when {
        WhenLeaving::Keep => "stays when you leave",
        WhenLeaving::Close => "closes when you leave",
        WhenLeaving::Stop => "stops when you leave",
        WhenLeaving::Remove => "removed when you leave",
    }
}

/// A plain title and a detail line for an action.
pub fn describe(step: &ProjectAction) -> (String, String) {
    let on = match &step.host {
        Host::Local => String::new(),
        Host::Ssh(alias) => format!(" on {alias}"),
    };
    match &step.kind {
        ActionKind::App { program, args } => {
            let detail = if args.is_empty() {
                "App".to_owned()
            } else {
                args.join(" ")
            };
            (crate::programs::name_of(program), detail)
        }
        ActionKind::Website { url } => {
            let host = url
                .split("://")
                .nth(1)
                .unwrap_or(url)
                .split('/')
                .next()
                .unwrap_or(url)
                .to_owned();
            (host, format!("Website · {url}"))
        }
        ActionKind::SteamGame { app_id } => ("Steam game".to_owned(), format!("App id {app_id}")),
        ActionKind::Open { path } => {
            let name = Path::new(path)
                .file_name()
                .map_or_else(|| path.clone(), |s| s.to_string_lossy().into_owned());
            (name, path.clone())
        }
        ActionKind::Tunnel { name } => ("SSH tunnel".to_owned(), name.clone()),
        ActionKind::Compose { dir } => (format!("Docker containers{on}"), dir.clone()),
        ActionKind::Command { run } => (format!("Command{on}"), run.clone()),
        ActionKind::Service { run, dir } => (
            run.clone(),
            match dir {
                Some(dir) => format!("Service{on} · {dir}"),
                None => format!("Service{on}"),
            },
        ),
    }
}

/// Names people know for programs usually started by their short name.
pub fn friendly_name(program: &str) -> String {
    let known = match program.to_lowercase().as_str() {
        "wt" => "Windows Terminal",
        "code" => "VS Code",
        "explorer" => "File Explorer",
        "msedge" => "Edge",
        "chrome" => "Chrome",
        "firefox" => "Firefox",
        "notepad" => "Notepad",
        "cmd" => "Command Prompt",
        "pwsh" | "powershell" => "PowerShell",
        _ => return capitalised(program),
    };
    known.to_owned()
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A project as a chip: its colour and initials, its name, and a green
/// dot when it is open.
pub fn chip(ui: &mut Ui, project: &Project, open: bool) -> egui::Response {
    const HEIGHT: f32 = 30.0;
    let name = one_line(ui, &project.name, theme::regular(12.5), theme::TEXT, 130.0);
    let width = 4.0 + 22.0 + 6.0 + name.size().x + if open { 16.0 } else { 0.0 } + 12.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::click());
    let painter = ui.painter();
    let fill = if response.hovered() {
        theme::white(26)
    } else {
        Color32::TRANSPARENT
    };
    painter.rect(
        rect,
        HEIGHT / 2.0,
        fill,
        Stroke::new(1.0, theme::white(40)),
        StrokeKind::Inside,
    );
    let badge = Pos2::new(rect.left() + 4.0 + 11.0, rect.center().y);
    self::badge(
        ui,
        Rect::from_center_size(badge, Vec2::splat(22.0)),
        project,
        11.0,
        9.5,
    );
    let text_left = rect.left() + 32.0;
    painter.galley(
        Pos2::new(text_left, rect.center().y - name.size().y / 2.0),
        name.clone(),
        theme::TEXT,
    );
    if open {
        painter.circle_filled(
            Pos2::new(text_left + name.size().x + 9.0, rect.center().y),
            3.5,
            theme::GREEN,
        );
    }
    let hover = if open {
        format!("Switch to {} (open)", project.name)
    } else {
        format!("Switch to {}", project.name)
    };
    response.on_hover_text(hover)
}

/// Back to the user's own desktop, outside every project.
pub fn home_chip(ui: &mut Ui) -> egui::Response {
    const HEIGHT: f32 = 30.0;
    let name = one_line(ui, "Home", theme::regular(12.5), theme::TEXT, 130.0);
    let width = 4.0 + 22.0 + 6.0 + name.size().x + 12.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::click());
    let painter = ui.painter();
    let fill = if response.hovered() {
        theme::white(26)
    } else {
        Color32::TRANSPARENT
    };
    painter.rect(
        rect,
        HEIGHT / 2.0,
        fill,
        Stroke::new(1.0, theme::white(40)),
        StrokeKind::Inside,
    );
    let badge = Pos2::new(rect.left() + 4.0 + 11.0, rect.center().y);
    painter.circle_filled(badge, 11.0, theme::white(40));
    // A small house: a roof and a body.
    let roof = vec![
        badge + Vec2::new(-5.5, -0.5),
        badge + Vec2::new(0.0, -5.5),
        badge + Vec2::new(5.5, -0.5),
    ];
    painter.add(egui::Shape::convex_polygon(
        roof,
        Color32::WHITE,
        Stroke::NONE,
    ));
    painter.rect_filled(
        Rect::from_min_max(badge + Vec2::new(-3.8, -1.0), badge + Vec2::new(3.8, 5.0)),
        1.0,
        Color32::WHITE,
    );
    let text_left = rect.left() + 32.0;
    painter.galley(
        Pos2::new(text_left, rect.center().y - name.size().y / 2.0),
        name,
        theme::TEXT,
    );
    response.on_hover_text("Back to your own desktop. Projects stay open.")
}

/// A switch or stop as the user sees it.
pub struct JobView<'a> {
    pub target: &'a ProjectId,
    pub stopping: bool,
    pub steps: &'a [StepReport],
    pub running: bool,
    /// An error that ended the whole run early.
    pub error: Option<&'a str>,
}

/// What the user asked for after a run with problems.
pub enum JobAction {
    TryAgain,
    Edit,
    Dismiss,
}

/// The run's steps in plain words, grouped into leaving the old project
/// and opening (or stopping) the new one; after problems, what went wrong
/// and what to do about it.
pub fn job(ui: &mut Ui, catalog: &Catalog, job: &JobView<'_>) -> Option<JobAction> {
    let name = |id: &ProjectId| {
        catalog
            .get(id)
            .map_or_else(|| id.to_string(), |p| p.name.clone())
    };
    let target = catalog.get(job.target);
    let width = ui.available_width();

    // Head: badge and what is happening.
    let (head, _) = ui.allocate_exact_size(Vec2::new(width, 48.0), Sense::hover());
    let painter = ui.painter().clone();
    let badge = Rect::from_min_size(head.left_top() + Vec2::new(0.0, 2.0), Vec2::splat(40.0));
    if let Some(project) = target {
        self::badge(ui, badge, project, 6.0, 15.0);
    }
    let problems: Vec<(String, String)> = job
        .steps
        .iter()
        .filter_map(|report| match &report.outcome {
            Outcome::Blocked(why) | Outcome::Failed(why) => Some((
                step_words(catalog, &report.step, &report.outcome),
                why.clone(),
            )),
            _ => None,
        })
        .chain(
            job.error
                .map(|e| ("Warren could not finish".to_owned(), e.to_owned())),
        )
        .collect();
    let target_name = name(job.target);
    let (title, subtitle, color) = match (job.running, job.stopping, problems.is_empty()) {
        (true, false, _) => (
            format!("Switching to {target_name}"),
            "One moment…",
            theme::QUIET,
        ),
        (true, true, _) => (
            format!("Stopping {target_name}"),
            "One moment…",
            theme::QUIET,
        ),
        (false, _, true) => (target_name, "Done", theme::GREEN),
        (false, false, false) => (
            format!("{target_name} needs attention"),
            "Opened, but not everything",
            theme::YELLOW,
        ),
        (false, true, false) => (
            format!("{target_name} needs attention"),
            "Stopped, but not everything",
            theme::YELLOW,
        ),
    };
    let text_left = badge.right() + 12.0;
    let title = one_line(
        ui,
        &title,
        theme::bold(15.0),
        theme::TEXT,
        head.right() - text_left - 24.0,
    );
    painter.galley(Pos2::new(text_left, head.top() + 2.0), title, theme::TEXT);
    painter.text(
        Pos2::new(text_left, head.top() + 32.0),
        Align2::LEFT_CENTER,
        subtitle,
        theme::regular(12.5),
        color,
    );
    if job.running {
        let spinner = Rect::from_center_size(
            Pos2::new(head.right() - 10.0, head.top() + 14.0),
            Vec2::splat(16.0),
        );
        ui.put(
            spinner,
            egui::Spinner::new().size(16.0).color(theme::ACCENT),
        );
        ui.advance_cursor_after_rect(head);
    }
    ui.add_space(14.0);

    // While running, the steps in two groups; afterwards only problems count.
    let mut group: Option<bool> = None;
    let steps = if job.running { job.steps } else { &[] };
    for report in steps {
        let Some(project) = step_project(&report.step) else {
            continue;
        };
        let leaving_step = project != job.target;
        if group != Some(leaving_step) {
            group = Some(leaving_step);
            let heading = if leaving_step {
                format!("Leaving {}", name(project))
            } else if job.stopping {
                format!("Stopping {}", name(project))
            } else {
                format!("Opening {}", name(project))
            };
            ui.add_space(4.0);
            ui.label(
                RichText::new(heading)
                    .font(theme::regular(12.5))
                    .color(theme::QUIET),
            );
        }
        let (line, _) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::hover());
        mark(
            &painter,
            Pos2::new(line.left() + 8.0, line.center().y),
            &report.outcome,
        );
        let words = one_line(
            ui,
            &step_words(catalog, &report.step, &report.outcome),
            theme::regular(13.0),
            theme::TEXT,
            width - 24.0,
        );
        painter.galley(
            Pos2::new(line.left() + 24.0, line.center().y - words.size().y / 2.0),
            words,
            theme::TEXT,
        );
    }
    if job.running {
        return None;
    }

    // What went wrong, and what to do.
    for (title, why) in &problems {
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(252, 225, 0, 18))
            .stroke(Stroke::new(1.0, theme::YELLOW))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(width - 26.0);
                ui.label(
                    RichText::new(title)
                        .font(theme::bold(13.5))
                        .color(theme::TEXT),
                );
                ui.label(
                    RichText::new(why)
                        .font(theme::regular(12.5))
                        .color(theme::QUIET),
                );
            });
        ui.add_space(6.0);
    }
    if !problems.is_empty() {
        ui.label(
            RichText::new("Everything else opened. Warren only stops what it started, so it left those programs alone.")
                .font(theme::regular(12.5))
                .color(theme::QUIET),
        );
        ui.add_space(8.0);
    }
    let mut action = None;
    ui.horizontal(|ui| {
        let tall = Vec2::new(0.0, 32.0);
        if ui.add(accent_button("Try again").min_size(tall)).clicked() {
            action = Some(JobAction::TryAgain);
        }
        if ui.add(button("Edit project").min_size(tall)).clicked() {
            action = Some(JobAction::Edit);
        }
        if ui.add(button("OK").min_size(tall)).clicked() {
            action = Some(JobAction::Dismiss);
        }
    });
    action
}

/// A check mark, dash, "!" or cross, drawn: Segoe UI has no check mark.
fn mark(painter: &egui::Painter, at: Pos2, outcome: &Outcome) {
    let line = |color| Stroke::new(1.8, color);
    match outcome {
        Outcome::Done => {
            painter.line(
                vec![
                    at + Vec2::new(-5.0, 0.0),
                    at + Vec2::new(-1.5, 3.5),
                    at + Vec2::new(5.0, -4.0),
                ],
                line(theme::GREEN),
            );
        }
        Outcome::Skipped(_) => {
            painter.line_segment(
                [at + Vec2::new(-4.0, 0.0), at + Vec2::new(4.0, 0.0)],
                line(theme::GRAY),
            );
        }
        Outcome::Blocked(_) => {
            painter.text(
                at,
                Align2::CENTER_CENTER,
                "!",
                theme::bold(14.0),
                theme::YELLOW,
            );
        }
        Outcome::Failed(_) => {
            painter.line_segment(
                [at + Vec2::new(-4.0, -4.0), at + Vec2::new(4.0, 4.0)],
                line(theme::RED),
            );
            painter.line_segment(
                [at + Vec2::new(-4.0, 4.0), at + Vec2::new(4.0, -4.0)],
                line(theme::RED),
            );
        }
    }
}

fn step_project(step: &Step) -> Option<&ProjectId> {
    match step {
        Step::EnsureDesktop { project }
        | Step::GoToDesktop { project }
        | Step::RemoveDesktop { project }
        | Step::Apply { project, .. }
        | Step::Undo { project, .. }
        | Step::Blocked { project, .. } => Some(project),
        Step::SetCurrent { .. } => None,
    }
}

/// A step in plain words, like "Opened Zed".
fn step_words(catalog: &Catalog, step: &Step, outcome: &Outcome) -> String {
    let title = |project: &ProjectId, action: &ActionIndex| {
        catalog
            .get(project)
            .and_then(|p| p.action(*action))
            .map_or_else(|| format!("action {action}"), |a| describe(a).0)
    };
    let failed = matches!(outcome, Outcome::Failed(_) | Outcome::Blocked(_));
    match step {
        Step::EnsureDesktop { .. } if failed => "Could not create its desktop".to_owned(),
        Step::EnsureDesktop { .. } => "Its desktop is ready".to_owned(),
        Step::GoToDesktop { .. } if failed => "Could not go to its desktop".to_owned(),
        Step::GoToDesktop { .. } => "Went to its desktop".to_owned(),
        Step::RemoveDesktop { .. } if failed => "Could not remove its desktop".to_owned(),
        Step::RemoveDesktop { .. } => "Removed its desktop".to_owned(),
        Step::Apply { project, action } if failed => {
            format!("Could not open {}", title(project, action))
        }
        Step::Apply { project, action } => format!("Opened {}", title(project, action)),
        Step::Undo {
            project, action, ..
        } if failed => {
            format!("Could not close {}", title(project, action))
        }
        Step::Undo {
            project,
            action,
            reason: UndoReason::PortNeeded { port, by },
        } => format!(
            "Closed {}, {} needs port {port}",
            title(project, action),
            catalog
                .get(by)
                .map_or_else(|| by.to_string(), |p| p.name.clone())
        ),
        Step::Undo {
            project, action, ..
        } => format!("Closed {}", title(project, action)),
        Step::Blocked {
            project, action, ..
        } => {
            format!("Did not open {}", title(project, action))
        }
        Step::SetCurrent { .. } => String::new(),
    }
}

pub fn button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).font(theme::regular(13.0)))
}

fn small_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).font(theme::regular(12.5)))
        .wrap_mode(egui::TextWrapMode::Extend)
}

fn accent_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(
        RichText::new(text)
            .font(theme::regular(13.0))
            .color(Color32::from_gray(20)),
    )
    .fill(theme::ACCENT)
}

/// One line of text, cut to `width` with "…" at the end.
pub fn one_line(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(kind: ActionKind, host: Host) -> ProjectAction {
        ProjectAction {
            kind,
            when_leaving: WhenLeaving::Keep,
            host,
            shutdown: warren_core::model::Shutdown::Graceful,
            ports: Vec::new(),
            start_command: None,
            stop_command: None,
            health_url: None,
            env: Default::default(),
        }
    }

    #[test]
    fn actions_get_plain_titles() {
        let app = action(
            ActionKind::App {
                program: r"C:\Tools\zed.exe".to_owned(),
                args: vec!["ssh://devbox/~/my-app".to_owned()],
            },
            Host::Local,
        );
        assert_eq!(
            describe(&app),
            ("Zed".to_owned(), "ssh://devbox/~/my-app".to_owned())
        );
        let site = action(
            ActionKind::Website {
                url: "https://example.dev/admin".to_owned(),
            },
            Host::Local,
        );
        assert_eq!(describe(&site).0, "example.dev");
        let compose = action(
            ActionKind::Compose {
                dir: "~/my-app".to_owned(),
            },
            Host::Ssh("devbox".to_owned()),
        );
        assert_eq!(describe(&compose).0, "Docker containers on devbox");
    }
}
