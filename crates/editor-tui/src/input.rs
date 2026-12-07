//! Turns terminal key events into VS Code key combinations, and knows which combinations the
//! terminal can deliver.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use editor_core::KeyCombo;

/// A key press as the resolver sees it, plus the text it types if no binding takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub combo: KeyCombo,
    pub text: Option<String>,
}

pub fn translate(event: &KeyEvent) -> Option<KeyPress> {
    let mods = event.modifiers;

    let mut combo = KeyCombo::new("");

    combo.ctrl = mods.contains(KeyModifiers::CONTROL);

    combo.shift = mods.contains(KeyModifiers::SHIFT);

    combo.alt = mods.contains(KeyModifiers::ALT);

    combo.meta = mods.intersects(KeyModifiers::SUPER | KeyModifiers::META);

    let plain = !combo.ctrl && !combo.alt && !combo.meta;

    // Windows reports AltGr as Ctrl+Alt; those keys type characters.
    let alt_gr = combo.ctrl && combo.alt && !combo.meta;

    let (key, text) = match event.code {
        KeyCode::Char(c) => {
            let (key, shifted) = base_key(c);

            combo.shift |= shifted;

            (key, (plain || alt_gr).then(|| c.to_string()))
        }
        KeyCode::Enter => ("enter".into(), plain.then(|| "\n".into())),
        KeyCode::Tab => ("tab".into(), None),
        KeyCode::BackTab => {
            combo.shift = true;

            ("tab".into(), None)
        }
        KeyCode::Backspace => ("backspace".into(), None),
        KeyCode::Delete => ("delete".into(), None),
        KeyCode::Insert => ("insert".into(), None),
        KeyCode::Esc => ("escape".into(), None),
        KeyCode::Left => ("left".into(), None),
        KeyCode::Right => ("right".into(), None),
        KeyCode::Up => ("up".into(), None),
        KeyCode::Down => ("down".into(), None),
        KeyCode::Home => ("home".into(), None),
        KeyCode::End => ("end".into(), None),
        KeyCode::PageUp => ("pageup".into(), None),
        KeyCode::PageDown => ("pagedown".into(), None),
        KeyCode::F(n) => (format!("f{n}"), None),
        _ => return None,
    };

    combo.key = key;

    Some(KeyPress { combo, text })
}

/// VS Code names keys by the unshifted key: Shift+1 is `shift+1`, not `!`.
// shortcut: assumes a US layout for shifted symbols; other layouts need the Kitty protocol's
// base-layout key, which crossterm does not expose yet.
fn base_key(c: char) -> (String, bool) {
    const SHIFTED: [(char, char); 21] = [
        ('!', '1'),
        ('@', '2'),
        ('#', '3'),
        ('$', '4'),
        ('%', '5'),
        ('^', '6'),
        ('&', '7'),
        ('*', '8'),
        ('(', '9'),
        (')', '0'),
        ('_', '-'),
        ('+', '='),
        ('{', '['),
        ('}', ']'),
        ('|', '\\'),
        (':', ';'),
        ('"', '\''),
        ('<', ','),
        ('>', '.'),
        ('?', '/'),
        ('~', '`'),
    ];

    if c == ' ' {
        return ("space".into(), false);
    }

    if c.is_ascii_uppercase() {
        return (c.to_ascii_lowercase().to_string(), true);
    }

    match SHIFTED.iter().find(|(shifted, _)| *shifted == c) {
        Some((_, base)) => (base.to_string(), true),
        None => (c.to_lowercase().to_string(), false),
    }
}

/// How much of the keyboard the terminal reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keyboard {
    /// Kitty keyboard protocol: modifiers on every key.
    Kitty,
    /// The Windows console API, which crossterm reads directly: full modifiers, as with
    /// Windows Terminal's win32 input mode.
    WindowsConsole,
    /// Legacy escape sequences only.
    Legacy,
}

impl Keyboard {
    /// Must run in raw mode: on Unix it queries the terminal.
    pub fn detect() -> Self {
        if cfg!(windows) {
            return Keyboard::WindowsConsole;
        }

        match crossterm::terminal::supports_keyboard_enhancement() {
            Ok(true) => Keyboard::Kitty,
            _ => Keyboard::Legacy,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Keyboard::Kitty => "Kitty keyboard protocol",
            Keyboard::WindowsConsole => "Windows console input",
            Keyboard::Legacy => "legacy terminal input",
        }
    }

    /// Whether the terminal can tell this combination apart from others.
    // shortcut: a rule-of-thumb model of xterm-style encodings; terminals differ in details.
    pub fn can_send(self, combo: &KeyCombo) -> bool {
        let key = combo.key.as_str();

        let shift_only_named = combo.shift
            && !combo.ctrl
            && !combo.alt
            && matches!(key, "enter" | "backspace" | "space");

        match self {
            // Text input stays correct only with the disambiguate flag, which leaves these legacy.
            Keyboard::Kitty => !shift_only_named,
            // The Windows key belongs to the OS.
            Keyboard::WindowsConsole => !combo.meta,
            Keyboard::Legacy => !combo.meta && legacy_can_send(combo),
        }
    }
}

fn legacy_can_send(combo: &KeyCombo) -> bool {
    let key = combo.key.as_str();

    // xterm encodes any modifiers on these as CSI parameters.
    let navigation = matches!(
        key,
        "left"
            | "right"
            | "up"
            | "down"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "insert"
            | "delete"
    ) || key
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=12).contains(&n));

    if navigation {
        return true;
    }

    let single = key.chars().count() == 1;

    let letter = single && key.chars().all(|c| c.is_ascii_lowercase());

    match (combo.ctrl, combo.shift) {
        // Shift+Tab is CSI Z; shift on Enter, Backspace, Escape and Space is lost.
        (false, true) => single || key == "tab",
        (false, false) => {
            single || matches!(key, "tab" | "enter" | "backspace" | "escape" | "space")
        }
        // Ctrl+I, Ctrl+M, Ctrl+H and Ctrl+[ are Tab, Enter, Backspace and Escape.
        (true, false) => {
            (letter && !matches!(key, "i" | "m" | "h")) || matches!(key, "space" | "\\" | "]")
        }
        (true, true) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode, mods: KeyModifiers) -> (String, Option<String>) {
        let press = translate(&KeyEvent::new(code, mods)).unwrap();

        let combo = press.combo;

        let mut label = String::new();

        for (on, m) in [
            (combo.ctrl, "ctrl+"),
            (combo.shift, "shift+"),
            (combo.alt, "alt+"),
            (combo.meta, "meta+"),
        ] {
            if on {
                label.push_str(m);
            }
        }

        label.push_str(&combo.key);

        (label, press.text)
    }

    #[test]
    fn translate_table() {
        let none = KeyModifiers::NONE;

        let shift = KeyModifiers::SHIFT;

        let ctrl = KeyModifiers::CONTROL;

        let cases = [
            (KeyCode::Char('a'), none, "a", Some("a")),
            (KeyCode::Char('A'), shift, "shift+a", Some("A")),
            (KeyCode::Char('P'), ctrl | shift, "ctrl+shift+p", None),
            (KeyCode::Char('p'), ctrl | shift, "ctrl+shift+p", None),
            (KeyCode::Char('!'), shift, "shift+1", Some("!")),
            (KeyCode::Char('é'), none, "é", Some("é")),
            (KeyCode::Char(' '), ctrl, "ctrl+space", None),
            (
                KeyCode::Char('@'),
                ctrl | KeyModifiers::ALT,
                "ctrl+shift+alt+2",
                Some("@"),
            ),
            (KeyCode::Enter, none, "enter", Some("\n")),
            (KeyCode::Enter, ctrl, "ctrl+enter", None),
            (KeyCode::BackTab, shift, "shift+tab", None),
            (KeyCode::F(5), KeyModifiers::SUPER, "meta+f5", None),
            (KeyCode::PageDown, none, "pagedown", None),
        ];

        for (code, mods, label, text) in cases {
            assert_eq!(
                press(code, mods),
                (label.to_string(), text.map(String::from)),
                "{code:?} {mods:?}"
            );
        }

        assert!(translate(&KeyEvent::new(KeyCode::CapsLock, none)).is_none());
    }

    #[test]
    fn legacy_capabilities() {
        let cases = [
            ("ctrl+s", true),
            ("ctrl+shift+p", false),
            ("ctrl+i", false),
            ("ctrl+left", true),
            ("ctrl+shift+left", true),
            ("shift+enter", false),
            ("shift+tab", true),
            ("alt+x", true),
            ("ctrl+/", false),
            ("ctrl+k", true),
            ("f13", false),
            ("cmd+s", false),
            ("numpad_add", false),
        ];

        for (key, expected) in cases {
            let combo = KeyCombo::parse(key).unwrap();

            assert_eq!(Keyboard::Legacy.can_send(&combo), expected, "{key}");
        }

        let ctrl_shift_p = KeyCombo::parse("ctrl+shift+p").unwrap();

        assert!(Keyboard::Kitty.can_send(&ctrl_shift_p));

        assert!(Keyboard::WindowsConsole.can_send(&ctrl_shift_p));
    }
}
