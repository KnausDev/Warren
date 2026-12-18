//! `warren` command line client.
//!
//! Validates project configs, shows plans, and on Windows runs them:
//! switches to a project, stops one, or shows what is open.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[cfg(not(windows))]
use anyhow::bail;
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
#[cfg(not(windows))]
use warren_core::exec::Platform;
use warren_core::exec::{Outcome, Report};
use warren_core::model::ProjectId;
use warren_core::plan::{Catalog, Plan, plan_stop, plan_switch};
use warren_core::state::{State, World};
use warren_store::{Mode, Store};

#[derive(Parser)]
#[command(
    name = "warren",
    version,
    about = "Switch between projects, each on its own desktop"
)]
struct Cli {
    /// Folder with one `<project>.toml` per project.
    /// Default: `~/.config/warren/projects`, or `$WARREN_DIR/projects`.
    #[arg(long, global = true)]
    projects: Option<PathBuf>,

    /// Where Warren keeps its record of what it opened.
    /// Default: `~/.config/warren/state.json`, or `$WARREN_DIR/state.json`.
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
    /// Serve MCP on stdin/stdout, so AI assistants can set up projects.
    Mcp,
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
    let defaults = Store::default_locations();
    let store = Store {
        projects_dir: cli.projects.clone().unwrap_or(defaults.projects_dir),
        state_file: cli.state_file.clone().unwrap_or(defaults.state_file),
    };
    if let Command::Mcp = cli.command {
        // Before loading the catalog: a broken file is something the
        // assistant should be able to see and fix.
        let stdin = std::io::stdin().lock();
        warren_mcp::serve(&store, stdin, std::io::stdout().lock())?;
        return Ok(ExitCode::SUCCESS);
    }
    let catalog = store.catalog()?;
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
        // Served above.
        Command::Mcp => Ok(ExitCode::SUCCESS),
        Command::Status => {
            print_status(&catalog, &store.state()?);
            Ok(ExitCode::SUCCESS)
        }
        Command::Switch(args) | Command::Stop(args) => {
            let target = ProjectId::new(args.project.as_str())?;
            let mode = match cli.command {
                Command::Stop(_) => Mode::Stop,
                _ => Mode::Switch,
            };
            if args.dry_run {
                let state = store.state()?;
                let world: World = read_json(args.world.as_deref())?;
                let plan = match mode {
                    Mode::Stop => plan_stop(&target, &catalog, &state)?,
                    Mode::Switch => plan_switch(&target, &catalog, &state, &world)?,
                };
                return Ok(print_plan(&plan, args.debug));
            }
            let mut platform = native_platform()?;
            let report = store.run(&mut platform, &target, mode, |step| {
                let mark = match &step.outcome {
                    Outcome::Done => "ok".to_owned(),
                    Outcome::Skipped(why) => format!("skipped ({why})"),
                    Outcome::Blocked(why) => format!("BLOCKED: {why}"),
                    Outcome::Failed(why) => format!("FAILED: {why}"),
                };
                println!("{:<50} {mark}", step.step.to_string());
            })?;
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
        _: &warren_core::exec::Place<'_>,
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
