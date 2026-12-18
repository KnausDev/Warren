//! App settings that are not projects: for now the global hotkey.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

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

/// A key combination like Ctrl+Alt+W.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: Key,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// `A`-`Z` or `0`-`9`, uppercase.
    Char(char),
    /// F1-F24.
    Function(u8),
    Space,
}

impl Hotkey {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut hotkey = Self {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            key: Key::Space,
        };
        let mut key = None;
        for part in text.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => hotkey.ctrl = true,
                "alt" => hotkey.alt = true,
                "shift" => hotkey.shift = true,
                "win" | "windows" | "super" => hotkey.win = true,
                "space" => key = Some(Key::Space),
                other => {
                    let mut chars = other.chars();
                    key = Some(match (chars.next(), chars.next()) {
                        (Some(c), None) if c.is_ascii_alphanumeric() => {
                            Key::Char(c.to_ascii_uppercase())
                        }
                        (Some('f'), Some(_)) => match other[1..].parse::<u8>() {
                            Ok(n @ 1..=24) => Key::Function(n),
                            _ => return Err(format!("`{part}` is not a key")),
                        },
                        _ => return Err(format!("`{part}` is not a key")),
                    });
                }
            }
        }
        hotkey.key = key.ok_or_else(|| format!("`{text}` has no key, only modifiers"))?;
        let function = matches!(hotkey.key, Key::Function(_));
        if !(hotkey.ctrl || hotkey.alt || hotkey.win || function) {
            return Err(format!(
                "`{text}` needs Ctrl, Alt or Win, or it would take the key from every app"
            ));
        }
        Ok(hotkey)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_read_like_people_write_them() {
        let hotkey = Hotkey::parse("Ctrl+Alt+W");
        assert_eq!(
            hotkey,
            Ok(Hotkey {
                ctrl: true,
                alt: true,
                shift: false,
                win: false,
                key: Key::Char('W'),
            })
        );
        assert!(matches!(
            Hotkey::parse("win + shift + space"),
            Ok(Hotkey {
                win: true,
                shift: true,
                key: Key::Space,
                ..
            })
        ));
        assert!(matches!(
            Hotkey::parse("F9"),
            Ok(Hotkey {
                key: Key::Function(9),
                ..
            })
        ));
        assert!(Hotkey::parse("W").is_err());
        assert!(Hotkey::parse("Ctrl+Alt").is_err());
        assert!(Hotkey::parse("Ctrl+Esc").is_err());
    }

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
