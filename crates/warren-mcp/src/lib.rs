//! An MCP server, so AI assistants (Claude, Codex, ...) can set up Warren
//! projects for the user.
//!
//! It speaks JSON-RPC 2.0 over stdio, one message per line, as the MCP stdio
//! transport says. The assistant reads and writes the same project files the
//! editor does, through the same validation, so it can't save a project the
//! app would refuse to load.

use std::collections::BTreeSet;
use std::error::Error;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::{env, fs};

use serde_json::{Value, json};
use warren_core::config::{RawProject, new_id, parse_project};
use warren_core::model::{Project, ProjectId};
use warren_ipc::burrow::Burrow;
use warren_store::Store;

pub mod connect;
#[cfg(windows)]
mod live;
mod prompts;

/// The MCP version this server was written against.
const PROTOCOL: &str = "2025-06-18";
/// Older versions whose messages this server answers the same way.
const KNOWN_PROTOCOLS: [&str; 3] = ["2024-11-05", "2025-03-26", PROTOCOL];
const REFERENCE: &str = include_str!("reference.md");
const INSTRUCTIONS: &str = "Warren opens a project's apps, websites, containers and tunnels on \
its own Windows virtual desktop. Read config_reference before writing a project. Ask the user \
before replacing or deleting a project they made. Switch or stop projects only when the user \
asks; switching moves them to another desktop.";

/// Answers messages from `input` on `output` until the client goes away.
pub fn serve(store: &Store, input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(message) => handle(store, &message),
            Err(e) => Some(failure(Value::Null, -32700, &format!("not JSON: {e}"))),
        };
        if let Some(reply) = reply {
            serde_json::to_writer(&mut output, &reply)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
    Ok(())
}

/// The reply to one message; notifications get none.
pub fn handle(store: &Store, message: &Value) -> Option<Value> {
    let id = message.get("id").cloned()?;
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .filter(|v| KNOWN_PROTOCOLS.contains(v))
                .unwrap_or(PROTOCOL),
            "capabilities": { "tools": {}, "prompts": {} },
            "serverInfo": { "name": "warren", "title": "Warren Workspaces", "version": env!("CARGO_PKG_VERSION") },
            "instructions": INSTRUCTIONS,
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "prompts/list" => Ok(prompts::list()),
        "prompts/get" => prompts::get(&params).map_err(|text| (-32602, text)),
        "tools/call" => Ok(call(store, &params)),
        _ => Err((-32601, format!("unknown method `{method}`"))),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, text)) => failure(id, code, &text),
    })
}

fn failure(id: Value, code: i32, text: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": text } })
}

fn tools() -> Value {
    let id = json!({ "type": "string", "description": "Project id: its file name without .toml, e.g. my-app" });
    let none = json!({ "type": "object", "properties": {} });
    json!([
        {
            "name": "config_reference",
            "title": "How Warren projects are written",
            "description": "Every field and action kind of a Warren project, with an example. Read this before save_project.",
            "inputSchema": none,
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "list_projects",
            "title": "List projects",
            "description": "The user's Warren projects: id, name, what each opens, and whether it is open now.",
            "inputSchema": none,
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "get_project",
            "title": "Read a project",
            "description": "One project as JSON (the same fields save_project takes) and as its TOML file.",
            "inputSchema": { "type": "object", "properties": { "id": id }, "required": ["id"] },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "save_project",
            "title": "Create or replace a project",
            "description": "Validates and saves a project. Without id it creates a new one with an id made from the name. With id it replaces that project. Returns the saved project or the problem to fix.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": id,
                    "project": { "type": "object", "description": "name, optional initials/color/own_desktop, and actions; see config_reference" },
                },
                "required": ["project"],
            },
            "annotations": { "destructiveHint": true, "idempotentHint": true },
        },
        {
            "name": "delete_project",
            "title": "Delete a project",
            "description": "Moves a project's file into projects/deleted, where the user can get it back. Refused while the project is open.",
            "inputSchema": { "type": "object", "properties": { "id": id }, "required": ["id"] },
            "annotations": { "destructiveHint": true },
        },
        {
            "name": "workspace_status",
            "title": "What is open",
            "description": "Live state from the running Warren app: each project's status (Here, Running, Stopped, NeedsAttention) in words, and what Warren is busy with.",
            "inputSchema": none,
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "switch_project",
            "title": "Switch to a project",
            "description": "Opens the project on its own desktop and moves the user there, leaving the current project as its settings say. Warren starts if it isn't running. Waits until it is done and returns the project's state. Do this only when the user asks to switch.",
            "inputSchema": { "type": "object", "properties": { "id": id }, "required": ["id"] },
            "annotations": { "destructiveHint": false, "openWorldHint": true },
        },
        {
            "name": "stop_project",
            "title": "Stop a project",
            "description": "Closes and stops everything Warren opened for the project and removes its desktop. Unsaved work in its apps may be lost, so do this only when the user asks.",
            "inputSchema": { "type": "object", "properties": { "id": id }, "required": ["id"] },
            "annotations": { "destructiveHint": true },
        },
        {
            "name": "list_programs",
            "title": "List programs",
            "description": "The user's favorite programs (use these first: they say which editor, terminal and browser the user prefers) and the programs installed on this PC, each with the path to put in an app action's `program` and its usual arguments.",
            "inputSchema": { "type": "object", "properties": { "search": { "type": "string", "description": "Only programs whose name contains this" } } },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "list_ssh_hosts",
            "title": "List SSH hosts",
            "description": "Host aliases from the user's ~/.ssh/config, for the `on` field of compose and command actions.",
            "inputSchema": none,
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "list_burrow_tunnels",
            "title": "List Burrow SSH tunnels",
            "description": "Tunnels the user set up in Burrow SSH, for tunnel actions, and whether Burrow is installed.",
            "inputSchema": none,
            "annotations": { "readOnlyHint": true },
        },
    ])
}

/// A tool's result. Problems the assistant can fix are results with
/// `isError`, so it sees them, not protocol errors.
fn call(store: &Store, params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let outcome = match name {
        "config_reference" => Ok(Value::String(REFERENCE.to_owned())),
        "list_projects" => list_projects(store),
        "get_project" => get_project(store, &args),
        "save_project" => save_project(store, &args),
        "delete_project" => delete_project(store, &args),
        "list_ssh_hosts" => Ok(json!({ "hosts": ssh_hosts() })),
        "list_programs" => Ok(programs(store, &args)),
        "workspace_status" => workspace_status(store),
        "switch_project" => run_project(store, &args, false),
        "stop_project" => run_project(store, &args, true),
        "list_burrow_tunnels" => Ok(burrow_tunnels()),
        _ => Err(format!("unknown tool `{name}`")),
    };
    let (text, is_error) = match outcome {
        Ok(Value::String(text)) => (text, false),
        Ok(value) => (
            serde_json::to_string_pretty(&value).unwrap_or_default(),
            false,
        ),
        Err(text) => (text, true),
    };
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

type Outcome = Result<Value, String>;

/// Every project file, each read on its own: one broken file shows up as
/// a problem to fix instead of hiding every project from the assistant.
fn list_projects(store: &Store) -> Outcome {
    let state = store.state().unwrap_or_default();
    let projects: Vec<Value> = project_files(store)
        .into_iter()
        .map(|(id, read)| match read {
            Ok(project) => {
                let open = state.project(&project.id).is_some_and(|p| p.is_open());
                let actions: Vec<String> = project.actions.iter().map(|a| a.kind.label()).collect();
                json!({ "id": project.id, "name": project.name, "open": open, "actions": actions })
            }
            Err(problem) => json!({
                "id": id,
                "problem": problem,
                "fix": "get_project shows the file; save_project with this id replaces it",
            }),
        })
        .collect();
    Ok(json!({ "projects": projects, "folder": store.projects_dir }))
}

/// `(id, project or what is wrong with its file)` for every `*.toml`.
fn project_files(store: &Store) -> Vec<(String, Result<Project, String>)> {
    let Ok(entries) = fs::read_dir(&store.projects_dir) else {
        return Vec::new();
    };
    let mut files: Vec<(String, Result<Project, String>)> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .filter_map(|path| {
            let id = path.file_stem()?.to_str()?.to_owned();
            let read = fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|text| parse_project(&id, &text).map_err(|e| chain(&e)));
            Some((id, read))
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn get_project(store: &Store, args: &Value) -> Outcome {
    let id = project_id(args)?;
    let path = store.project_file(&id);
    let text = fs::read_to_string(&path).map_err(|_| format!("there is no project `{id}`"))?;
    let raw: RawProject = toml_parse(&text)?;
    Ok(json!({ "id": id, "project": raw, "toml": text, "file": path }))
}

fn toml_parse(text: &str) -> Result<RawProject, String> {
    toml::from_str(text).map_err(|e| e.to_string())
}

fn save_project(store: &Store, args: &Value) -> Outcome {
    let project = args.get("project").cloned().ok_or("`project` is missing")?;
    let raw: RawProject =
        serde_json::from_value(project).map_err(|e| format!("the project is not valid: {e}"))?;
    let files = project_files(store);
    let id = match args.get("id").and_then(Value::as_str) {
        Some(id) => ProjectId::new(id).map_err(|e| e.to_string())?,
        None => new_id(&raw.name, |candidate| {
            files.iter().any(|(id, _)| id == candidate)
        }),
    };
    let existed = files.iter().any(|(file, _)| file == id.as_str());
    let replaced = files
        .iter()
        .find(|(file, _)| file == id.as_str())
        .and_then(|(_, read)| read.as_ref().ok());
    let open = store
        .state()
        .unwrap_or_default()
        .project(&id)
        .is_some_and(|p| p.is_open());
    if let (Some(old), true) = (replaced, open) {
        let new = raw.clone().resolve(id.clone()).map_err(|e| chain(&e))?;
        if !old.same_layout(&new) {
            return Err(format!(
                "`{id}` is open. While it is open, only changes that keep the same kinds of actions \
                 on the same hosts in the same order can be saved. Ask the user to stop it first."
            ));
        }
    }
    let saved = store.save_project(&id, &raw).map_err(|e| chain(&e))?;
    Ok(json!({
        "id": saved.id,
        "name": saved.name,
        "created": !existed,
        "file": store.project_file(&id),
    }))
}

fn delete_project(store: &Store, args: &Value) -> Outcome {
    let id = project_id(args)?;
    if !store.project_file(&id).exists() {
        return Err(format!("there is no project `{id}`"));
    }
    let open = store
        .state()
        .unwrap_or_default()
        .project(&id)
        .is_some_and(|p| p.is_open());
    if open {
        return Err(format!("`{id}` is open. Ask the user to stop it first."));
    }
    store.delete_project(&id).map_err(|e| chain(&e))?;
    Ok(Value::String(format!(
        "Moved `{id}` to {}",
        store.projects_dir.join("deleted").display()
    )))
}

#[cfg(windows)]
fn workspace_status(store: &Store) -> Outcome {
    Ok(live::status_json(store))
}

#[cfg(windows)]
fn run_project(store: &Store, args: &Value, stop: bool) -> Outcome {
    let id = project_id(args)?;
    live::run(store, id.as_str(), stop)
}

#[cfg(not(windows))]
fn workspace_status(_: &Store) -> Outcome {
    Err(ONLY_WINDOWS.into())
}

#[cfg(not(windows))]
fn run_project(_: &Store, _: &Value, _: bool) -> Outcome {
    Err(ONLY_WINDOWS.into())
}

#[cfg(not(windows))]
const ONLY_WINDOWS: &str = "switching projects works on Windows only";

fn project_id(args: &Value) -> Result<ProjectId, String> {
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .ok_or("`id` is missing")?;
    ProjectId::new(id).map_err(|e| e.to_string())
}

fn programs(store: &Store, args: &Value) -> Value {
    let search = args
        .get("search")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase();
    let wanted = |name: &str| search.is_empty() || name.to_lowercase().contains(&search);
    let favorites = warren_store::Favorites::load(&store.favorites_file());
    let favorites: Vec<Value> = favorites
        .apps
        .iter()
        .filter(|app| wanted(&app.name))
        .map(|app| json!({ "name": app.name, "program": app.program, "arguments": app.arguments }))
        .collect();
    #[cfg(windows)]
    let installed: Vec<Value> = warren_platform_windows::apps::installed_apps()
        .into_iter()
        .filter(|app| wanted(&app.name))
        .map(|app| json!({ "name": app.name, "program": app.program, "arguments": app.arguments }))
        .collect();
    #[cfg(not(windows))]
    let installed: Vec<Value> = Vec::new();
    json!({ "favorites": favorites, "installed": installed })
}

fn burrow_tunnels() -> Value {
    match Burrow::look() {
        Burrow::NotInstalled => json!({
            "installed": false,
            "get_it": warren_ipc::burrow::STORE_URL,
            "tunnels": [],
        }),
        Burrow::Installed { tunnels } => json!({ "installed": true, "tunnels": tunnels }),
    }
}

/// Host aliases from `~/.ssh/config`, without patterns like `*`.
pub fn ssh_hosts() -> Vec<String> {
    let Some(home) = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME")) else {
        return Vec::new();
    };
    let path = PathBuf::from(home).join(".ssh").join("config");
    fs::read_to_string(path)
        .map(|text| hosts_in(&text))
        .unwrap_or_default()
}

fn hosts_in(config: &str) -> Vec<String> {
    let mut hosts = BTreeSet::new();
    for line in config.lines() {
        let line = line.trim();
        let mut words = line.split_whitespace();
        let is_host = words
            .next()
            .is_some_and(|word| word.eq_ignore_ascii_case("host"));
        if !is_host {
            continue;
        }
        for alias in words.map(|w| w.trim_matches('"')) {
            if !alias.contains(['*', '?', '!']) {
                hosts.insert(alias.to_owned());
            }
        }
    }
    hosts.into_iter().collect()
}

/// An error with its causes, as one line.
fn chain(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests;
