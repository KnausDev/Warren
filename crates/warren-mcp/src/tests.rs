use std::path::Path;

use serde_json::{Value, json};
use warren_store::Store;

use super::*;

fn store(dir: &Path) -> Store {
    Store {
        projects_dir: dir.join("projects"),
        state_file: dir.join("state.json"),
    }
}

fn temp(name: &str) -> PathBuf {
    let dir = env::temp_dir().join(format!("warren-mcp-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn tool(store: &Store, name: &str, arguments: Value) -> (String, bool) {
    let reply = handle(
        store,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                 "params": { "name": name, "arguments": arguments } }),
    )
    .unwrap_or_default();
    let result = &reply["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    (text, result["isError"].as_bool().unwrap_or(true))
}

#[test]
fn says_hello_and_lists_its_tools() {
    let dir = temp("hello");
    let store = store(&dir);
    let reply = handle(
        &store,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                 "params": { "protocolVersion": "2025-06-18", "capabilities": {},
                             "clientInfo": { "name": "test", "version": "1" } } }),
    )
    .unwrap_or_default();
    assert_eq!(reply["result"]["serverInfo"]["name"], "warren");
    assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");

    let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert_eq!(handle(&store, &initialized), None);

    let reply = handle(
        &store,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .unwrap_or_default();
    let names: Vec<&str> = reply["result"]["tools"]
        .as_array()
        .map(|tools| tools.iter().filter_map(|t| t["name"].as_str()).collect())
        .unwrap_or_default();
    assert!(names.contains(&"save_project"));
    assert!(names.contains(&"config_reference"));
    assert!(names.contains(&"switch_project") && names.contains(&"stop_project"));
}

#[test]
fn an_assistant_creates_reads_and_deletes_a_project() {
    let dir = temp("crud");
    let store = store(&dir);
    let project = json!({
        "name": "My App",
        "actions": [
            { "kind": "website", "url": "https://my-app.example.dev", "when_leaving": "close" },
            { "kind": "compose", "dir": "~/src/my-app", "on": "devbox", "when_leaving": "stop" },
        ],
    });

    let (text, failed) = tool(&store, "save_project", json!({ "project": project }));
    assert!(!failed, "{text}");
    assert!(text.contains("\"id\": \"my-app\""), "{text}");

    // A second one with the same name gets its own id.
    let (text, failed) = tool(&store, "save_project", json!({ "project": project }));
    assert!(!failed, "{text}");
    assert!(text.contains("my-app-2"), "{text}");

    let (text, failed) = tool(&store, "get_project", json!({ "id": "my-app" }));
    assert!(!failed, "{text}");
    assert!(
        text.contains("docker") || text.contains("compose"),
        "{text}"
    );

    let favorites = warren_store::Favorites {
        apps: vec![warren_store::FavoriteApp {
            name: "Zed".into(),
            program: "zed".into(),
            arguments: String::new(),
        }],
    };
    favorites.save(&store.favorites_file()).unwrap_or_default();
    let (text, failed) = tool(&store, "list_programs", json!({ "search": "ze" }));
    assert!(!failed && text.contains("\"Zed\""), "{text}");

    let (text, failed) = tool(&store, "list_projects", json!({}));
    assert!(!failed && text.contains("My App"), "{text}");

    let (text, failed) = tool(&store, "delete_project", json!({ "id": "my-app-2" }));
    assert!(!failed, "{text}");
    assert!(dir.join("projects/deleted/my-app-2.toml").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mistakes_come_back_as_text_the_assistant_can_fix() {
    let dir = temp("mistakes");
    let store = store(&dir);

    let unknown_field =
        json!({ "project": { "name": "X", "actions": [{ "kind": "app", "programm": "code" }] } });
    let (text, failed) = tool(&store, "save_project", unknown_field);
    assert!(failed);
    assert!(text.contains("programm"), "{text}");

    let missing_url = json!({ "project": { "name": "X", "actions": [{ "kind": "website" }] } });
    let (text, failed) = tool(&store, "save_project", missing_url);
    assert!(failed, "{text}");
    assert!(!dir.join("projects/x.toml").exists());

    let (_, failed) = tool(&store, "get_project", json!({ "id": "../secret" }));
    assert!(failed);

    // Never reaches the app for a project that doesn't exist.
    let (_, failed) = tool(&store, "switch_project", json!({ "id": "nothing-here" }));
    assert!(failed);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reads_host_aliases_without_patterns() {
    let config =
        "Host devbox build\n  HostName 10.0.0.2\nHost *\n  ForwardAgent no\nhost \"db\" !bad\n";
    assert_eq!(hosts_in(config), vec!["build", "db", "devbox"]);
}

#[test]
fn serves_lines_over_stdio() -> io::Result<()> {
    let dir = temp("stdio");
    let store = store(&dir);
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        "not json\n",
    );
    let mut output = Vec::new();
    serve(&store, input.as_bytes(), &mut output)?;
    let text = String::from_utf8_lossy(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains(r#""result":{}"#));
    assert!(lines[1].contains("-32700"));
    Ok(())
}

#[test]
fn prompts_become_commands() {
    let dir = temp("prompts");
    let store = store(&dir);
    let reply = handle(
        &store,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "prompts/list" }),
    )
    .unwrap_or_default();
    let names: Vec<&str> = reply["result"]["prompts"]
        .as_array()
        .map(|p| p.iter().filter_map(|p| p["name"].as_str()).collect())
        .unwrap_or_default();
    assert!(names.contains(&"create-workspace") && names.contains(&"start-workspace"));

    let reply = handle(
        &store,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "prompts/get",
                 "params": { "name": "start-workspace", "arguments": { "workspace": "My App" } } }),
    )
    .unwrap_or_default();
    let text = reply["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        text.contains("\"My App\"") && text.contains("switch_project"),
        "{text}"
    );

    let reply = handle(
        &store,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "prompts/get",
                 "params": { "name": "start-workspace", "arguments": {} } }),
    )
    .unwrap_or_default();
    assert_eq!(reply["error"]["code"], -32602);
}

#[test]
fn a_broken_file_does_not_hide_the_others() -> io::Result<()> {
    let dir = temp("broken");
    let store = store(&dir);
    fs::create_dir_all(&store.projects_dir)?;
    fs::write(store.projects_dir.join("broken.toml"), "name = 3")?;
    fs::write(store.projects_dir.join("fine.toml"), "name = \"Fine\"")?;

    let (text, failed) = tool(&store, "list_projects", json!({}));
    assert!(!failed, "{text}");
    assert!(text.contains("Fine") && text.contains("problem"), "{text}");

    // The assistant can repair it, and create others meanwhile.
    let (text, failed) = tool(
        &store,
        "save_project",
        json!({ "id": "broken", "project": { "name": "Repaired" } }),
    );
    assert!(!failed && text.contains("\"created\": false"), "{text}");
    let (_, failed) = tool(
        &store,
        "save_project",
        json!({ "project": { "name": "Fine" } }),
    );
    assert!(!failed);
    assert!(store.projects_dir.join("fine-2.toml").exists());
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
