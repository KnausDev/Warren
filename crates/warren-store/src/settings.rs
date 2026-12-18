//! App settings that are not projects: for now the global hotkey.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
pub use warren_core::hotkey::{Hotkey, Key};

/// The hotkey Warren uses unless the settings say otherwise.
pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+W";

/// Idle minutes unless the settings say otherwise.
pub const DEFAULT_IDLE_MINUTES: u64 = 5;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Opens the project picker from anywhere, e.g. "Ctrl+Alt+W". An empty
    /// string turns it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
    /// Keeps track of time per project and app. On unless turned off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_tracking: Option<bool>,
    /// Minutes without a key press or mouse move after which the idle time
    /// is taken back. Default [`DEFAULT_IDLE_MINUTES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_minutes: Option<u64>,
    /// Apps whose time counts without a key press or mouse move, by name,
    /// e.g. a video player.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub no_idle_apps: Vec<String>,
    /// Apps never tracked, by name: their time counts nowhere.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untracked_apps: Vec<String>,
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

    /// Whether time tracking is on.
    pub fn time_tracking(&self) -> bool {
        self.time_tracking.unwrap_or(true)
    }

    /// The idle limit in seconds, at least a minute.
    pub fn idle_seconds(&self) -> u64 {
        self.idle_minutes.unwrap_or(DEFAULT_IDLE_MINUTES).max(1) * 60
    }

    /// Whether an app is in `list`, by name, ignoring case.
    pub fn lists(list: &[String], app: &str) -> bool {
        list.iter().any(|a| a.trim().eq_ignore_ascii_case(app))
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
            time_tracking: Some(false),
            idle_minutes: Some(10),
            no_idle_apps: vec!["VLC media player".to_owned()],
            untracked_apps: vec!["Signal".to_owned()],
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
            ..Settings::default()
        };
        assert!(off.hotkey().is_none());
    }

    #[test]
    fn time_tracking_is_on_with_five_idle_minutes_by_default() {
        let settings = Settings::default();
        assert!(settings.time_tracking());
        assert_eq!(settings.idle_seconds(), 300);
        let zero = Settings {
            idle_minutes: Some(0),
            ..Settings::default()
        };
        assert_eq!(zero.idle_seconds(), 60);
    }
}
