//! App settings that are not projects: for now the global hotkey.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
pub use warren_core::hotkey::{Hotkey, Key};

/// The hotkey Warren uses unless the settings say otherwise.
pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+W";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Opens the project picker from anywhere, e.g. "Ctrl+Alt+W". An empty
    /// string turns it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
}

impl Settings {
    /// A missing or damaged file means the defaults.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes the settings, creating the folder if needed.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = toml::to_string(self).map_err(std::io::Error::other)?;
        fs::write(path, text)
    }

    /// The hotkey as written, or the default.
    pub fn hotkey_text(&self) -> String {
        self.hotkey
            .as_deref()
            .unwrap_or(DEFAULT_HOTKEY)
            .trim()
            .to_owned()
    }

    /// The hotkey to register, if any.
    pub fn hotkey(&self) -> Option<Result<Hotkey, String>> {
        let text = self.hotkey_text();
        (!text.is_empty()).then(|| Hotkey::parse(&text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_save() {
        let dir = std::env::temp_dir().join(format!("warren-settings-{}", std::process::id()));
        let path = dir.join("settings.toml");
        let settings = Settings {
            hotkey: Some("Win+Shift+Space".to_owned()),
        };
        assert!(settings.save(&path).is_ok());
        assert_eq!(Settings::load(&path), settings);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_default_is_on_and_empty_turns_it_off() {
        assert!(matches!(Settings::default().hotkey(), Some(Ok(_))));
        let off = Settings {
            hotkey: Some(String::new()),
        };
        assert!(off.hotkey().is_none());
    }
}
