//! Text parsing that does not need Windows, so it is tested everywhere:
//! command output from other computers, registry values, paths.

use std::collections::BTreeMap;

/// One listening TCP port, as read from `lsof`, `ss` or `docker ps`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteListener {
    pub port: u16,
    pub pid: u32,
    pub process_name: String,
    pub compose_project: Option<String>,
}

/// Section markers in the output of [`remote_snapshot_script`].
const DOCKER_MARK: &str = "--warren-docker--";
const LISTEN_MARK: &str = "--warren-listen--";

/// Extra places where `docker` lives on macOS and Linux, because a
/// non-interactive SSH session often has a minimal `PATH`.
pub const REMOTE_PATH_PREFIX: &str =
    "export PATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin:$HOME/.orbstack/bin:/snap/bin\";";

/// Shell script that lists published Docker ports and listening TCP ports.
pub fn remote_snapshot_script() -> String {
    format!(
        "{REMOTE_PATH_PREFIX} echo '{DOCKER_MARK}'; \
         docker ps --format '{{{{.Label \"com.docker.compose.project\"}}}}|{{{{.Ports}}}}' 2>/dev/null; \
         echo '{LISTEN_MARK}'; \
         lsof -nP -iTCP -sTCP:LISTEN 2>/dev/null || ss -ltnpH 2>/dev/null; true"
    )
}

/// Parses the output of [`remote_snapshot_script`]. Docker-published ports
/// win over the plain listener on the same port, because they say which
/// Compose project owns it.
pub fn parse_remote_snapshot(output: &str) -> BTreeMap<u16, RemoteListener> {
    let mut docker = Vec::new();
    let mut listen = Vec::new();
    let mut section = None;
    for line in output.lines() {
        let line = line.trim();
        match line {
            DOCKER_MARK => section = Some(&mut docker),
            LISTEN_MARK => section = Some(&mut listen),
            "" => {}
            _ => {
                if let Some(lines) = section.as_mut() {
                    lines.push(line);
                }
            }
        }
    }

    let mut ports = BTreeMap::new();
    for line in listen {
        if let Some(listener) = parse_lsof_line(line).or_else(|| parse_ss_line(line)) {
            ports.entry(listener.port).or_insert(listener);
        }
    }
    for (project, port) in docker.iter().flat_map(|line| parse_docker_ps_line(line)) {
        let entry = ports.entry(port).or_insert_with(|| RemoteListener {
            port,
            pid: 0,
            process_name: "docker".into(),
            compose_project: None,
        });
        entry.compose_project = project;
    }
    ports
}

/// `<compose project>|<ports>` from `docker ps`, into (project, host port) pairs.
/// Ports look like `0.0.0.0:5432->5432/tcp, :::5432->5432/tcp, 6379/tcp`.
pub fn parse_docker_ps_line(line: &str) -> Vec<(Option<String>, u16)> {
    let (project, ports) = line.split_once('|').unwrap_or(("", line));
    let project = (!project.trim().is_empty()).then(|| project.trim().to_owned());
    let mut seen = Vec::new();
    for mapping in ports.split(',') {
        let Some((host, _container)) = mapping.trim().split_once("->") else {
            continue;
        };
        let Some(port) = host.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()) else {
            continue;
        };
        if !seen.contains(&port) {
            seen.push(port);
        }
    }
    seen.into_iter()
        .map(|port| (project.clone(), port))
        .collect()
}

/// `postgres 812 user 7u IPv4 0x1 0t0 TCP *:5432 (LISTEN)`
pub fn parse_lsof_line(line: &str) -> Option<RemoteListener> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 4 || fields.last() != Some(&"(LISTEN)") || fields[0] == "COMMAND" {
        return None;
    }
    let name = fields[fields.len() - 2];
    let port = name.rsplit(':').next()?.parse().ok()?;
    Some(RemoteListener {
        port,
        pid: fields[1].parse().ok()?,
        process_name: fields[0].to_owned(),
        compose_project: None,
    })
}

/// `LISTEN 0 244 0.0.0.0:5432 0.0.0.0:* users:(("postgres",pid=812,fd=7))`
pub fn parse_ss_line(line: &str) -> Option<RemoteListener> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.first() != Some(&"LISTEN") || fields.len() < 4 {
        return None;
    }
    let port = fields[3].rsplit(':').next()?.parse().ok()?;
    let users = fields.iter().find(|f| f.starts_with("users:"));
    let process_name = users
        .and_then(|u| u.split('"').nth(1))
        .unwrap_or("unknown")
        .to_owned();
    let pid = users
        .and_then(|u| u.split("pid=").nth(1))
        .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    Some(RemoteListener {
        port,
        pid,
        process_name,
        compose_project: None,
    })
}

/// The project name Docker Compose derives from a folder: its last path
/// component, lowercased, keeping only `a-z`, `0-9`, `_` and `-`.
pub fn compose_project_name(dir: &str) -> String {
    let last = dir
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(dir);
    last.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

/// `export` for a project's variables, to put before a command run by a
/// POSIX shell on another computer: `export A='1' B='it'\''s';`. Empty when
/// there are none. Names were checked when the project was read.
pub fn export_env<'a>(env: impl IntoIterator<Item = (&'a String, &'a String)>) -> String {
    let parts: Vec<String> = env
        .into_iter()
        .map(|(name, value)| format!("{name}='{}'", value.replace('\'', "'\\''")))
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("export {};", parts.join(" "))
    }
}

/// A folder for a POSIX shell, in double quotes, with a leading `~` turned
/// into `$HOME` so it still expands.
pub fn shell_dir(dir: &str) -> String {
    let (prefix, rest) = match dir.strip_prefix("~/") {
        Some(rest) => ("$HOME/", rest),
        None if dir == "~" => ("$HOME", ""),
        None => ("", dir),
    };
    let escaped: String = rest
        .chars()
        .flat_map(|c| match c {
            '"' | '$' | '`' | '\\' => vec!['\\', c],
            _ => vec![c],
        })
        .collect();
    format!("\"{prefix}{escaped}\"")
}

/// The program in a registry `shell\open\command` value:
/// `"C:\Program Files\App\app.exe" --single-argument %1` -> the quoted path.
pub fn command_program(command: &str) -> Option<String> {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        return rest.split('"').next().map(str::to_owned);
    }
    command.split_whitespace().next().map(str::to_owned)
}

/// Arguments that open `url` in a new window of the given browser executable.
pub fn new_window_args(browser_exe: &str, url: &str) -> Vec<String> {
    let name = file_name(browser_exe).to_ascii_lowercase();
    let gecko = [
        "firefox.exe",
        "zen.exe",
        "librewolf.exe",
        "waterfox.exe",
        "floorp.exe",
    ];
    if gecko.contains(&name.as_str()) {
        vec!["-new-window".into(), url.into()]
    } else {
        vec!["--new-window".into(), url.into()]
    }
}

/// The last component of a Windows or POSIX path.
pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// The executable name a program setting most likely runs as:
/// `notepad` -> `notepad.exe`, `C:\Apps\x.exe` -> `x.exe`.
pub fn exe_name(program: &str) -> String {
    let name = file_name(program).to_ascii_lowercase();
    if name.ends_with(".exe") {
        name
    } else {
        format!("{name}.exe")
    }
}

/// The executable that owns the windows of `exe`. Some programs are
/// launchers: `wt.exe` hands the request to `WindowsTerminal.exe`, which may
/// already be running and opens the new window in that process.
pub fn window_exe(exe: &str) -> &str {
    match exe {
        "wt.exe" => "windowsterminal.exe",
        other => other,
    }
}

/// Tiling window managers that move windows on their own and can undo what
/// Warren arranges, by executable name.
pub const TILING_WINDOW_MANAGERS: [(&str, &str); 3] = [
    ("glazewm.exe", "GlazeWM"),
    ("komorebi.exe", "komorebi"),
    ("workspacer.exe", "workspacer"),
];

/// A warning for the first tiling window manager among running programs.
pub fn window_manager_warning<'a>(running: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let running: Vec<&str> = running.into_iter().collect();
    TILING_WINDOW_MANAGERS
        .iter()
        .find(|(exe, _)| running.contains(exe))
        .map(|(_, name)| {
            format!("{name} is running. It arranges windows itself and may move them off the project's desktop.")
        })
}

/// Parts of Windows itself: their windows are not apps to add to a project.
const SHELL_PROGRAMS: &[&str] = &[
    "explorer.exe",
    "applicationframehost.exe",
    "systemsettings.exe",
    "textinputhost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "lockapp.exe",
];

/// Store apps whose executable can't be started directly, but which have a
/// command that starts them.
const STORE_ALIASES: &[(&str, &str)] = &[
    ("windowsterminal.exe", "wt.exe"),
    ("notepad.exe", "notepad.exe"),
];

/// How an app action names a Store app: by its app ID, which Windows
/// starts without a path, e.g. `shell:AppsFolder\Claude_abc123!Claude`.
pub const STORE_APP_PREFIX: &str = "shell:AppsFolder\\";

/// The app ID in a program setting that names a Store app.
pub fn store_app_id(program: &str) -> Option<&str> {
    let program = program.trim();
    let head = program.get(..STORE_APP_PREFIX.len())?;
    head.eq_ignore_ascii_case(STORE_APP_PREFIX)
        .then(|| &program[STORE_APP_PREFIX.len()..])
        .filter(|id| !id.is_empty())
}

/// A readable name from a Store app ID, for when Windows has no better
/// one: `Microsoft.WindowsCalculator_8wekyb3d8bbwe!App` -> `WindowsCalculator`.
pub fn store_app_name(id: &str) -> String {
    let package = id.split(['_', '!']).next().unwrap_or(id);
    package.rsplit('.').next().unwrap_or(package).to_owned()
}

/// The folder an Explorer window shows, from its `file:` address, e.g.
/// `file:///C:/My%20Projects` -> `C:\My Projects`. Places that are not
/// folders on disk (This PC, Home, Recycle Bin) have no such address.
pub fn folder_from_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file:")?;
    let path = match rest.strip_prefix("///") {
        Some(local) => local.to_owned(),
        // A network share: file://server/share
        None => format!("//{}", rest.strip_prefix("//")?),
    };
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                decoded.push(byte);
                i += 3;
            }
            (byte, _) => {
                decoded.push(byte);
                i += 1;
            }
        }
    }
    let path = String::from_utf8(decoded).ok()?.replace('/', "\\");
    (!path.is_empty()).then_some(path)
}

/// What to put in an app action to start the program running at `path`, or
/// `None` when it can't be started that way (parts of Windows). Store apps
/// are started by their app ID, when the process has one.
pub fn program_to_add(path: &str, app_id: Option<&str>) -> Option<String> {
    let lower = path.to_ascii_lowercase().replace('/', "\\");
    let exe = file_name(&lower);
    if SHELL_PROGRAMS.contains(&exe) || lower.contains("\\windows\\systemapps\\") {
        return None;
    }
    if lower.contains("\\windowsapps\\") {
        return STORE_ALIASES
            .iter()
            .find(|(store, _)| *store == exe)
            .map(|(_, alias)| (*alias).to_owned())
            .or_else(|| app_id.map(|id| format!("{STORE_APP_PREFIX}{id}")));
    }
    Some(path.to_owned())
}

/// Last lines of a command's error output, for error messages.
/// How a running action is doing, from a health check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    /// Everything is up.
    Up,
    /// Still coming up, e.g. "db starting".
    Starting(String),
    /// Something is down, e.g. "db exited (1)".
    Down(String),
}

/// `docker compose ps` output in the format of [`COMPOSE_PS`].
pub const COMPOSE_PS: &str =
    "docker compose ps --all --format \"{{.Service}}|{{.State}}|{{.Health}}|{{.ExitCode}}\"";

/// Health of a Compose project from the output of [`COMPOSE_PS`]. A
/// container that ended with exit code 0 did its job (a migration, say).
pub fn compose_health(ps: &str) -> Health {
    let mut starting = Vec::new();
    let mut down = Vec::new();
    let mut any = false;
    for line in ps.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut parts = line.split('|');
        let (Some(service), Some(state)) = (parts.next(), parts.next()) else {
            continue;
        };
        any = true;
        let health = parts.next().unwrap_or("");
        let exit: i32 = parts
            .next()
            .and_then(|c| c.trim().parse().ok())
            .unwrap_or(0);
        match (state, health) {
            ("exited" | "dead", _) if exit != 0 => down.push(format!("{service} exited ({exit})")),
            ("exited" | "dead", _) => {}
            ("restarting", _) => down.push(format!("{service} keeps restarting")),
            (_, "unhealthy") => down.push(format!("{service} unhealthy")),
            ("created", _) | (_, "starting") => starting.push(format!("{service} starting")),
            ("paused", _) => down.push(format!("{service} paused")),
            _ => {}
        }
    }
    if !any {
        Health::Down("no containers".to_owned())
    } else if !down.is_empty() {
        Health::Down(down.join(", "))
    } else if !starting.is_empty() {
        Health::Starting(starting.join(", "))
    } else {
        Health::Up
    }
}

/// What `HOST_CHECK` should print first, so a login banner cannot fake it.
pub const HOST_MARK: &str = "--warren-host--";

/// A quick look at another computer: can Warren reach it, and is Docker
/// there?
pub fn host_check_script() -> String {
    format!(
        "echo '{HOST_MARK}'; docker version --format \"{{{{.Server.Version}}}}\" 2>/dev/null || echo no-docker"
    )
}

/// Words for the output of [`host_check_script`], e.g.
/// "Connected · Docker 27.3.1".
pub fn host_check_words(stdout: &str) -> Result<String, String> {
    let mut lines = stdout
        .lines()
        .map(str::trim)
        .skip_while(|l| *l != HOST_MARK);
    if lines.next().is_none() {
        return Err("it answered, but not as expected".to_owned());
    }
    match lines.find(|l| !l.is_empty()) {
        Some("no-docker") | None => Ok("Connected · no Docker there".to_owned()),
        Some(version) => Ok(format!("Connected · Docker {version}")),
    }
}

/// Health from the HTTP status code curl printed for `url`.
pub fn http_health(url: &str, code: &str) -> Health {
    match code.parse::<u16>() {
        Ok(200..=399) => Health::Up,
        Ok(0) | Err(_) => Health::Down(format!("{url} does not answer")),
        Ok(code) => Health::Down(format!("{url} answers {code}")),
    }
}

/// The first service named in a `Down` reason, to show its logs.
pub fn failing_service(reason: &str) -> Option<&str> {
    reason
        .split(", ")
        .next()
        .and_then(|first| first.split(' ').next())
        .filter(|s| !s.is_empty() && *s != "no")
}

/// A file name for a service's log: the folder's last part and the
/// command, in lowercase letters, digits and dashes, e.g.
/// `my-app-npm-run-dev`.
pub fn log_name(run: &str, dir: Option<&str>) -> String {
    let folder = dir
        .map(|d| d.trim_end_matches(['/', '\\']))
        .and_then(|d| d.rsplit(['/', '\\']).next())
        .unwrap_or("");
    let mut name = String::new();
    for c in format!("{folder} {run}").chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c.to_ascii_lowercase());
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name: String = name.trim_end_matches('-').chars().take(60).collect();
    if name.is_empty() {
        "service".to_owned()
    } else {
        name
    }
}

pub fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join(" | ")
}

#[cfg(test)]
mod wm_tests {
    use super::*;

    #[test]
    fn compose_health_reads_ps() {
        assert_eq!(
            compose_health("web|running||0\ndb|running|healthy|0\n"),
            Health::Up
        );
        assert_eq!(
            compose_health("web|running||0\ndb|running|starting|0\n"),
            Health::Starting("db starting".into())
        );
        assert_eq!(
            compose_health("migrate|exited||0\ndb|exited||1\nweb|restarting||0\n"),
            Health::Down("db exited (1), web keeps restarting".into())
        );
        assert_eq!(
            compose_health("db|running|unhealthy|0"),
            Health::Down("db unhealthy".into())
        );
        assert_eq!(compose_health(""), Health::Down("no containers".into()));
        assert_eq!(failing_service("db exited (1), web x"), Some("db"));
        assert_eq!(failing_service("no containers"), None);
        assert_eq!(http_health("u", "204"), Health::Up);
        assert_eq!(
            http_health("u", "500"),
            Health::Down("u answers 500".into())
        );
        assert_eq!(
            http_health("u", "000"),
            Health::Down("u does not answer".into())
        );
    }

    #[test]
    fn host_checks_read_their_mark() {
        assert_eq!(
            host_check_words("Welcome!\n--warren-host--\n27.3.1\n"),
            Ok("Connected · Docker 27.3.1".into())
        );
        assert_eq!(
            host_check_words("--warren-host--\nno-docker\n"),
            Ok("Connected · no Docker there".into())
        );
        assert!(host_check_words("hello").is_err());
        assert!(host_check_script().contains("{{.Server.Version}}"));
    }

    #[test]
    fn log_names_are_plain() {
        assert_eq!(
            log_name("npm run dev", Some("~/src/my-app/")),
            "my-app-npm-run-dev"
        );
        assert_eq!(
            log_name("php artisan queue:work", Some("C:\\src\\shop")),
            "shop-php-artisan-queue-work"
        );
        assert_eq!(log_name("&&", None), "service");
    }

    #[test]
    fn warns_about_a_running_tiling_window_manager() {
        assert!(window_manager_warning(["explorer.exe", "msedge.exe"]).is_none());
        let warning = window_manager_warning(["explorer.exe", "glazewm.exe"]).unwrap_or_default();
        assert!(warning.starts_with("GlazeWM is running"), "{warning}");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_programs_that_start_can_be_added() {
        use super::program_to_add;
        let zed = r"C:\Users\me\AppData\Local\Programs\Zed\Zed.exe";
        assert_eq!(program_to_add(zed, None).as_deref(), Some(zed));
        assert_eq!(program_to_add(r"C:\Windows\explorer.exe", None), None);
        assert_eq!(
            program_to_add(r"C:\Windows\SystemApps\Shell\Thing.exe", None),
            None
        );
        assert_eq!(
            program_to_add(
                r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.0_x64\WindowsTerminal.exe",
                Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
            )
            .as_deref(),
            Some("wt.exe")
        );
        let store = r"C:\Program Files\WindowsApps\Some.App_1.0\App.exe";
        assert_eq!(program_to_add(store, None), None);
        assert_eq!(
            program_to_add(store, Some("Some.App_abc!App")).as_deref(),
            Some(r"shell:AppsFolder\Some.App_abc!App")
        );
    }

    #[test]
    fn store_apps_are_named_by_their_app_id() {
        use super::{store_app_id, store_app_name};
        assert_eq!(
            store_app_id(r"shell:appsfolder\Claude_abc!Claude"),
            Some("Claude_abc!Claude")
        );
        assert_eq!(store_app_id(r"shell:AppsFolder\"), None);
        assert_eq!(store_app_id(r"C:\Apps\x.exe"), None);
        assert_eq!(store_app_name("Claude_abc!Claude"), "Claude");
        assert_eq!(
            store_app_name("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
            "WindowsCalculator"
        );
    }

    #[test]
    fn env_is_exported_with_quotes() {
        use super::export_env;
        let env: std::collections::BTreeMap<String, String> = [
            ("A".to_owned(), "1".to_owned()),
            ("B".to_owned(), "it's $HOME".to_owned()),
        ]
        .into();
        assert_eq!(export_env(&env), r"export A='1' B='it'\''s $HOME';");
        assert_eq!(export_env(&std::collections::BTreeMap::new()), "");
    }

    #[test]
    fn explorer_addresses_become_folders() {
        use super::folder_from_url;
        assert_eq!(
            folder_from_url("file:///C:/My%20Projects/app").as_deref(),
            Some(r"C:\My Projects\app")
        );
        assert_eq!(
            folder_from_url("file://nas/share/docs").as_deref(),
            Some(r"\\nas\share\docs")
        );
        assert_eq!(
            folder_from_url("file:///C:/Caf%C3%A9").as_deref(),
            Some(r"C:\Café")
        );
        assert_eq!(folder_from_url(""), None);
        assert_eq!(
            folder_from_url("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
            None
        );
    }

    use super::*;

    #[test]
    fn docker_ps_ports() {
        assert_eq!(
            parse_docker_ps_line("my-app|0.0.0.0:5432->5432/tcp, :::5432->5432/tcp, 6379/tcp"),
            vec![(Some("my-app".into()), 5432)]
        );
        assert_eq!(
            parse_docker_ps_line("|127.0.0.1:8080->80/tcp"),
            vec![(None, 8080)]
        );
        assert!(parse_docker_ps_line("my-app|").is_empty());
    }

    #[test]
    fn lsof_and_ss_lines() {
        let l = parse_lsof_line("postgres  812 me  7u  IPv4 0x1  0t0  TCP *:5432 (LISTEN)")
            .expect("parsed");
        assert_eq!(
            (l.port, l.pid, l.process_name.as_str()),
            (5432, 812, "postgres")
        );
        assert!(parse_lsof_line("COMMAND PID USER FD TYPE DEVICE SIZE/OFF NODE NAME").is_none());

        let s = parse_ss_line(
            r#"LISTEN 0 244 0.0.0.0:5432 0.0.0.0:* users:(("postgres",pid=812,fd=7))"#,
        )
        .expect("parsed");
        assert_eq!(
            (s.port, s.pid, s.process_name.as_str()),
            (5432, 812, "postgres")
        );
        let v6 = parse_ss_line("LISTEN 0 4096 [::]:22 [::]:*").expect("parsed");
        assert_eq!((v6.port, v6.pid), (22, 0));
    }

    #[test]
    fn remote_snapshot_prefers_docker_owner() {
        let output = "--warren-docker--\nmy-app|0.0.0.0:5432->5432/tcp\n--warren-listen--\n\
                      COMMAND PID USER FD TYPE DEVICE SIZE/OFF NODE NAME\n\
                      com.docke 501 me 7u IPv6 0x1 0t0 TCP *:5432 (LISTEN)\n\
                      sshd 99 root 3u IPv4 0x2 0t0 TCP *:22 (LISTEN)\n";
        let ports = parse_remote_snapshot(output);
        assert_eq!(ports[&5432].compose_project.as_deref(), Some("my-app"));
        assert_eq!(ports[&5432].pid, 501);
        assert_eq!(ports[&22].process_name, "sshd");
    }

    #[test]
    fn compose_names_and_shell_dirs() {
        assert_eq!(compose_project_name("~/src/My_App.v2/"), "my_appv2");
        assert_eq!(compose_project_name(r"C:\src\my-app"), "my-app");
        assert_eq!(shell_dir("~/src/my app"), "\"$HOME/src/my app\"");
        assert_eq!(shell_dir("/srv/$x"), "\"/srv/\\$x\"");
    }

    #[test]
    fn registry_commands_and_browsers() {
        let cmd = r#""C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe" --single-argument %1"#;
        let exe = command_program(cmd).expect("program");
        assert_eq!(file_name(&exe), "msedge.exe");
        assert_eq!(
            new_window_args(&exe, "https://a.example")[0],
            "--new-window"
        );
        assert_eq!(
            new_window_args(r"C:\Zen\zen.exe", "https://a.example")[0],
            "-new-window"
        );
        assert_eq!(exe_name("notepad"), "notepad.exe");
        assert_eq!(exe_name(r"C:\Apps\Zed.exe"), "zed.exe");
        assert_eq!(window_exe("wt.exe"), "windowsterminal.exe");
        assert_eq!(window_exe("zed.exe"), "zed.exe");
    }

    #[test]
    fn script_has_markers() {
        let script = remote_snapshot_script();
        assert!(script.contains(DOCKER_MARK) && script.contains(LISTEN_MARK));
        assert!(script.contains(r#"{{.Label "com.docker.compose.project"}}|{{.Ports}}"#));
    }
}
