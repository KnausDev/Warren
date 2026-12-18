//! The user's favorite programs: offered first when adding an app, and told
//! to AI assistants as what the user prefers.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Favorites {
    #[serde(default, rename = "app")]
    pub apps: Vec<FavoriteApp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteApp {
    /// What the user calls it, e.g. "Zed".
    pub name: String,
    /// A program on PATH or a full path.
    pub program: String,
    /// Arguments it usually gets, as typed in the editor.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub arguments: String,
}

impl Favorites {
    /// A missing or damaged file means no favorites; they are a convenience,
    /// never a reason to fail.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)
    }

    pub fn contains(&self, program: &str) -> bool {
        self.apps
            .iter()
            .any(|app| app.program.eq_ignore_ascii_case(program))
    }

    /// Adds the program, or removes it if it is already a favorite.
    pub fn toggle(&mut self, app: FavoriteApp) {
        if self.contains(&app.program) {
            self.apps
                .retain(|a| !a.program.eq_ignore_ascii_case(&app.program));
        } else {
            self.apps.push(app);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_survive_a_round_trip_and_toggle() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("favorites.toml");
        assert_eq!(Favorites::load(&path), Favorites::default());

        let mut favorites = Favorites::default();
        let zed = FavoriteApp {
            name: "Zed".into(),
            program: r"C:\Apps\Zed\Zed.exe".into(),
            arguments: String::new(),
        };
        favorites.toggle(zed.clone());
        favorites.save(&path)?;
        let loaded = Favorites::load(&path);
        assert!(loaded.contains(r"c:\apps\zed\zed.exe"));

        favorites.toggle(zed);
        assert!(favorites.apps.is_empty());
        Ok(())
    }
}
