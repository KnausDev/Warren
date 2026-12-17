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

use serde::Deserialize;

use crate::model::{
    Action, ActionIndex, ActionKind, Host, InvalidId, Project, ProjectId, Shutdown, WhenLeaving,
};

/// Errors in a project config file.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read project config: {0}")]
    Parse(#[from] toml::de::Error),
    #[error(transparent)]
    InvalidId(#[from] InvalidId),
    #[error("project name must not be empty")]
    EmptyName,
    #[error("color `{0}` must look like #rrggbb")]
    InvalidColor(String),
    #[error("action {index}: {problem}")]
    Action {
        index: ActionIndex,
        problem: ActionProblem,
    },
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
    #[error("website url must start with http:// or https://")]
    InvalidUrl,
    #[error("`on` must name a host from ~/.ssh/config, it is empty")]
    EmptyHost,
}

/// A project config file exactly as written.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawProject {
    pub name: String,
    pub initials: Option<String>,
    pub color: Option<String>,
    pub own_desktop: Option<bool>,
    #[serde(default)]
    pub actions: Vec<RawAction>,
}

/// The kinds of action a config can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RawKind {
    App,
    Website,
    SteamGame,
    Open,
    Tunnel,
    Compose,
    Command,
}

impl RawKind {
    fn name(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Website => "website",
            Self::SteamGame => "steam_game",
            Self::Open => "open",
            Self::Tunnel => "tunnel",
            Self::Compose => "compose",
            Self::Command => "command",
        }
    }
}

/// One `[[actions]]` entry exactly as written.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawAction {
    pub kind: RawKind,
    pub program: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub url: Option<String>,
    pub app_id: Option<u32>,
    pub path: Option<String>,
    pub tunnel: Option<String>,
    pub dir: Option<String>,
    pub run: Option<String>,
    pub on: Option<String>,
    pub when_leaving: Option<WhenLeaving>,
    pub shutdown: Option<Shutdown>,
    #[serde(default)]
    pub ports: Vec<u16>,
    pub start_command: Option<String>,
    pub stop_command: Option<String>,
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

        let actions = self
            .actions
            .into_iter()
            .enumerate()
            .map(|(i, raw)| {
                raw.resolve().map_err(|problem| ConfigError::Action {
                    index: ActionIndex(i),
                    problem,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Project {
            id,
            name,
            initials,
            color,
            own_desktop: self.own_desktop.unwrap_or(true),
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

        Ok(Action {
            kind,
            when_leaving,
            host,
            shutdown: self.shutdown.unwrap_or(Shutdown::Graceful),
            ports: self.ports,
            start_command: self.start_command,
            stop_command: self.stop_command,
        })
    }
}

fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// Up to two letters: first letters of the first two words, else the first two letters.
fn initials_from(name: &str) -> String {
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
}
