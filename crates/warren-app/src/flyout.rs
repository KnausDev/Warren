//! The parts of the flyout's main page: the project the user is in, with
//! everything it opened, and the other projects as chips.

use std::path::Path;

use eframe::egui::{
    self, Align2, Color32, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use warren_core::model::{Action as ProjectAction, ActionKind, Host, Project, WhenLeaving};
use warren_core::state::{ActionState, State};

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
) -> Option<CardAction> {
    let mut action = None;
    let width = ui.available_width();

    // Head: badge, name, where, buttons.
    let (head, _) = ui.allocate_exact_size(Vec2::new(width, 48.0), Sense::hover());
    let painter = ui.painter().clone();
    let badge = Rect::from_min_size(head.left_top() + Vec2::new(0.0, 4.0), Vec2::splat(40.0));
    painter.rect_filled(badge, 6.0, theme::project_color(&project.color));
    painter.text(
        badge.center(),
        Align2::CENTER_CENTER,
        &project.initials,
        theme::bold(15.0),
        Color32::WHITE,
    );
    let (words, color) = match place {
        Where::Here => ("You are here", theme::GREEN),
        Where::OnItsDesktop => ("You are on its desktop", theme::ACCENT),
        Where::Away => ("Open on its desktop, you are elsewhere", theme::QUIET),
    };
    let buttons = match place {
        Where::Here => 100.0,
        Where::OnItsDesktop | Where::Away => 214.0,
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
            && put(ui, 108.0, accent_button(text))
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
        6.0,
        Color32::TRANSPARENT,
        Stroke::new(1.0, theme::white(22)),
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
        if index.0 % 2 == 0 {
            painter.rect_filled(row.shrink(1.0), 5.0, theme::white(8));
        }
        if index.0 > 0 {
            painter.hline(row.x_range(), row.top(), Stroke::new(1.0, theme::white(14)));
        }
        let now = record.and_then(|r| r.actions.get(&index));
        if action_row(ui, row, step, now, busy) {
            action = Some(CardAction::Switch);
        }
    }
    action
}

const ACTION_ROW: f32 = 50.0;

/// One action and its state. True when the user asks to open it again.
fn action_row(
    ui: &mut Ui,
    row: Rect,
    step: &ProjectAction,
    now: Option<&ActionState>,
    busy: bool,
) -> bool {
    let painter = ui.painter().clone();
    let (title, detail) = describe(step);
    let (dot, detail, detail_color, side, again) = match now {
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
        (Some(_), _) if !busy => 96.0,
        (_, Some(_)) => 128.0,
        _ => 8.0,
    };
    let text_left = row.left() + 32.0;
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
            Pos2::new(row.right() - 92.0, row.center().y - 14.0),
            Vec2::new(84.0, 28.0),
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

fn leaving_words(when: WhenLeaving) -> &'static str {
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
            let name = Path::new(program)
                .file_stem()
                .map_or_else(|| program.clone(), |s| s.to_string_lossy().into_owned());
            let detail = if args.is_empty() {
                "App".to_owned()
            } else {
                args.join(" ")
            };
            (friendly_name(&name), detail)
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
    }
}

/// Names people know for programs usually started by their short name.
fn friendly_name(program: &str) -> String {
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
    painter.circle_filled(badge, 11.0, theme::project_color(&project.color));
    painter.text(
        badge,
        Align2::CENTER_CENTER,
        &project.initials,
        theme::bold(9.5),
        Color32::WHITE,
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

pub fn button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).font(theme::regular(13.0)))
}

fn small_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).font(theme::regular(12.5)))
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
