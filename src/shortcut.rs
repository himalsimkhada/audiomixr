//! Key combinations that mute a channel from anywhere.

use serde::{Deserialize, Deserializer, Serialize};
use std::{
    fmt,
    sync::{Arc, Mutex},
};

/// Shortcuts that Windows refused, because another app has them.
pub type Taken = Arc<Mutex<Vec<Shortcut>>>;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(into = "String")]
pub struct Shortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The Windows key code: letters and digits are their ASCII codes, and
    /// F1 to F24 follow from `F1`.
    pub key: u8,
}

const F1: u8 = 0x70;

impl Shortcut {
    /// `None` for keys that would get in the way of typing.
    pub fn new(ctrl: bool, alt: bool, shift: bool, key: &str) -> Option<Self> {
        let function = || key.strip_prefix('F')?.parse::<u8>().ok();
        let (key, alone) = match (key.as_bytes(), function()) {
            (_, Some(n @ 1..=24)) => (F1 + n - 1, true),
            ([c @ (b'A'..=b'Z' | b'0'..=b'9')], _) => (*c, false),
            _ => return None,
        };
        (alone || ctrl || alt).then_some(Self {
            ctrl,
            alt,
            shift,
            key,
        })
    }

    fn parse(text: &str) -> Option<Self> {
        let mut parts: Vec<_> = text.split('+').collect();
        let key = parts.pop()?;
        let has = |name| parts.contains(&name);
        Self::new(has("Ctrl"), has("Alt"), has("Shift"), key)
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
        ] {
            f.write_str(if on { name } else { "" })?;
        }
        if self.key >= F1 {
            write!(f, "F{}", self.key - F1 + 1)
        } else {
            write!(f, "{}", self.key as char)
        }
    }
}

impl From<Shortcut> for String {
    fn from(shortcut: Shortcut) -> Self {
        shortcut.to_string()
    }
}

/// One that makes no sense is dropped, not a reason to reset all settings.
pub fn read<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Shortcut>, D::Error> {
    let text = Option::<String>::deserialize(from)?;
    Ok(text.and_then(|text| Shortcut::parse(&text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_survive_being_written_down() {
        for text in ["Ctrl+Alt+M", "Alt+1", "Ctrl+Alt+Shift+F12", "F24"] {
            assert_eq!(Shortcut::parse(text).unwrap().to_string(), text);
        }
        assert_eq!(Shortcut::parse("Ctrl+M").unwrap().key, 0x4D);
        assert_eq!(Shortcut::parse("F2").unwrap().key, 0x71);
        for text in ["", "M", "Shift+M", "Ctrl+", "Ctrl+Enter", "F25", "F0"] {
            assert_eq!(Shortcut::parse(text), None, "{text}");
        }
    }
}
