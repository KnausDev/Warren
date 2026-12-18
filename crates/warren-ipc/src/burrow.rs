//! Burrow SSH, the tunnel manager whose tunnels a project can switch on.
//!
//! Warren reads Burrow's own `tunnels.toml` for the list, so the list works
//! while Burrow is closed. Switching goes through Burrow's named pipe, the
//! same protocol Burrow's Command Palette extension speaks.

use std::path::{Path, PathBuf};
use std::{env, fs, io};

use serde::{Deserialize, Serialize};

/// Where to get Burrow SSH.
pub const STORE_URL: &str = "ms-windows-store://pdp/?productid=9P9TM0FBQH6N";

/// The package name Burrow is installed under.
pub const PACKAGE: &str = "KnausDev.BurrowSSH";

/// One tunnel as Burrow's config file describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tunnel {
    pub name: String,
    pub local_port: u16,
    /// The destination as the last hop sees it.
    pub to: String,
    /// SSH hosts in the order they are passed through.
    #[serde(default)]
    pub via: Vec<String>,
}

impl Tunnel {
    /// `localhost:5432 → db:5432 via devbox`
    pub fn route(&self) -> String {
        let mut text = format!("localhost:{} → {}", self.local_port, self.to);
        if !self.via.is_empty() {
            text.push_str(" via ");
            text.push_str(&self.via.join(", "));
        }
        text
    }
}

#[derive(Deserialize)]
struct File {
    #[serde(default, rename = "tunnel")]
    tunnels: Vec<Tunnel>,
}

/// What Warren knows about Burrow on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Burrow {
    NotInstalled,
    Installed { tunnels: Vec<Tunnel> },
}

impl Burrow {
    /// Looks for Burrow and reads its tunnels.
    pub fn look() -> Self {
        let file = tunnels_file();
        let installed = installed() || file.parent().is_some_and(Path::exists);
        if !installed {
            return Self::NotInstalled;
        }
        Self::Installed {
            tunnels: read_tunnels(&file).unwrap_or_default(),
        }
    }

    pub fn tunnels(&self) -> &[Tunnel] {
        match self {
            Self::NotInstalled => &[],
            Self::Installed { tunnels } => tunnels,
        }
    }
}

/// Burrow's config file. `SSH_TUNNEL_MANAGER_DIR` moves it, as in Burrow.
pub fn tunnels_file() -> PathBuf {
    let dir = env::var_os("SSH_TUNNEL_MANAGER_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = env::var_os("USERPROFILE")
                .or_else(|| env::var_os("HOME"))
                .unwrap_or_default();
            PathBuf::from(home)
                .join(".config")
                .join("ssh-tunnel-manager")
        });
    dir.join("tunnels.toml")
}

/// The tunnels in a Burrow config file. A missing file has none.
pub fn read_tunnels(path: &Path) -> io::Result<Vec<Tunnel>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let file: File =
        toml::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(file.tunnels)
}

/// The installed package's family name, `KnausDev.BurrowSSH_<publisher id>`.
pub fn package_family() -> Option<String> {
    let packages = PathBuf::from(env::var_os("LOCALAPPDATA")?).join("Packages");
    let prefix = format!("{PACKAGE}_");
    fs::read_dir(packages)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .find(|name| name.starts_with(&prefix))
}

fn installed() -> bool {
    package_family().is_some()
}

/// How a tunnel is doing, as Burrow reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Light {
    Off,
    Waiting,
    On,
    /// Up, but the service behind it did not answer.
    Warning,
    Failed,
}

/// What Burrow's pipe takes. Only the commands Warren uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Command {
    Watch,
    Switch { name: String, on: bool },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub tunnels: Vec<TunnelStatus>,
}

/// One tunnel as Burrow's pipe reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelStatus {
    pub name: String,
    pub light: Light,
    pub active: bool,
    /// The state in words.
    pub status: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_tunnels_from_burrows_file() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("warren-burrow-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let path = dir.join("tunnels.toml");
        fs::write(
            &path,
            r#"
[[tunnel]]
name = "db"
local_port = 5432
via = ["devbox"]
to = "db.example.dev:5432"

[[tunnel]]
name = "web"
local_port = 8080
to = "devbox:80"
"#,
        )?;
        let tunnels = read_tunnels(&path)?;
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(tunnels.len(), 2);
        assert_eq!(
            tunnels[0].route(),
            "localhost:5432 → db.example.dev:5432 via devbox"
        );
        assert_eq!(tunnels[1].route(), "localhost:8080 → devbox:80");
        assert!(read_tunnels(&dir.join("none.toml"))?.is_empty());
        Ok(())
    }

    #[test]
    fn speaks_burrows_protocol() {
        let line = serde_json::to_string(&Command::Switch {
            name: "db".into(),
            on: true,
        })
        .unwrap_or_default();
        assert_eq!(line, r#"{"Switch":{"name":"db","on":true}}"#);
        let snapshot: Snapshot = serde_json::from_str(
            r#"{"tunnels":[{"name":"db","local_port":5432,"via":[],"to":"x:1","light":"On","active":true,"status":"On"}]}"#,
        )
        .unwrap_or_default();
        assert_eq!(snapshot.tunnels[0].light, Light::On);
    }
}
