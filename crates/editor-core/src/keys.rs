//! Key combinations in VS Code's notation: `ctrl+shift+p`, chords as `ctrl+k ctrl+s`.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyCombo {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// Cmd on macOS, Win on Windows, Super on Linux.
    pub meta: bool,
    /// VS Code's lowercase key name: `a`, `f5`, `pageup`, `[`, `numpad_add`.
    pub key: String,
}

impl KeyCombo {
    pub fn new(key: &str) -> Self {
        Self {
            ctrl: false,
            shift: false,
            alt: false,
            meta: false,
            key: key.to_string(),
        }
    }

    pub fn parse(part: &str) -> Result<Self, String> {
        let part = part.trim().to_lowercase();

        // `ctrl++` or `+` means the plus key.
        let (mods, key) = match part.strip_suffix("++") {
            Some(mods) => (mods, "+"),
            None if part == "+" => ("", "+"),
            None => part.rsplit_once('+').unwrap_or(("", &part)),
        };

        if key.is_empty() {
            return Err(format!("missing key in \"{part}\""));
        }

        let mut combo = KeyCombo::new(key);

        for m in mods.split('+').filter(|m| !m.is_empty()) {
            match m {
                "ctrl" => combo.ctrl = true,
                "shift" => combo.shift = true,
                "alt" => combo.alt = true,
                "cmd" | "meta" | "win" | "super" => combo.meta = true,
                _ => return Err(format!("unknown modifier \"{m}\" in \"{part}\"")),
            }
        }

        Ok(combo)
    }

    /// Parses a space-separated chord sequence.
    pub fn parse_sequence(s: &str) -> Result<Vec<Self>, String> {
        let keys: Vec<Self> = s
            .split_whitespace()
            .map(Self::parse)
            .collect::<Result<_, _>>()?;

        if keys.is_empty() {
            return Err("empty key".into());
        }

        Ok(keys)
    }
}

impl KeyCombo {
    /// VS Code's label style, `Ctrl+Shift+P`, naming the meta key `meta` (`Cmd`, `Win`, `Super`).
    pub fn label(&self, meta: &str) -> String {
        let mut label = String::new();

        for (on, name) in [
            (self.ctrl, "Ctrl"),
            (self.shift, "Shift"),
            (self.alt, "Alt"),
            (self.meta, meta),
        ] {
            if on {
                label.push_str(name);

                label.push('+');
            }
        }

        let mut chars = self.key.chars();

        if let Some(first) = chars.next() {
            label.extend(first.to_uppercase());

            label.push_str(chars.as_str());
        }

        label
    }
}

/// The label with this platform's name for the meta key.
impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let meta = if cfg!(target_os = "macos") {
            "Cmd"
        } else if cfg!(windows) {
            "Win"
        } else {
            "Super"
        };

        f.write_str(&self.label(meta))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_table() {
        let cases = [
            ("ctrl+shift+p", (true, true, false, false, "p")),
            ("Shift+Cmd+W", (false, true, false, true, "w")),
            ("ctrl++", (true, false, false, false, "+")),
            ("alt+[", (false, false, true, false, "[")),
            ("f5", (false, false, false, false, "f5")),
            ("win+numpad_add", (false, false, false, true, "numpad_add")),
        ];

        for (src, (ctrl, shift, alt, meta, key)) in cases {
            let combo = KeyCombo::parse(src).unwrap();

            assert_eq!(
                (
                    combo.ctrl,
                    combo.shift,
                    combo.alt,
                    combo.meta,
                    combo.key.as_str()
                ),
                (ctrl, shift, alt, meta, key),
                "{src}"
            );
        }

        assert!(KeyCombo::parse("hyper+x").is_err());

        assert!(KeyCombo::parse_sequence("  ").is_err());
    }

    #[test]
    fn chords_and_labels() {
        let keys = KeyCombo::parse_sequence("ctrl+k ctrl+s").unwrap();

        assert_eq!(keys.len(), 2);

        assert_eq!(keys[1].to_string(), "Ctrl+S");

        assert_eq!(
            KeyCombo::parse("shift+pageup").unwrap().to_string(),
            "Shift+Pageup"
        );
    }
}
