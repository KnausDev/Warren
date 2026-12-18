//! Key combinations like Ctrl+Alt+W, for global hotkeys.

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
}
