//! `warren` command line client.
//!
//! Validates project configs, shows plans, and on Windows runs them:
//! switches to a project, stops one, or shows what is open.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use warren_core::config::parse_project;
use warren_core::exec::{self, Outcome, Platform, Report};
use warren_core::model::ProjectId;
use warren_core::plan::{Catalog, Plan, plan_stop, plan_switch};
use warren_core::state::{State, World};

#[derive(Parser)]
#[command(
    name = "warren",
    version,
    about = "Switch between projects, each on its own desktop"
)]
struct Cli {
    /// Folder with one `<project>.toml` per project.
    /// Default: `%APPDATA%\Warren\projects` on Windows, `./projects` elsewhere.
    #[arg(long, global = true)]
    projects: Option<PathBuf>,

    /// Where Warren keeps its record of what it opened.
    /// Default: `%LOCALAPPDATA%\Warren\state.json` on Windows, `./state.json` elsewhere.
    #[arg(long, global = true)]
    state_file: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check every project file and list the projects.
    Validate,
    /// Show what is open, per project.
    Status,
    /// Switch to a project: open it on its own desktop.
    Switch(RunArgs),
    /// Stop a project: undo everything Warren opened for it.
    Stop(RunArgs),
}

#[derive(clap::Args)]
struct RunArgs {
    /// Project id (its file name without `.toml`).
    project: String,
    /// Only show the plan; change nothing.
    #[arg(long)]
    dry_run: bool,
    /// For a dry run: snapshot of listening ports as JSON instead of the
    /// real ones. Missing means all ports are free.
    #[arg(long, requires = "dry_run")]
    world: Option<PathBuf>,
    /// Print the plan with every detail instead of one line per step.
    #[arg(long)]
    debug: bool,
}

/// Exit codes other tools (the Command Palette extension) can rely on.
mod exit {
    pub const FAILED: u8 = 1;
    pub const CONFIG: u8 = 2;
    pub const BLOCKED: u8 = 3;
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::from(exit::CONFIG)
        }
    }
}

fn run(cli: &Cli) -> Result<ExitCode> {
    let projects_dir = cli.projects.clone().unwrap_or_else(default_projects_dir);
    let state_file = cli.state_file.clone().unwrap_or_else(default_state_file);
    let catalog = load_catalog(&projects_dir)?;
    match &cli.command {
        Command::Validate => {
            for project in catalog.values() {
                println!(
                    "{:<20} {} ({} actions)",
                    project.id.as_str(),
                    project.name,
                    project.actions.len()
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Status => {
            let state: State = read_json(Some(&state_file))?;
            print_status(&catalog, &state);
            Ok(ExitCode::SUCCESS)
        }
        Command::Switch(args) | Command::Stop(args) => {
            let target = ProjectId::new(args.project.as_str())?;
            let stop = matches!(cli.command, Command::Stop(_));
            if args.dry_run {
                let state: State = read_json(Some(&state_file))?;
                let world: World = read_json(args.world.as_deref())?;
                let plan = if stop {
                    plan_stop(&target, &catalog, &state)?
                } else {
                    plan_switch(&target, &catalog, &state, &world)?
                };
                return Ok(print_plan(&plan, args.debug));
            }
            let mut platform = native_platform()?;
            let report = execute(&mut platform, &catalog, &state_file, &target, stop)?;
            Ok(report_code(&report))
        }
    }
}

#[cfg(windows)]
fn native_platform() -> Result<warren_platform_windows::WindowsPlatform> {
    Ok(warren_platform_windows::WindowsPlatform::new())
}

#[cfg(not(windows))]
fn native_platform() -> Result<NoPlatform> {
    bail!("switching and stopping only work on Windows for now; use --dry-run")
}

/// Stand-in so the code below type-checks on other systems.
#[cfg(not(windows))]
enum NoPlatform {}

#[cfg(not(windows))]
impl Platform for NoPlatform {
    type Error = std::io::Error;
    fn ensure_desktop(&mut self, _: &str, _: Option<&str>) -> Result<String, Self::Error> {
        match *self {}
    }
    fn go_to_desktop(&mut self, _: &str) -> Result<(), Self::Error> {
        match *self {}
    }
    fn remove_desktop(&mut self, _: &str) -> Result<(), Self::Error> {
        match *self {}
    }
    fn apply(
        &mut self,
        _: &warren_core::model::Action,
        _: Option<&str>,
    ) -> Result<Vec<warren_core::state::Resource>, Self::Error> {
        match *self {}
    }
    fn undo(
        &mut self,
        _: &warren_core::model::Action,
        _: &[warren_core::state::Resource],
        _: &warren_core::plan::UndoReason,
    ) -> Result<(), Self::Error> {
        match *self {}
    }
    fn is_alive(&mut self, _: &warren_core::state::Resource) -> bool {
        match *self {}
    }
    fn snapshot(
        &mut self,
        _: &std::collections::BTreeSet<warren_core::model::Host>,
    ) -> Result<World, Self::Error> {
        match *self {}
    }
}

/// Reconciles the saved state with reality, plans, and runs the plan,
/// saving the state after every step.
fn execute<P: Platform>(
    platform: &mut P,
    catalog: &Catalog,
    state_file: &Path,
    target: &ProjectId,
    stop: bool,
) -> Result<Report> {
    let mut state: State = read_json(Some(state_file))?;
    if exec::reconcile(&mut state, platform) {
        write_state(state_file, &state)?;
    }
    let plan = if stop {
        plan_stop(target, catalog, &state)?
    } else {
        let project = catalog
            .get(target)
            .with_context(|| format!("there is no project `{target}`"))?;
        let world = platform
            .snapshot(&exec::hosts_to_check(project))
            .context("cannot check which ports are in use")?;
        plan_switch(target, catalog, &state, &world)?
    };

    let mut save_error = None;
    let report = exec::execute(&plan, catalog, &mut state, platform, |step, state| {
        let mark = match &step.outcome {
            Outcome::Done => "ok     ".to_owned(),
            Outcome::Skipped(why) => format!("skipped ({why})"),
            Outcome::Blocked(why) => format!("BLOCKED: {why}"),
            Outcome::Failed(why) => format!("FAILED: {why}"),
        };
        println!("{:<60} {mark}", step.step.to_string());
        if let Err(err) = write_state(state_file, state) {
            save_error.get_or_insert(err);
        }
    });
    if let Some(err) = save_error {
        return Err(err);
    }
    Ok(report)
}

fn report_code(report: &Report) -> ExitCode {
    let blocked = report
        .steps
        .iter()
        .any(|s| matches!(s.outcome, Outcome::Blocked(_)));
    let failed = report
        .steps
        .iter()
        .any(|s| matches!(s.outcome, Outcome::Failed(_)));
    match (failed, blocked) {
        (true, _) => ExitCode::from(exit::FAILED),
        (false, true) => ExitCode::from(exit::BLOCKED),
        (false, false) => ExitCode::SUCCESS,
    }
}

fn print_status(catalog: &Catalog, state: &State) {
    for project in catalog.values() {
        let status = state.status(project);
        let current = if state.current.as_ref() == Some(&project.id) {
            " (current)"
        } else {
            ""
        };
        println!("{:<20} {status:?}{current}", project.id.as_str());
    }
}

fn default_projects_dir() -> PathBuf {
    match std::env::var_os("APPDATA") {
        Some(dir) if cfg!(windows) => PathBuf::from(dir).join("Warren").join("projects"),
        _ => PathBuf::from("projects"),
    }
}

fn default_state_file() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA") {
        Some(dir) if cfg!(windows) => PathBuf::from(dir).join("Warren").join("state.json"),
        _ => PathBuf::from("state.json"),
    }
}

fn load_catalog(dir: &Path) -> Result<Catalog> {
    let entries = fs::read_dir(dir)
        .with_context(|| format!("cannot open projects folder {}", dir.display()))?;
    let mut catalog = BTreeMap::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "toml") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            bail!("project file name is not valid UTF-8: {}", path.display());
        };
        let text =
            fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let project = parse_project(id, &text).with_context(|| format!("in {}", path.display()))?;
        catalog.insert(project.id.clone(), project);
    }
    Ok(catalog)
}

/// Reads JSON; a missing file means the default (nothing open, no ports).
fn read_json<T: serde::de::DeserializeOwned + Default>(path: Option<&Path>) -> Result<T> {
    let Some(path) = path else {
        return Ok(T::default());
    };
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(err) => return Err(err).with_context(|| format!("cannot read {}", path.display())),
    };
    serde_json::from_str(&text).with_context(|| format!("invalid JSON in {}", path.display()))
}

/// Writes the state through a temporary file, so a crash never leaves a
/// half-written record.
fn write_state(path: &Path, state: &State) -> Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(state)?;
    fs::write(&tmp, text).with_context(|| format!("cannot write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}

fn print_plan(plan: &Plan, debug: bool) -> ExitCode {
    if debug {
        println!("{plan:#?}");
    } else {
        print!("{plan}");
    }
    if plan.is_blocked() {
        ExitCode::from(exit::BLOCKED)
    } else {
        ExitCode::SUCCESS
    }
}
