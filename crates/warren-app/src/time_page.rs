//! The Time page of the main window: a week of time per project, and per
//! app within each project.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Align, Layout, Rect, RichText, ScrollArea, Sense, Ui, UiBuilder, Vec2};
use warren_core::plan::Catalog;
use warren_core::time::{
    ProjectTime, UNASSIGNED, days_between, format_duration, local_day, summarize, week,
};
use warren_platform_windows::WindowsPlatform;

use crate::theme;

/// Read the files again this often while the page is open.
const REFRESH: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct TimePage {
    /// 0 is this week, -1 the one before.
    weeks: i64,
    shown: Option<Week>,
}

struct Week {
    weeks: i64,
    read_at: Instant,
    from: String,
    to: String,
    projects: Vec<ProjectTime>,
    /// Each day of the week and the time on it.
    days: Vec<(String, u64)>,
    problem: Option<String>,
}

impl TimePage {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        catalog: Option<&Catalog>,
        tracking: bool,
        idle_minutes: u64,
    ) {
        if self
            .shown
            .as_ref()
            .is_none_or(|w| w.weeks != self.weeks || w.read_at.elapsed() >= REFRESH)
        {
            self.shown = Some(read_week(self.weeks));
        }
        ui.ctx().request_repaint_after(REFRESH);
        let Some(shown) = &self.shown else {
            return;
        };
        let width = area.width().min(720.0);
        let area = Rect::from_min_size(area.min, Vec2::new(width, area.height()));
        let mut weeks = self.weeks;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical().id_salt("time").show(ui, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Time").font(theme::bold(22.0)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_enabled(weeks < 0, button("›")).clicked() {
                            weeks += 1;
                        }
                        ui.label(
                            RichText::new(week_title(shown))
                                .font(theme::regular(14.0))
                                .color(theme::QUIET),
                        );
                        if ui.add(button("‹")).clicked() {
                            weeks -= 1;
                        }
                    });
                });
                let about = if tracking {
                    format!("Time counts while a project's desktop is in front, for the app in focus. After {idle_minutes} idle minutes, the idle time is taken back.")
                } else {
                    "Time tracking is off. Turn it on in Settings.".to_owned()
                };
                quiet(ui, &about);
                if let Some(problem) = &shown.problem {
                    ui.label(
                        RichText::new(problem)
                            .font(theme::regular(13.0))
                            .color(theme::RED),
                    );
                }

                let total: u64 = shown.projects.iter().map(|p| p.seconds).sum();
                let in_projects: u64 = shown
                    .projects
                    .iter()
                    .filter(|p| p.project != UNASSIGNED)
                    .map(|p| p.seconds)
                    .sum();
                ui.add_space(16.0);
                days_row(ui, &shown.days, width);
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!(
                        "Total {}, in projects {}",
                        format_duration(total),
                        format_duration(in_projects)
                    ))
                    .font(theme::bold(15.0)),
                );
                if shown.projects.is_empty() {
                    ui.add_space(8.0);
                    quiet(ui, "Nothing this week.");
                }
                let most = shown.projects.first().map_or(1, |p| p.seconds.max(1));
                for project in &shown.projects {
                    let (name, color) = if project.project == UNASSIGNED {
                        ("No project", theme::GRAY)
                    } else {
                        catalog
                        .and_then(|c| c.values().find(|p| p.id.as_str() == project.project))
                        .map_or((project.project.as_str(), theme::GRAY), |p| {
                            (p.name.as_str(), theme::project_color(&p.color))
                        })
                    };
                    ui.add_space(14.0);
                    line(ui, name, project.seconds, theme::bold(15.0));
                    bar(ui, project.seconds, most, color, 6.0);
                    for app in &project.apps {
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.add_space(14.0);
                            ui.vertical(|ui| {
                                line(ui, &app.app, app.seconds, theme::regular(13.5));
                                bar(ui, app.seconds, most, color.gamma_multiply(0.55), 3.0);
                            });
                        });
                    }
                }
            });
        });
        self.weeks = weeks;
    }
}

fn read_week(weeks: i64) -> Week {
    let platform = WindowsPlatform::new();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let today = local_day(now, platform.utc_offset_minutes());
    let (from, to) = week(&today, weeks).unwrap_or((today.clone(), today));
    let (segments, problem) =
        match warren_store::time::read_segments(&warren_store::time::time_dir(), &from, &to) {
            Ok(segments) => (segments, None),
            Err(err) => (
                Vec::new(),
                Some(format!("Can't read the time files: {err}")),
            ),
        };
    let days = days_between(&from, &to)
        .into_iter()
        .map(|day| {
            let seconds = segments
                .iter()
                .filter(|s| s.day == day)
                .map(|s| s.seconds())
                .sum();
            (day, seconds)
        })
        .collect();
    Week {
        weeks,
        read_at: Instant::now(),
        projects: summarize(&segments, &from, &to),
        from,
        to,
        days,
        problem,
    }
}

fn week_title(week: &Week) -> String {
    match week.weeks {
        0 => "This week".to_owned(),
        -1 => "Last week".to_owned(),
        _ => format!("{} – {}", short_date(&week.from), short_date(&week.to)),
    }
}

/// `2026-12-14` as `Dec 14`.
fn short_date(day: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = day
        .get(5..7)
        .and_then(|m| m.parse::<usize>().ok())
        .and_then(|m| MONTHS.get(m.wrapping_sub(1)));
    let date = day.get(8..10).map(|d| d.trim_start_matches('0'));
    match (month, date) {
        (Some(month), Some(date)) => format!("{month} {date}"),
        _ => day.to_owned(),
    }
}

/// Monday to Sunday, the time on each day.
fn days_row(ui: &mut Ui, days: &[(String, u64)], width: f32) {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let cell = width / 7.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (name, (day, seconds)) in NAMES.iter().zip(days) {
            ui.allocate_ui(Vec2::new(cell, 40.0), |ui| {
                ui.set_width(cell);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!("{name} {}", short_date(day)))
                            .font(theme::regular(12.0))
                            .color(theme::HINT),
                    );
                    let text = if *seconds == 0 {
                        "–".to_owned()
                    } else {
                        format_duration(*seconds)
                    };
                    ui.label(RichText::new(text).font(theme::regular(13.5)));
                });
            });
        }
    });
}

fn line(ui: &mut Ui, name: &str, seconds: u64, font: egui::FontId) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).font(font.clone()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(format_duration(seconds)).font(font));
        });
    });
}

fn bar(ui: &mut Ui, seconds: u64, most: u64, color: egui::Color32, height: f32) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, height / 2.0, theme::white(12));
    let share = (seconds as f32 / most as f32).clamp(0.0, 1.0);
    let filled = Rect::from_min_size(rect.min, Vec2::new(width * share, height));
    painter.rect_filled(filled, height / 2.0, color);
}

fn button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).font(theme::regular(15.0)))
        .min_size(Vec2::new(32.0, 28.0))
}

fn quiet(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(theme::regular(13.0))
            .color(theme::QUIET),
    );
}

/// Today's time, per project, most first.
pub fn today() -> Vec<ProjectTime> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let day = local_day(now, WindowsPlatform::new().utc_offset_minutes());
    warren_store::time::read_segments(&warren_store::time::time_dir(), &day, &day)
        .map(|segments| summarize(&segments, &day, &day))
        .unwrap_or_default()
}

/// The flyout's look at today: the total, each project, and the apps of
/// the one in front.
pub fn today_section(
    ui: &mut Ui,
    catalog: &Catalog,
    today: &[ProjectTime],
    focus: Option<&warren_core::model::ProjectId>,
) {
    let total: u64 = today.iter().map(|p| p.seconds).sum();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Today")
                .font(theme::regular(12.5))
                .color(theme::QUIET),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format_duration(total))
                    .font(theme::regular(12.5))
                    .color(theme::QUIET),
            );
        });
    });
    if today.is_empty() {
        quiet(ui, "Nothing yet.");
        return;
    }
    let most = today.first().map_or(1, |p| p.seconds.max(1));
    for project in today {
        let found = catalog.values().find(|p| p.id.as_str() == project.project);
        let (name, color) = match found {
            Some(p) => (p.name.as_str(), theme::project_color(&p.color)),
            None if project.project == UNASSIGNED => ("No project", theme::GRAY),
            None => (project.project.as_str(), theme::GRAY),
        };
        ui.add_space(4.0);
        line(ui, name, project.seconds, theme::regular(13.5));
        bar(ui, project.seconds, most, color, 4.0);
        let in_front = found.is_some_and(|p| Some(&p.id) == focus);
        if in_front {
            for app in project.apps.iter().take(4) {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        line(ui, &app.app, app.seconds, theme::regular(12.5));
                    });
                });
            }
        }
    }
}
