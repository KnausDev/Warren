# Warren

Warren switches your whole PC between projects. A project is a set of things
to open: apps, websites, a Steam game, a folder, Docker containers on another
computer. Each project gets its own Windows virtual desktop. When you switch,
Warren closes or stops what you told it to, opens the next project and takes
you to its desktop.

It is meant for everyone, not only developers. "Gaming" can be Steam, a game
and a music website. "Communication" can be chat and mail on a desktop of
their own. Commands, containers and ports are there for developers, under
advanced options.

<p>
  <img src="docs/images/flyout.png" alt="Warren's tray flyout: the open project, what it opened and how each part is doing" width="380">
  <img src="docs/images/editor.png" alt="The project editor: what opens, in which order, and what happens when you leave" width="560">
</p>

> Status: early. The tray app, virtual desktops, services, health checks,
> the MCP server and the Command Palette extension work on Windows 11. Expect
> rough edges.

## Principles

- **Warren only undoes what it started.** It records every process,
  container and window it opens. A program it did not start is never closed
  or killed, even when it holds a port a project needs; Warren asks instead.
- **Every action knows how to undo itself.** No up and down scripts to write:
  per action you choose what happens when you leave (keep, close, stop).
- **Nothing leaves your PC.** No telemetry, no accounts. Other computers are
  reached over SSH with your own `~/.ssh/config`.

## Projects

One TOML file per project. See [`examples/projects`](examples/projects).

```toml
name = "My App"

[[actions]]
kind = "compose"            # Docker Compose containers
dir = "~/src/my-app"
on = "devbox"               # a host from ~/.ssh/config
ports = [5432, 8000]
when_leaving = "stop"

[[actions]]
kind = "app"
program = "zed"
args = ["ssh://devbox/~/src/my-app"]

[[actions]]
kind = "website"
url = "https://my-app.example.dev"
```

| kind | fields | when_leaving |
|---|---|---|
| `app` | `program`, `args` | `keep`, `close` |
| `website` | `url` | `keep`, `close` |
| `steam_game` | `app_id` | `keep`, `close` |
| `open` | `path` | `keep`, `close` |
| `tunnel` | `tunnel` (a Burrow SSH tunnel) | `keep`, `stop` |
| `compose` | `dir` | `keep`, `stop`, `remove` |
| `command` | `run` | `keep`, `stop` |
| `service` | `run`, `dir` | `keep`, `stop` |

Every action also takes `ports`, `shutdown` (`graceful` or `force`),
`start_command` and `stop_command`. `compose`, `command` and `service` take `on`.

### Health checks

After `docker compose up -d`, Warren waits until the containers run, and
are healthy where the compose file has a `healthcheck`. A container that
exits or turns unhealthy fails the switch, with the last lines of its log.

While a project is open, Warren checks its containers every 30 seconds,
on the computer they run on. A `compose` or `service` action can also name
an address that answers when it is up:

```toml
health_url = "http://localhost:8000/up"
```

A yellow dot means starting, a red one means something is down; the tray
icon shows it too.

### Environment variables

A project's `[env]` goes to every app, command, service and container it
starts, here and over SSH (Store apps excepted: Windows starts those). It
sits above the actions, and the editor has it next to the hotkey.

```toml
name = "My App"

[env]
APP_ENV = "local"
DATABASE_URL = "postgres://localhost/my_app"

[[actions]]
kind = "service"
run = "npm run dev"
```

The file is plain text: keep passwords and keys out of it.

### Services

A `service` is a command that keeps running while the project is open: a
dev server, a queue worker, a file watcher. Warren runs it in a Windows job
object, so `when_leaving = "stop"` ends it and everything it started. Its
output goes to `~/.config/warren/logs`. With `on`, it runs on that computer
over SSH and ends when Warren ends the connection.

```toml
[[actions]]
kind = "service"
run = "npm run dev"
dir = "~/src/my-app"
when_leaving = "stop"
```

### Tunnels

A `tunnel` action switches on a tunnel of [Burrow SSH](https://apps.microsoft.com/detail/9P9TM0FBQH6N)
by its name. The editor lists Burrow's tunnels from its `tunnels.toml`, or
links to Burrow when it is not installed. Warren starts Burrow without its
window if it isn't running, and with `when_leaving = "stop"` switches the
tunnel off again.

## Hotkey

Press **Ctrl+Alt+W** anywhere to open Warren at the mouse pointer. Pick
another key in Settings, or in `~/.config/warren/settings.toml`:

```toml
hotkey = "Win+Shift+Space"   # or "" to turn it off
```

If another app already owns the keys, Warren says so.

A project can have its own hotkey that switches straight to it. Set it in
the project editor, or in the project file:

```toml
name = "My App"
hotkey = "Ctrl+Alt+1"
```

## Home

On a project's desktop, the flyout offers **Home**: back to your own
desktop, the one you last used outside every project. Projects stay open.
Warren never takes a project's desktop for home; if yours was closed, it
picks the first desktop no project has.

## Main window and Settings

**Open Warren** in the tray menu or the flyout (or starting Warren again)
opens the main window: every project, open ones first, the chosen one
with what it opened, and the project editor. Settings holds the hotkey,
starting with Windows, favorite programs, connecting an AI assistant,
Burrow SSH and the projects folder.

## Time

Warren keeps track of where your time goes. A project's time counts while
its desktop is in front, and each app in it gets its own time while it has
the focus. Time on a desktop of no project counts as "No project", so you
see how much of the day went into projects.

- After 5 minutes without a key press or mouse move (change it in
  Settings), the idle stretch is taken back. Not while an app uses the
  microphone or camera (a call or a meeting), or for apps you list as
  counting without input (a video player, say).
- A locked screen or a sleeping PC counts as nothing.
- Apps you list as never tracked count nowhere.
- Pause it from the tray menu (**Track time**) or in Settings.

**Time** in the main window shows a week per project and app; the flyout
(the hotkey) shows today. It stays on
your PC, in `~/.config/warren/time/YYYY-MM.jsonl`: one line per stretch with
the project, the app's name and the times (UTC). No window titles. A
stretch in progress is written down every minute, so a crash loses at most
a minute.

## Let AI set up projects

Warren serves MCP, so Claude or Codex can create and edit projects for you
with the same checks as the editor. In the app: **Add project → Let AI set it
up…**, then **Add Warren** next to your assistant. Or by hand:

```sh
claude mcp add --scope user warren -- "C:\path\to\warren-app.exe" --mcp
codex mcp add warren -- "C:\path\to\warren-app.exe" --mcp
```

The `warren` command line serves the same with `warren mcp`.

Besides tools, the server offers commands (MCP prompts): `create-workspace`,
`edit-workspace`, `start-workspace`, `stop-workspace` and `workspaces`. Claude
Code lists them as `/mcp__warren__start-workspace` etc.; Claude Desktop lists
them too.

## Build and install

Warren ships as one MSIX package: the tray app and the Command Palette
extension.

```powershell
# All need the Windows SDK.
# Try it: registers the package for you (needs Developer Mode, unsigned).
.\packaging\build.ps1 -Install

# For the Microsoft Store: makes target\msix\Warren_<version>_x64.msix.
.\packaging\build.ps1

# For testers outside the Store: the same, signed with a test certificate.
.\packaging\build.ps1 -Sign
```

`cargo run -p warren-app` runs it without a package. Start with Windows then
uses the Run key instead of the package's startup task.

## Try the planner

```sh
cargo run -p warren-cli -- --projects examples/projects validate
cargo run -p warren-cli -- --projects examples/projects switch my-app --dry-run --world examples/world-port-taken.json
```

The second command shows what a switch would do when another program holds
port 5432: the containers are skipped, nothing is stopped, and the rest of the
project opens.

## Layout

| crate | what |
|---|---|
| `warren-core` | project model, config, state, switch planner. No OS calls. |
| `warren-cli` | the `warren` command |
| `warren-spike` | throwaway check that virtual desktops work on your Windows build (`cargo run -p warren-spike`) |

## License

MIT
