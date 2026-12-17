//! `warren` command line client.
//!
//! For now this works on files only: it validates project configs and shows
//! the plan a switch or stop would run, without touching the system.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use warren_core::config::parse_project;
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
    #[arg(long, global = true, default_value = "projects")]
    projects: PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check every project file and list the projects.
    Validate,
    /// Show what switching to a project would do.
    Switch(PlanArgs),
    /// Show what stopping a project would do.
    Stop(PlanArgs),
}

#[derive(clap::Args)]
struct PlanArgs {
    /// Project id (its file name without `.toml`).
    project: String,
    /// Warren state as JSON. Missing means nothing is open.
    #[arg(long)]
    state: Option<PathBuf>,
    /// Snapshot of listening ports as JSON. Missing means all ports are free.
    #[arg(long)]
    world: Option<PathBuf>,
    /// Print the plan with every detail instead of one line per step.
    #[arg(long)]
    debug: bool,
}

/// Exit codes other tools (the Command Palette extension) can rely on.
mod exit {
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
    let catalog = load_catalog(&cli.projects)?;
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
        Command::Switch(args) => {
            let (target, state, world) = plan_inputs(args)?;
            let plan = plan_switch(&target, &catalog, &state, &world)?;
            Ok(print_plan(&plan, args.debug))
        }
        Command::Stop(args) => {
            let (target, state, _) = plan_inputs(args)?;
            let plan = plan_stop(&target, &catalog, &state)?;
            Ok(print_plan(&plan, args.debug))
        }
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

fn plan_inputs(args: &PlanArgs) -> Result<(ProjectId, State, World)> {
    let target = ProjectId::new(args.project.as_str())?;
    let state = read_json(args.state.as_deref())?;
    let world = read_json(args.world.as_deref())?;
    Ok((target, state, world))
}

fn read_json<T: serde::de::DeserializeOwned + Default>(path: Option<&Path>) -> Result<T> {
    let Some(path) = path else {
        return Ok(T::default());
    };
    let text =
        fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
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
