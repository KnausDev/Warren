//! Prompts: what assistants show as commands, e.g. `/start-workspace` (in
//! Claude Code `/mcp__warren__start-workspace`).

use serde_json::{Value, json};

struct Prompt {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    argument: Option<(&'static str, &'static str, bool)>,
    /// The request to the assistant. `{}` is replaced by the argument.
    text: &'static str,
}

const PROMPTS: [Prompt; 5] = [
    Prompt {
        name: "create-workspace",
        title: "Create a Warren workspace",
        description: "Set up a new Warren project from a short description",
        argument: Some((
            "description",
            "What the workspace is for, e.g. \"my-app: VS Code on ~/src/my-app, its containers on devbox, the site in the browser\"",
            false,
        )),
        text: "Create a Warren workspace (project) for me: {}\n\n\
               First call config_reference. Use list_programs (prefer my favorites), list_ssh_hosts \
               and list_burrow_tunnels instead of guessing names, and list_projects to avoid duplicates. If something important is \
               unclear (folders, hosts, what should close when I leave), ask me briefly. Then \
               show me the project in a few lines, save it with save_project, and tell me its id. \
               Don't switch to it unless I ask.",
    },
    Prompt {
        name: "edit-workspace",
        title: "Change a Warren workspace",
        description: "Change what a Warren project opens",
        argument: Some((
            "change",
            "Which workspace and what to change, e.g. \"my-app: also open the docs site\"",
            false,
        )),
        text: "Change a Warren workspace: {}\n\n\
               Use list_projects and get_project to find it, config_reference for the fields. \
               Show me the change before saving it with save_project. If the project is open and \
               the change is refused, tell me to stop it first.",
    },
    Prompt {
        name: "start-workspace",
        title: "Start a Warren workspace",
        description: "Switch to a Warren project: open it on its own desktop",
        argument: Some(("workspace", "Project name or id", true)),
        text: "Switch me to the Warren workspace \"{}\". Find its id with list_projects (match \
               the name loosely), then call switch_project and tell me in one line how it went. \
               If something failed, say what.",
    },
    Prompt {
        name: "stop-workspace",
        title: "Stop a Warren workspace",
        description: "Close everything Warren opened for a project",
        argument: Some(("workspace", "Project name or id", true)),
        text: "Stop the Warren workspace \"{}\". Find its id with list_projects, call \
               stop_project, and tell me in one line how it went.",
    },
    Prompt {
        name: "workspaces",
        title: "Warren workspaces",
        description: "What is open and what you can switch to",
        argument: None,
        text: "Show my Warren workspaces with workspace_status: one line each, what is open and \
               where I am now.",
    },
];

pub fn list() -> Value {
    let prompts: Vec<Value> = PROMPTS
        .iter()
        .map(|p| {
            let arguments: Vec<Value> = p
                .argument
                .iter()
                .map(|(name, description, required)| {
                    json!({ "name": name, "description": description, "required": required })
                })
                .collect();
            json!({
                "name": p.name,
                "title": p.title,
                "description": p.description,
                "arguments": arguments,
            })
        })
        .collect();
    json!({ "prompts": prompts })
}

/// The messages for one prompt, or why there are none.
pub fn get(params: &Value) -> Result<Value, String> {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let prompt = PROMPTS
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| format!("unknown prompt `{name}`"))?;
    let value = match prompt.argument {
        Some((argument, _, required)) => {
            let given = params
                .get("arguments")
                .and_then(|a| a.get(argument))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if given.is_empty() && required {
                return Err(format!("`{argument}` is missing"));
            }
            if given.is_empty() {
                "ask me what it is for".to_owned()
            } else {
                given.to_owned()
            }
        }
        None => String::new(),
    };
    Ok(json!({
        "description": prompt.description,
        "messages": [{
            "role": "user",
            "content": { "type": "text", "text": prompt.text.replace("{}", &value) },
        }],
    }))
}
