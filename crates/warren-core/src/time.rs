//! Time tracking: how long the user worked on each project, and in which
//! app.
//!
//! Time counts while a project's desktop is the one in front and the user
//! is at the computer. Each app has its own time within the project: the
//! one in focus. After `idle_limit` without a key or mouse move, the idle
//! stretch is taken back and nothing counts until the user returns.
//!
//! The [`Tracker`] is fed a [`Sample`] every few seconds and hands back
//! finished [`Segment`]s; [`summarize`] adds them up. No clock and no files
//! here: the app does both.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A stretch of time on one project, in one app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    /// Local date it started on, `YYYY-MM-DD`.
    pub day: String,
    pub project: String,
    /// The app in focus, e.g. "Zed".
    pub app: String,
    /// Unix seconds.
    pub start: u64,
    pub end: u64,
}

impl Segment {
    pub fn seconds(&self) -> u64 {
        self.end.saturating_sub(self.start)
    }
}

/// What the user is doing right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    /// Unix seconds.
    pub now: u64,
    /// Seconds since the last key press or mouse move.
    pub idle: u64,
    /// The project whose desktop is in front, [`UNASSIGNED`] on a desktop
    /// of no project, `None` when nothing should count.
    pub project: Option<String>,
    /// The app in focus. `None` on the lock screen or with nothing in focus.
    pub app: Option<String>,
    /// Minutes the local time is ahead of UTC, for the day.
    pub utc_offset_minutes: i32,
}

/// A segment is written down at least this often, so a crash or power cut
/// loses at most this much.
const CHECKPOINT: u64 = 60;

/// The project of time on a desktop that is no project's, so the total
/// shows how much of the day went into projects.
pub const UNASSIGNED: &str = "";

/// A longer pause between samples means the computer slept.
const ASLEEP: u64 = 60;

#[derive(Debug, Clone)]
struct Open {
    project: String,
    app: String,
    start: u64,
    /// The last sample that counted.
    seen: u64,
    utc_offset_minutes: i32,
}

/// Turns samples into segments.
#[derive(Debug, Clone)]
pub struct Tracker {
    idle_limit: u64,
    open: Option<Open>,
    last: Option<u64>,
}

impl Tracker {
    /// `idle_limit` in seconds: idle longer than this does not count.
    pub fn new(idle_limit: u64) -> Self {
        Self {
            idle_limit: idle_limit.max(1),
            open: None,
            last: None,
        }
    }

    /// Takes in what the user is doing and returns what is finished.
    pub fn sample(&mut self, sample: &Sample) -> Vec<Segment> {
        let mut done = Vec::new();
        // Asleep: the time since the last sample did not happen at the desk.
        if let Some(last) = self.last
            && sample.now.saturating_sub(last) > ASLEEP
        {
            done.extend(self.close_at(last));
        }
        self.last = Some(sample.now);

        if sample.idle >= self.idle_limit {
            // The user left when the idle time began.
            let left = sample.now.saturating_sub(sample.idle);
            done.extend(self.close_at(left));
            return done;
        }
        let (Some(project), Some(app)) = (&sample.project, &sample.app) else {
            done.extend(self.close_at(sample.now));
            return done;
        };

        let same = self
            .open
            .as_ref()
            .is_some_and(|o| o.project == *project && o.app == *app);
        if same {
            if let Some(open) = &mut self.open {
                open.seen = sample.now;
            }
            let due = self
                .open
                .as_ref()
                .is_some_and(|o| sample.now.saturating_sub(o.start) >= CHECKPOINT);
            if due {
                // Up to the last input: if the user has gone, the rest may
                // be taken back.
                let input = sample.now.saturating_sub(sample.idle);
                done.extend(self.close_at(input));
                self.start(project, app, sample);
                if let Some(open) = &mut self.open {
                    open.start = input;
                }
            }
        } else {
            done.extend(self.close_at(sample.now));
            self.start(project, app, sample);
        }
        done
    }

    /// Ends the open segment, e.g. when Warren quits.
    pub fn finish(&mut self) -> Option<Segment> {
        let seen = self.open.as_ref()?.seen;
        self.close_at(seen)
    }

    fn start(&mut self, project: &str, app: &str, sample: &Sample) {
        self.open = Some(Open {
            project: project.to_owned(),
            app: app.to_owned(),
            start: sample.now,
            seen: sample.now,
            utc_offset_minutes: sample.utc_offset_minutes,
        });
    }

    /// Closes the open segment at `end` (never before its start).
    fn close_at(&mut self, end: u64) -> Option<Segment> {
        let open = self.open.take()?;
        (end > open.start).then(|| Segment {
            day: local_day(open.start, open.utc_offset_minutes),
            project: open.project,
            app: open.app,
            start: open.start,
            end,
        })
    }
}

/// The local date of a Unix time, `YYYY-MM-DD`.
pub fn local_day(unix: u64, utc_offset_minutes: i32) -> String {
    let local = unix as i64 + i64::from(utc_offset_minutes) * 60;
    day_text(local.div_euclid(86_400))
}

/// The Monday-to-Sunday week `weeks` weeks after the one `day` is in
/// (negative: before), as its first and last day. `None` if `day` is not
/// `YYYY-MM-DD`.
pub fn week(day: &str, weeks: i64) -> Option<(String, String)> {
    let days = days_from_text(day)?;
    // 1970-01-01 was a Thursday: three days after a Monday.
    let monday = days - (days + 3).rem_euclid(7) + weeks * 7;
    Some((day_text(monday), day_text(monday + 6)))
}

/// The days from `from` to `to`, both included.
pub fn days_between(from: &str, to: &str) -> Vec<String> {
    match (days_from_text(from), days_from_text(to)) {
        (Some(a), Some(b)) => (a..=b).map(day_text).collect(),
        _ => Vec::new(),
    }
}

fn day_text(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn days_from_text(day: &str) -> Option<i64> {
    let mut parts = day.splitn(3, '-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// A calendar date as days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Days since 1970-01-01 as a calendar date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Time on one project, and in each of its apps, most first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectTime {
    pub project: String,
    pub seconds: u64,
    pub apps: Vec<AppTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppTime {
    pub app: String,
    pub seconds: u64,
}

/// Adds up the segments from day `from` to day `to` (both `YYYY-MM-DD`,
/// both included), per project and app, most time first.
pub fn summarize<'a>(
    segments: impl IntoIterator<Item = &'a Segment>,
    from: &str,
    to: &str,
) -> Vec<ProjectTime> {
    let mut totals: BTreeMap<&str, BTreeMap<&str, u64>> = BTreeMap::new();
    for segment in segments {
        if segment.day.as_str() < from || segment.day.as_str() > to {
            continue;
        }
        *totals
            .entry(&segment.project)
            .or_default()
            .entry(&segment.app)
            .or_default() += segment.seconds();
    }
    let mut projects: Vec<ProjectTime> = totals
        .into_iter()
        .map(|(project, apps)| {
            let mut apps: Vec<AppTime> = apps
                .into_iter()
                .map(|(app, seconds)| AppTime {
                    app: app.to_owned(),
                    seconds,
                })
                .collect();
            apps.sort_by(|a, b| b.seconds.cmp(&a.seconds).then(a.app.cmp(&b.app)));
            ProjectTime {
                project: project.to_owned(),
                seconds: apps.iter().map(|a| a.seconds).sum(),
                apps,
            }
        })
        .collect();
    projects.sort_by(|a, b| b.seconds.cmp(&a.seconds).then(a.project.cmp(&b.project)));
    projects
}

/// `1 h 05 min`, `12 min`, `< 1 min`.
pub fn format_duration(seconds: u64) -> String {
    let minutes = seconds / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "< 1 min".to_owned(),
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m:02} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_797_552_000; // 2026-12-18 00:00 UTC

    fn at(now: u64, idle: u64, project: Option<&str>, app: Option<&str>) -> Sample {
        Sample {
            now,
            idle,
            project: project.map(str::to_owned),
            app: app.map(str::to_owned),
            utc_offset_minutes: 60,
        }
    }

    fn run(tracker: &mut Tracker, samples: &[Sample]) -> Vec<Segment> {
        let mut out: Vec<Segment> = samples.iter().flat_map(|s| tracker.sample(s)).collect();
        out.extend(tracker.finish());
        out
    }

    /// Project, app and seconds, with checkpoint pieces that follow on
    /// from each other put back together.
    fn spans(segments: &[Segment]) -> Vec<(&str, &str, u64)> {
        let mut out: Vec<(&str, &str, u64)> = Vec::new();
        let mut last_end = None;
        for s in segments {
            match out.last_mut() {
                Some((project, app, seconds))
                    if *project == s.project && *app == s.app && last_end == Some(s.start) =>
                {
                    *seconds += s.seconds();
                }
                _ => out.push((s.project.as_str(), s.app.as_str(), s.seconds())),
            }
            last_end = Some(s.end);
        }
        out
    }

    #[test]
    fn each_app_gets_its_own_time_in_the_project() {
        let mut t = Tracker::new(300);
        let out = run(
            &mut t,
            &[
                at(T0, 0, Some("app"), Some("Zed")),
                at(T0 + 30, 0, Some("app"), Some("Zed")),
                at(T0 + 60, 0, Some("app"), Some("Zen")),
                at(T0 + 90, 0, Some("app"), Some("Zen")),
            ],
        );
        assert_eq!(spans(&out), vec![("app", "Zed", 60), ("app", "Zen", 30)]);
    }

    #[test]
    fn idle_time_is_taken_back() {
        let mut t = Tracker::new(300);
        let mut samples = Vec::new();
        // Works for 100 s, then walks away for 10 minutes.
        for s in (0_u64..=600).step_by(10) {
            let idle = s.saturating_sub(100);
            samples.push(at(T0 + 100 + s, idle, Some("app"), Some("Zed")));
        }
        let out = run(&mut t, &samples);
        // Counts the 100 s before leaving, nothing after.
        assert_eq!(spans(&out), vec![("app", "Zed", 100)]);
    }

    #[test]
    fn short_pauses_count() {
        let mut t = Tracker::new(300);
        let out = run(
            &mut t,
            &[
                at(T0, 0, Some("app"), Some("Zed")),
                // Reading for four minutes without touching anything.
                at(T0 + 30, 30, Some("app"), Some("Zed")),
                at(T0 + 59, 59, Some("app"), Some("Zed")),
            ],
        );
        assert_eq!(spans(&out), vec![("app", "Zed", 59)]);
    }

    #[test]
    fn nothing_counts_without_a_project_or_an_app() {
        let mut t = Tracker::new(300);
        let out = run(
            &mut t,
            &[
                at(T0, 0, None, Some("Zed")),
                at(T0 + 10, 0, Some("app"), None),
                at(T0 + 20, 0, Some("app"), Some("Zed")),
                at(T0 + 30, 0, None, Some("Zed")),
                at(T0 + 40, 0, None, Some("Zed")),
            ],
        );
        assert_eq!(spans(&out), vec![("app", "Zed", 10)]);
    }

    #[test]
    fn sleep_ends_the_segment_at_the_last_sample() {
        let mut t = Tracker::new(300);
        let out = run(
            &mut t,
            &[
                at(T0, 0, Some("app"), Some("Zed")),
                at(T0 + 20, 0, Some("app"), Some("Zed")),
                // Woke up an hour later and touched the mouse.
                at(T0 + 3_620, 0, Some("app"), Some("Zed")),
                at(T0 + 3_640, 0, Some("app"), Some("Zed")),
            ],
        );
        assert_eq!(spans(&out), vec![("app", "Zed", 20), ("app", "Zed", 20)]);
    }

    #[test]
    fn long_stretches_are_written_down_as_they_go() {
        let mut t = Tracker::new(300);
        let mut written = 0;
        for s in (0..=CHECKPOINT * 3).step_by(10) {
            written += t.sample(&at(T0 + s, 0, Some("app"), Some("Zed"))).len();
        }
        assert_eq!(written, 3);
    }

    #[test]
    fn summary_adds_up_by_project_and_app() {
        let segment = |day: &str, project: &str, app: &str, seconds: u64| Segment {
            day: day.to_owned(),
            project: project.to_owned(),
            app: app.to_owned(),
            start: T0,
            end: T0 + seconds,
        };
        let segments = [
            segment("2026-12-17", "app", "Zed", 600),
            segment("2026-12-18", "app", "Zed", 1_200),
            segment("2026-12-18", "app", "Zen", 300),
            segment("2026-12-18", "mail", "Thunderbird", 900),
            segment("2026-12-19", "app", "Zed", 5_000),
        ];
        let summary = summarize(&segments, "2026-12-17", "2026-12-18");
        assert_eq!(summary.len(), 2);
        assert_eq!(summary[0].project, "app");
        assert_eq!(summary[0].seconds, 2_100);
        assert_eq!(summary[0].apps[0].app, "Zed");
        assert_eq!(summary[0].apps[0].seconds, 1_800);
        assert_eq!(summary[1].project, "mail");
    }

    #[test]
    fn days_are_local() {
        // 23:30 UTC is already the next day in Bratislava.
        assert_eq!(local_day(T0 - 1_800, 60), "2026-12-18");
        assert_eq!(local_day(T0 - 1_800, 0), "2026-12-17");
        assert_eq!(local_day(951_782_400, 0), "2000-02-29");
        assert_eq!(format_duration(3_900), "1 h 05 min");
        assert_eq!(format_duration(59), "< 1 min");
    }

    #[test]
    fn weeks_run_monday_to_sunday() {
        let week_of = |day: &str, weeks: i64| week(day, weeks).expect("a day");
        // 2026-12-18 is a Friday.
        assert_eq!(
            week_of("2026-12-18", 0),
            ("2026-12-14".to_owned(), "2026-12-20".to_owned())
        );
        assert_eq!(
            week_of("2026-12-14", 0),
            ("2026-12-14".to_owned(), "2026-12-20".to_owned())
        );
        assert_eq!(
            week_of("2026-12-20", 0),
            ("2026-12-14".to_owned(), "2026-12-20".to_owned())
        );
        assert_eq!(
            week_of("2026-12-18", 2),
            ("2026-12-28".to_owned(), "2027-01-03".to_owned())
        );
        assert_eq!(
            week_of("2024-03-01", -1),
            ("2024-02-19".to_owned(), "2024-02-25".to_owned())
        );
        assert_eq!(week("someday", 0), None);
        assert_eq!(days_between("2026-12-30", "2027-01-02").len(), 4);
    }
}
