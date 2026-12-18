# Warren project files

A project is one TOML file in Warren's projects folder. The file name is the
project id (`my-app.toml` -> `my-app`). Switching to a project opens its own
virtual desktop and runs its actions in order. Leaving undoes what
`when_leaving` says.

`save_project` takes the same fields as JSON: `{"name": "...", "actions": [...]}`.

## Project

| field | required | meaning |
|---|---|---|
| `name` | yes | What the user sees. |
| `initials` | no | One or two letters for the badge. Default: from the name. |
| `color` | no | `#rrggbb`. Default: picked from the name. |
| `icon` | no | Shown instead of the initials: a `.png` or `.ico` file, or a program whose icon to use. |
| `own_desktop` | no | `false` opens it on the current desktop. Default `true`. |
| `hotkey` | no | Switches to the project from any app, e.g. `"Ctrl+Alt+1"`. Only when the user asks for one. |
| `env` | no | Environment variables for everything the project starts, here and over SSH: `{"APP_ENV": "local"}`. Names are letters, digits and `_`. Never put passwords or keys here: the file is plain text. |
| `actions` | no | What opens, in this order. |

## Actions

| kind | fields | when_leaving |
|---|---|---|
| `app` | `program`, `args` (list) | `keep`, `close` |
| `website` | `url` (opens a new browser window) | `keep`, `close` |
| `steam_game` | `app_id` (number) | `keep`, `close` |
| `open` | `path` (file or folder, default app) | `keep`, `close` |
| `tunnel` | `tunnel` (a Burrow SSH tunnel name, see `list_burrow_tunnels`) | `keep`, `stop` |
| `compose` | `dir` (Docker Compose folder) | `keep`, `stop`, `remove` |
| `command` | `run` (shell command that finishes) | `keep`, `stop` |
| `service` | `run` (command that keeps running, e.g. a dev server), `dir` (folder to run it in) | `keep`, `stop` |

Every action also takes:

- `when_leaving`: default `keep`.
- `ports`: ports that must be free first. Warren stops the project that holds them.
- `shutdown`: `graceful` (default) or `force` (end the app after 5 s if Warren started it).
- `start_command`, `stop_command`: replace the default command (`compose`: `docker compose up -d` / `stop` / `down`; `command`: `stop_command` runs on leaving with `stop`). A `service` needs no stop command: `stop` ends it and everything it started.
- `on`: only `compose`, `command` and `service`.
- `health_url`: only `compose` and `service`. An address that answers (HTTP 2xx/3xx) when it is up, e.g. `http://localhost:8000/up`, checked every 30 s on the computer the action runs on. `compose` is also checked with `docker compose ps` without it. An SSH host alias from `~/.ssh/config` (see `list_ssh_hosts`); the command runs there.

`program` is a program on PATH (for example `code`, `wt` for Windows
Terminal, `explorer`) or a full path to an `.exe`. Don't guess: `list_programs`
gives the user's favorites and the installed programs with their paths.

## Example

```toml
name = "My App"
color = "#c2410c"

[[actions]]
kind = "compose"
dir = "~/src/my-app"
on = "devbox"
ports = [5432, 8000]
when_leaving = "stop"

[[actions]]
kind = "app"
program = "zed"
args = ["ssh://devbox/~/src/my-app"]

[[actions]]
kind = "website"
url = "https://my-app.example.dev"
when_leaving = "close"
```

## Running projects

`workspace_status` shows what is open. `switch_project` and `stop_project`
ask the running Warren app (it starts if needed), wait until it is done, and
return the project's state. Warren's window shows each step to the user.

## Commands

The server also offers prompts, which assistants show as commands:
`create-workspace`, `edit-workspace`, `start-workspace`, `stop-workspace`,
`workspaces`. In Claude Code they are `/mcp__warren__start-workspace` and so on.

## Rules for assistants

- Ask the user before replacing or deleting a project they made.
- Use `list_programs`, `list_ssh_hosts` and `list_burrow_tunnels` instead of guessing.
- Prefer the user's favorite programs: they are the editor, terminal and browser the user works with.
- Switch or stop only when the user asks. Stopping closes the project's apps.
- A project that is open can only be saved if its actions keep the same kinds
  and hosts in the same order. Otherwise ask the user to stop it first.
