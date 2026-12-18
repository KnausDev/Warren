//! Project config files: one TOML file per project.
//!
//! Parsing happens in two steps. [`RawProject`] mirrors the file exactly and
//! is lenient about which fields are present. [`RawProject::resolve`] turns it
//! into a [`Project`], applying defaults and rejecting combinations that make
//! no sense (a website on another computer, `when_leaving = "remove"` on an
//! app, ...). Code after this module only ever sees a valid [`Project`].
//!
//! ```toml
//! name = "My App"
//! initials = "MA"
//! color = "#c2410c"
//!
//! [[actions]]
//! kind = "compose"
//! dir = "~/src/my-app"
//! on = "devbox"
//! ports = [5432, 8000]
//! when_leaving = "stop"
//!
//! [[actions]]
//! kind = "website"
//! url = "https://my-app.example.dev"
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::{
    Action, ActionIndex, ActionKind, Host, InvalidId, Project, ProjectId, Shutdown, WhenLeaving,
};

/// Errors in a project config file.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Not a `#[source]`: the message already says it all, and error
    /// chains would print it twice.
    #[error("cannot read project config: {0}")]
    Parse(toml::de::Error),
    #[error(transparent)]
    InvalidId(#[from] InvalidId),
    #[error("project name must not be empty")]
    EmptyName,
    #[error("color `{0}` must look like #rrggbb")]
    InvalidColor(String),
    #[error("hotkey: {0}")]
    InvalidHotkey(String),
    #[error("env: `{0}` is not a variable name (letters, digits and _, not starting with a digit)")]
    InvalidEnvName(String),
    #[error("action {index}: {problem}")]
    Action {
        index: ActionIndex,
        problem: ActionProblem,
    },
}

impl From<toml::de::Error> for ConfigError {
    fn from(error: toml::de::Error) -> Self {
        Self::Parse(error)
    }
}

/// What is wrong with one action.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ActionProblem {
    #[error("kind `{kind}` needs `{field}`")]
    MissingField {
        kind: &'static str,
        field: &'static str,
    },
    #[error("field `{field}` does not apply to kind `{kind}`")]
    UnexpectedField {
        kind: &'static str,
        field: &'static str,
    },
    #[error("`{0}` cannot run on another computer, remove `on`")]
    RemoteNotSupported(&'static str),
    #[error("`when_leaving = \"{choice:?}\"` does not apply to `{kind}`, use one of {allowed:?}")]
    WhenLeavingNotAllowed {
        kind: &'static str,
        choice: WhenLeaving,
        allowed: &'static [WhenLeaving],
    },
    #[error("port 0 is not a valid port")]
    PortZero,
    #[error("a web address must start with http:// or https://")]
    InvalidUrl,
    #[error("`on` must name a host from ~/.ssh/config, it is empty")]
    EmptyHost,
}

/// A project config file exactly as written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RawProject {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initials: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Shown instead of the initials: a `.png` or `.ico` file, or a
    /// program whose icon to use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_desktop: Option<bool>,
    /// Goes straight to the project from any app, e.g. "Ctrl+Alt+1".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
    /// Environment variables for everything the project starts.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub actions: Vec<RawAction>,
}

/// The kinds of action a config can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RawKind {
    App,
    Website,
    SteamGame,
    Open,
    Tunnel,
    Compose,
    Command,
    Service,
}

impl RawKind {
    pub const ALL: [Self; 8] = [
        Self::App,
        Self::Website,
        Self::SteamGame,
        Self::Open,
        Self::Tunnel,
        Self::Compose,
        Self::Command,
        Self::Service,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Website => "website",
            Self::SteamGame => "steam_game",
            Self::Open => "open",
            Self::Tunnel => "tunnel",
            Self::Compose => "compose",
            Self::Command => "command",
            Self::Service => "service",
        }
    }
}

/// One `[[actions]]` entry exactly as written.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RawAction {
    pub kind: RawKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tunnel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when_leaving: Option<WhenLeaving>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shutdown: Option<Shutdown>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_command: Option<String>,
    /// A web address that answers when the action is up, e.g.
    /// `http://localhost:8000/up`. Only `compose` and `service`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health_url: Option<String>,
}

impl RawAction {
    /// An action of `kind` with nothing filled in.
    pub fn empty(kind: RawKind) -> Self {
        Self {
            kind,
            program: None,
            args: Vec::new(),
            url: None,
            app_id: None,
            path: None,
            tunnel: None,
            dir: None,
            run: None,
            on: None,
            when_leaving: None,
            shutdown: None,
            ports: Vec::new(),
            start_command: None,
            stop_command: None,
            health_url: None,
        }
    }

    /// The config entry for a valid action. Defaults are left out, so the
    /// file stays as short as one written by hand.
    pub fn from_action(action: &Action) -> Self {
        let mut raw = match &action.kind {
            ActionKind::App { program, args } => Self {
                program: Some(program.clone()),
                args: args.clone(),
                ..Self::empty(RawKind::App)
            },
            ActionKind::Website { url } => Self {
                url: Some(url.clone()),
                ..Self::empty(RawKind::Website)
            },
            ActionKind::SteamGame { app_id } => Self {
                app_id: Some(*app_id),
                ..Self::empty(RawKind::SteamGame)
            },
            ActionKind::Open { path } => Self {
                path: Some(path.clone()),
                ..Self::empty(RawKind::Open)
            },
            ActionKind::Tunnel { name } => Self {
                tunnel: Some(name.clone()),
                ..Self::empty(RawKind::Tunnel)
            },
            ActionKind::Compose { dir } => Self {
                dir: Some(dir.clone()),
                ..Self::empty(RawKind::Compose)
            },
            ActionKind::Command { run } => Self {
                run: Some(run.clone()),
                ..Self::empty(RawKind::Command)
            },
            ActionKind::Service { run, dir } => Self {
                run: Some(run.clone()),
                dir: dir.clone(),
                ..Self::empty(RawKind::Service)
            },
        };
        raw.on = match &action.host {
            Host::Local => None,
            Host::Ssh(alias) => Some(alias.clone()),
        };
        raw.when_leaving =
            (action.when_leaving != WhenLeaving::Keep).then_some(action.when_leaving);
        raw.shutdown = (action.shutdown != Shutdown::Graceful).then_some(action.shutdown);
        raw.ports = action.ports.clone();
        raw.start_command = action.start_command.clone();
        raw.stop_command = action.stop_command.clone();
        raw.health_url = action.health_url.clone();
        raw
    }
}

impl RawProject {
    /// The config file for a valid project. Name, initials and colour are
    /// always written, so the file says what the user sees.
    pub fn from_project(project: &Project) -> Self {
        Self {
            name: project.name.clone(),
            initials: Some(project.initials.clone()),
            color: Some(project.color.clone()),
            icon: project.icon.clone(),
            own_desktop: (!project.own_desktop).then_some(false),
            hotkey: project.hotkey.clone(),
            env: project.env.clone(),
            actions: project.actions.iter().map(RawAction::from_action).collect(),
        }
    }

    /// The file as TOML text.
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string(self)
    }
}

/// Accented Latin letters as plain ASCII, for ids.
fn plain_letters(c: char) -> Option<&'static str> {
    Some(match c {
        'á' | 'ä' | 'à' | 'â' | 'ã' | 'å' | 'ą' => "a",
        'č' | 'ç' | 'ć' => "c",
        'ď' => "d",
        'é' | 'ě' | 'ë' | 'è' | 'ê' | 'ę' => "e",
        'í' | 'ì' | 'î' | 'ï' => "i",
        'ĺ' | 'ľ' | 'ł' => "l",
        'ň' | 'ñ' | 'ń' => "n",
        'ó' | 'ô' | 'ö' | 'ò' | 'õ' | 'ő' => "o",
        'ŕ' | 'ř' => "r",
        'š' | 'ś' => "s",
        'ť' => "t",
        'ú' | 'ů' | 'ü' | 'ù' | 'û' | 'ű' => "u",
        'ý' | 'ÿ' => "y",
        'ž' | 'ź' | 'ż' => "z",
        'ß' => "ss",
        _ => return None,
    })
}

/// A project id made from a name, `My App!` -> `my-app`, that is not taken.
pub fn new_id(name: &str, taken: impl Fn(&str) -> bool) -> ProjectId {
    let mut base = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if let Some(plain) = plain_letters(c) {
            base.push_str(plain);
        } else if c.is_ascii_alphanumeric() {
            base.push(c);
        } else if !base.ends_with('-') && !base.is_empty() {
            base.push('-');
        }
    }
    let base = base.trim_end_matches('-');
    let base = if base.is_empty() { "project" } else { base };
    let mut candidate = base.to_owned();
    let mut n = 2;
    while taken(&candidate) {
        candidate = format!("{base}-{n}");
        n += 1;
    }
    // Only lowercase ASCII letters, digits and `-` are pushed above.
    ProjectId::new(candidate).unwrap_or_else(|_| unreachable!("slug is a valid id"))
}

/// Parses and validates one project file. `id` usually comes from the file name.
pub fn parse_project(id: &str, text: &str) -> Result<Project, ConfigError> {
    let raw: RawProject = toml::from_str(text)?;
    raw.resolve(ProjectId::new(id)?)
}

impl RawProject {
    /// Applies defaults and validates the project.
    pub fn resolve(self, id: ProjectId) -> Result<Project, ConfigError> {
        let name = self.name.trim().to_owned();
        if name.is_empty() {
            return Err(ConfigError::EmptyName);
        }

        let color = self.color.unwrap_or_else(|| default_color(&id).to_owned());
        if !is_hex_color(&color) {
            return Err(ConfigError::InvalidColor(color));
        }

        let initials = self.initials.unwrap_or_else(|| initials_from(&name));

        if let Some(bad) = self.env.keys().find(|name| !is_env_name(name)) {
            return Err(ConfigError::InvalidEnvName(bad.clone()));
        }
        let env = self.env;
        let actions = self
            .actions
            .into_iter()
            .enumerate()
            .map(|(i, raw)| {
                raw.resolve()
                    .map(|action| Action {
                        env: env.clone(),
                        ..action
                    })
                    .map_err(|problem| ConfigError::Action {
                        index: ActionIndex(i),
                        problem,
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;

        let hotkey = self
            .hotkey
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());
        if let Some(text) = &hotkey {
            crate::hotkey::Hotkey::parse(text).map_err(ConfigError::InvalidHotkey)?;
        }

        Ok(Project {
            id,
            name,
            initials,
            color,
            icon: self
                .icon
                .map(|icon| icon.trim().to_owned())
                .filter(|icon| !icon.is_empty()),
            own_desktop: self.own_desktop.unwrap_or(true),
            hotkey,
            env,
            actions,
        })
    }
}

impl RawAction {
    /// The kind-specific fields that are set, by name.
    fn present_fields(&self) -> impl Iterator<Item = &'static str> {
        [
            ("program", self.program.is_some()),
            ("args", !self.args.is_empty()),
            ("url", self.url.is_some()),
            ("app_id", self.app_id.is_some()),
            ("path", self.path.is_some()),
            ("tunnel", self.tunnel.is_some()),
            ("dir", self.dir.is_some()),
            ("run", self.run.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, set)| set.then_some(name))
    }

    fn resolve(self) -> Result<Action, ActionProblem> {
        let kind_name = self.kind.name();
        let allowed: &[&str] = match self.kind {
            RawKind::App => &["program", "args"],
            RawKind::Website => &["url"],
            RawKind::SteamGame => &["app_id"],
            RawKind::Open => &["path"],
            RawKind::Tunnel => &["tunnel"],
            RawKind::Compose => &["dir"],
            RawKind::Command => &["run"],
            RawKind::Service => &["run", "dir"],
        };
        // A field that belongs to another kind is a mistake, not something to ignore.
        if let Some(field) = self.present_fields().find(|f| !allowed.contains(f)) {
            return Err(ActionProblem::UnexpectedField {
                kind: kind_name,
                field,
            });
        }

        let missing = |field| ActionProblem::MissingField {
            kind: kind_name,
            field,
        };
        let kind = match self.kind {
            RawKind::App => ActionKind::App {
                program: self.program.ok_or_else(|| missing("program"))?,
                args: self.args,
            },
            RawKind::Website => {
                let url = self.url.ok_or_else(|| missing("url"))?;
                if !(url.starts_with("https://") || url.starts_with("http://")) {
                    return Err(ActionProblem::InvalidUrl);
                }
                ActionKind::Website { url }
            }
            RawKind::SteamGame => ActionKind::SteamGame {
                app_id: self.app_id.ok_or_else(|| missing("app_id"))?,
            },
            RawKind::Open => ActionKind::Open {
                path: self.path.ok_or_else(|| missing("path"))?,
            },
            RawKind::Tunnel => ActionKind::Tunnel {
                name: self.tunnel.ok_or_else(|| missing("tunnel"))?,
            },
            RawKind::Compose => ActionKind::Compose {
                dir: self.dir.ok_or_else(|| missing("dir"))?,
            },
            RawKind::Command => ActionKind::Command {
                run: self.run.ok_or_else(|| missing("run"))?,
            },
            RawKind::Service => ActionKind::Service {
                run: self.run.ok_or_else(|| missing("run"))?,
                dir: self.dir.filter(|dir| !dir.trim().is_empty()),
            },
        };

        let host = match self.on {
            None => Host::Local,
            Some(alias) if alias.trim().is_empty() => return Err(ActionProblem::EmptyHost),
            Some(_) if !kind.supports_remote_host() => {
                return Err(ActionProblem::RemoteNotSupported(kind_name));
            }
            Some(alias) => Host::Ssh(alias.trim().to_owned()),
        };

        let allowed = kind.allowed_when_leaving();
        let when_leaving = self.when_leaving.unwrap_or(WhenLeaving::Keep);
        if !allowed.contains(&when_leaving) {
            return Err(ActionProblem::WhenLeavingNotAllowed {
                kind: kind_name,
                choice: when_leaving,
                allowed,
            });
        }

        if self.ports.contains(&0) {
            return Err(ActionProblem::PortZero);
        }
        let health_url = self.health_url.filter(|u| !u.trim().is_empty());
        if let Some(url) = &health_url {
            if !matches!(
                kind,
                ActionKind::Compose { .. } | ActionKind::Service { .. }
            ) {
                return Err(ActionProblem::UnexpectedField {
                    kind: kind_name,
                    field: "health_url",
                });
            }
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(ActionProblem::InvalidUrl);
            }
        }

        Ok(Action {
            kind,
            when_leaving,
            host,
            shutdown: self.shutdown.unwrap_or(Shutdown::Graceful),
            ports: self.ports,
            start_command: self.start_command,
            stop_command: self.stop_command,
            health_url,
            env: BTreeMap::new(),
        })
    }
}

/// A name a shell takes as a variable: `DATABASE_URL`, `_x`, not `1A` or
/// `A-B`.
fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// Up to two letters: first letters of the first two words, else the first two letters.
pub fn initials_from(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let initials: String = if words.len() >= 2 {
        words
            .iter()
            .take(2)
            .filter_map(|w| w.chars().next())
            .collect()
    } else {
        name.chars()
            .filter(|c| c.is_alphanumeric())
            .take(2)
            .collect()
    };
    initials.to_uppercase()
}

/// A stable color per project id, from a small palette that keeps white text readable.
fn default_color(id: &ProjectId) -> &'static str {
    const PALETTE: [&str; 8] = [
        "#c2410c", "#0f766e", "#15803d", "#4338ca", "#a21caf", "#b45309", "#475569", "#be123c",
    ];
    let hash = id.as_str().bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(usize::from(b))
    });
    PALETTE[hash % PALETTE.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(text: &str) -> ActionProblem {
        match parse_project("p", text) {
            Err(ConfigError::Action { problem, .. }) => problem,
            other => panic!("expected an action problem, got {other:?}"),
        }
    }

    #[test]
    fn services_are_read_and_round_trip() {
        let project = parse_project(
            "p",
            "name = \"P\"\n[[actions]]\nkind = \"service\"\nrun = \"npm run dev\"\n\
             dir = \"~/src/p\"\non = \"devbox\"\nwhen_leaving = \"stop\"\n\
             health_url = \"http://localhost:8000/up\"\n",
        )
        .expect("valid project");
        assert_eq!(
            project.actions[0].kind,
            ActionKind::Service {
                run: "npm run dev".into(),
                dir: Some("~/src/p".into()),
            }
        );
        assert_eq!(project.actions[0].when_leaving, WhenLeaving::Stop);
        assert_eq!(
            project.actions[0].health_url.as_deref(),
            Some("http://localhost:8000/up")
        );
        let again = RawProject::from_project(&project)
            .to_toml()
            .map(|text| parse_project("p", &text));
        assert!(matches!(again, Ok(Ok(p)) if p == project));
        assert!(matches!(
            problem(
                "name = \"P\"\n[[actions]]\nkind = \"service\"\nrun = \"x\"\nwhen_leaving = \"close\"\n"
            ),
            ActionProblem::WhenLeavingNotAllowed { .. }
        ));
        assert!(matches!(
            problem(
                "name = \"P\"\n[[actions]]\nkind = \"app\"\nprogram = \"x\"\nhealth_url = \"http://x\"\n"
            ),
            ActionProblem::UnexpectedField {
                field: "health_url",
                ..
            }
        ));
    }

    #[test]
    fn hotkeys_are_read_and_checked() {
        let project = parse_project(
            "p",
            "name = \"P\"\nhotkey = \"Ctrl+Alt+1\"\n\
             [[actions]]\nkind = \"command\"\nrun = \"npm run dev\"\non = \"devbox\"\n",
        );
        let project = project.expect("valid project");
        assert_eq!(project.hotkey.as_deref(), Some("Ctrl+Alt+1"));
        assert_eq!(
            project.actions[0].kind,
            ActionKind::Command {
                run: "npm run dev".into(),
            }
        );
        assert_eq!(project.actions[0].host, Host::Ssh("devbox".into()));
        // Round trip through the editor's form of the file.
        let again = RawProject::from_project(&project)
            .to_toml()
            .map(|text| parse_project("p", &text));
        assert!(matches!(again, Ok(Ok(p)) if p == project));

        assert!(matches!(
            parse_project("p", "name = \"P\"\nhotkey = \"W\"\n"),
            Err(ConfigError::InvalidHotkey(_))
        ));
    }

    #[test]
    fn env_reaches_every_action() {
        let project = parse_project(
            "p",
            "name = \"P\"\n[env]\nDATABASE_URL = \"postgres://localhost/app\"\nAPP_ENV = \"local\"\n\
             [[actions]]\nkind = \"service\"\nrun = \"npm run dev\"\n\
             [[actions]]\nkind = \"compose\"\ndir = \"~/src/app\"\non = \"devbox\"\n",
        )
        .expect("valid project");
        assert_eq!(project.env.len(), 2);
        assert!(project.actions.iter().all(|a| a.env == project.env));
        assert_eq!(
            project.env.get("APP_ENV").map(String::as_str),
            Some("local")
        );
        let again = RawProject::from_project(&project)
            .to_toml()
            .map(|text| parse_project("p", &text));
        assert!(matches!(again, Ok(Ok(p)) if p == project));

        assert!(matches!(
            parse_project("p", "name = \"P\"\n[env]\n\"APP-ENV\" = \"x\"\n"),
            Err(ConfigError::InvalidEnvName(name)) if name == "APP-ENV"
        ));
    }

    #[test]
    fn parses_a_dev_project_with_defaults() {
        let project = parse_project(
            "my-app",
            r##"
            name = "My App"

            [[actions]]
            kind = "compose"
            dir = "~/src/my-app"
            on = "devbox"
            ports = [5432, 8000]
            when_leaving = "stop"

            [[actions]]
            kind = "website"
            url = "https://my-app.example.dev"
            "##,
        )
        .expect("valid config");

        assert_eq!(project.name, "My App");
        assert_eq!(project.initials, "MA");
        assert!(project.own_desktop);
        assert_eq!(project.actions.len(), 2);
        assert_eq!(project.actions[0].host, Host::Ssh("devbox".into()));
        assert_eq!(project.actions[0].when_leaving, WhenLeaving::Stop);
        assert_eq!(project.actions[1].when_leaving, WhenLeaving::Keep);
        assert_eq!(project.actions[1].shutdown, Shutdown::Graceful);
    }

    #[test]
    fn parses_a_non_dev_project() {
        let project = parse_project(
            "gaming",
            r##"
            name = "Gaming"
            color = "#15803d"
            [[actions]]
            kind = "app"
            program = "steam"
            [[actions]]
            kind = "steam_game"
            app_id = 480
            [[actions]]
            kind = "website"
            url = "https://music.example.com"
            when_leaving = "close"
            "##,
        )
        .expect("valid config");
        assert_eq!(
            project.actions[1].kind,
            ActionKind::SteamGame { app_id: 480 }
        );
        assert_eq!(project.actions[2].when_leaving, WhenLeaving::Close);
    }

    #[test]
    fn rejects_unknown_keys() {
        let err = parse_project("p", "name = \"P\"\ncolour = \"#000000\"").expect_err("typo");
        assert!(matches!(err, ConfigError::Parse(_)), "{err}");
    }

    #[test]
    fn rejects_missing_kind_field() {
        assert_eq!(
            problem("name = \"P\"\n[[actions]]\nkind = \"app\""),
            ActionProblem::MissingField {
                kind: "app",
                field: "program"
            }
        );
    }

    #[test]
    fn rejects_field_of_another_kind() {
        assert_eq!(
            problem(
                "name = \"P\"\n[[actions]]\nkind = \"website\"\nurl = \"https://a.example\"\nprogram = \"x\""
            ),
            ActionProblem::UnexpectedField {
                kind: "website",
                field: "program"
            }
        );
    }

    #[test]
    fn rejects_remote_website() {
        assert_eq!(
            problem(
                "name = \"P\"\n[[actions]]\nkind = \"website\"\nurl = \"https://a.example\"\non = \"devbox\""
            ),
            ActionProblem::RemoteNotSupported("website")
        );
    }

    #[test]
    fn rejects_remove_for_an_app() {
        assert!(matches!(
            problem(
                "name = \"P\"\n[[actions]]\nkind = \"app\"\nprogram = \"x\"\nwhen_leaving = \"remove\""
            ),
            ActionProblem::WhenLeavingNotAllowed { kind: "app", .. }
        ));
    }

    #[test]
    fn rejects_bad_color_and_id() {
        assert!(matches!(
            parse_project("p", "name = \"P\"\ncolor = \"red\""),
            Err(ConfigError::InvalidColor(_))
        ));
        assert!(matches!(
            parse_project("My App", "name = \"P\""),
            Err(ConfigError::InvalidId(_))
        ));
    }

    #[test]
    fn initials_cover_one_and_many_words() {
        assert_eq!(initials_from("Gaming"), "GA");
        assert_eq!(initials_from("my app server"), "MA");
    }

    fn round_trip(id: &str, text: &str) {
        let project = parse_project(id, text).expect("valid");
        let written = RawProject::from_project(&project)
            .to_toml()
            .expect("serializes");
        let again = parse_project(id, &written).expect("written file is valid");
        assert_eq!(again, project, "written:\n{written}");
    }

    #[test]
    fn written_files_read_back_the_same() {
        for (id, text) in [
            (
                "my-app",
                include_str!("../../../examples/projects/my-app.toml"),
            ),
            (
                "gaming",
                include_str!("../../../examples/projects/gaming.toml"),
            ),
            (
                "communication",
                include_str!("../../../examples/projects/communication.toml"),
            ),
        ] {
            round_trip(id, text);
        }
        round_trip(
            "all",
            r##"
            name = "Everything"
            own_desktop = false
            [[actions]]
            kind = "command"
            run = "make up"
            on = "devbox"
            when_leaving = "stop"
            stop_command = "make down"
            [[actions]]
            kind = "app"
            program = "C:\\Tools\\editor.exe"
            args = ["--new", "a b"]
            shutdown = "force"
            when_leaving = "close"
            [[actions]]
            kind = "open"
            path = "~/Documents"
            "##,
        );
    }

    #[test]
    fn written_files_leave_defaults_out() {
        let project = parse_project(
            "p",
            "name = \"P\"\n[[actions]]\nkind = \"website\"\nurl = \"https://example.dev\"\n",
        )
        .expect("valid");
        let text = RawProject::from_project(&project).to_toml().expect("toml");
        for default in ["when_leaving", "shutdown", "own_desktop", "on ="] {
            assert!(!text.contains(default), "{default} in:\n{text}");
        }
    }

    #[test]
    fn new_ids_are_slugs_and_unique() {
        let taken = |id: &str| id == "my-app" || id == "my-app-2";
        assert_eq!(new_id("My App!", taken).as_str(), "my-app-3");
        assert_eq!(
            new_id("  Účtovníctvo 2026 ", |_| false).as_str(),
            "uctovnictvo-2026"
        );
        assert_eq!(new_id("???", |_| false).as_str(), "project");
    }
}
