//! Keybindings in VS Code's `keybindings.json` format, and the resolver that maps key presses
//! to commands.

use std::collections::HashMap;

use serde_json::Value;

use crate::context::ContextKeys;
use crate::jsonc;
use crate::keys::KeyCombo;
use crate::when::When;

/// One entry of a keybindings file.
#[derive(Clone, Debug)]
pub struct Rule {
    /// `None` only for removals without a key, which remove every binding of the command.
    pub keys: Option<Vec<KeyCombo>>,
    pub command: String,
    pub args: Option<Value>,
    pub when: Option<When>,
    /// The `when` text, compared when a removal names a `when`.
    pub when_src: Option<String>,
    /// A `-command` rule removes matching earlier bindings.
    pub removal: bool,
}

/// Parses a keybindings file. Bad entries are skipped and reported; the rest still load.
pub fn parse_rules(src: &str) -> (Vec<Rule>, Vec<String>) {
    let entries = match jsonc::parse(src) {
        Ok(Value::Array(entries)) => entries,
        Ok(_) => return (Vec::new(), vec!["expected a JSON array".into()]),
        Err(e) => return (Vec::new(), vec![e]),
    };

    let mut rules = Vec::new();

    let mut errors = Vec::new();

    for (i, entry) in entries.iter().enumerate() {
        match parse_rule(entry) {
            Ok(rule) => rules.push(rule),
            Err(e) => errors.push(format!("entry {}: {e}", i + 1)),
        }
    }

    (rules, errors)
}

fn parse_rule(entry: &Value) -> Result<Rule, String> {
    let command = entry
        .get("command")
        .and_then(Value::as_str)
        .ok_or("missing \"command\"")?;

    let (command, removal) = match command.strip_prefix('-') {
        Some(rest) => (rest, true),
        None => (command, false),
    };

    let keys = entry
        .get("key")
        .and_then(Value::as_str)
        .map(KeyCombo::parse_sequence)
        .transpose()?;

    if keys.is_none() && !removal {
        return Err("missing \"key\"".into());
    }

    let when_src = entry
        .get("when")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    Ok(Rule {
        keys,
        command: command.to_string(),
        args: entry.get("args").cloned(),
        when: when_src.map(When::parse).transpose()?,
        when_src: when_src.map(str::to_string),
        removal,
    })
}

#[derive(Debug, PartialEq)]
pub enum Resolution<'a> {
    Command {
        command: &'a str,
        args: Option<&'a Value>,
    },
    /// The keys so far start a chord; wait for the next key.
    Pending,
    NoMatch,
}

#[derive(Default)]
pub struct Keymap {
    bindings: Vec<Rule>,
    by_first_key: HashMap<KeyCombo, Vec<usize>>,
}

impl Keymap {
    /// Layers are applied in order (defaults first, user last). A removal drops matching
    /// bindings from earlier rules.
    pub fn new(layers: impl IntoIterator<Item = Vec<Rule>>) -> Self {
        let mut bindings: Vec<Rule> = Vec::new();

        for rule in layers.into_iter().flatten() {
            if rule.removal {
                bindings.retain(|b| !removes(&rule, b));
            } else if !rule.command.is_empty() {
                bindings.push(rule);
            }
        }

        let mut by_first_key: HashMap<KeyCombo, Vec<usize>> = HashMap::new();

        for (i, binding) in bindings.iter().enumerate() {
            if let Some(first) = binding.keys.as_ref().and_then(|k| k.first()) {
                by_first_key.entry(first.clone()).or_default().push(i);
            }
        }

        Self {
            bindings,
            by_first_key,
        }
    }

    pub fn bindings(&self) -> &[Rule] {
        &self.bindings
    }

    /// The last binding whose keys start with `pressed` and whose `when` holds wins, as in VS Code.
    /// If it has more keys than were pressed, it is a chord in progress.
    pub fn resolve(&self, pressed: &[KeyCombo], ctx: &ContextKeys) -> Resolution<'_> {
        let Some(candidates) = pressed.first().and_then(|k| self.by_first_key.get(k)) else {
            return Resolution::NoMatch;
        };

        for &i in candidates.iter().rev() {
            let binding = &self.bindings[i];

            let Some(keys) = &binding.keys else {
                continue;
            };

            if !keys.starts_with(pressed) || !binding.when.as_ref().is_none_or(|w| w.eval(ctx)) {
                continue;
            }

            return if keys.len() == pressed.len() {
                Resolution::Command {
                    command: &binding.command,
                    args: binding.args.as_ref(),
                }
            } else {
                Resolution::Pending
            };
        }

        Resolution::NoMatch
    }
}

fn removes(removal: &Rule, binding: &Rule) -> bool {
    binding.command == removal.command
        && removal
            .keys
            .as_ref()
            .is_none_or(|k| binding.keys.as_ref() == Some(k))
        && removal
            .when_src
            .as_ref()
            .is_none_or(|w| binding.when_src.as_ref() == Some(w))
}

/// VS Code's default keybindings for this platform, with tvscode's overrides on top.
pub fn default_layers() -> Vec<Vec<Rule>> {
    vec![
        parse_rules(platform_defaults()).0,
        parse_rules(include_str!("../../../assets/keybindings/tvscode.json")).0,
    ]
}

fn platform_defaults() -> &'static str {
    if cfg!(target_os = "macos") {
        include_str!("../../../assets/keybindings/macos.json")
    } else if cfg!(windows) {
        include_str!("../../../assets/keybindings/windows.json")
    } else {
        include_str!("../../../assets/keybindings/linux.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keymap(layers: &[&str]) -> Keymap {
        Keymap::new(layers.iter().map(|src| {
            let (rules, errors) = parse_rules(src);

            assert!(errors.is_empty(), "{errors:?}");

            rules
        }))
    }

    fn press(keymap: &Keymap, keys: &str, ctx: &ContextKeys) -> String {
        let keys = KeyCombo::parse_sequence(keys).unwrap();

        match keymap.resolve(&keys, ctx) {
            Resolution::Command { command, .. } => command.to_string(),
            Resolution::Pending => "…".into(),
            Resolution::NoMatch => "-".into(),
        }
    }

    const DEFAULTS: &str = r#"[
        { "key": "ctrl+k ctrl+s", "command": "showShortcuts" },
        { "key": "ctrl+k", "command": "deleteToEnd", "when": "onMac" },
        { "key": "escape", "command": "closeFind", "when": "findVisible" },
        { "key": "escape", "command": "cancelSelection", "when": "editorHasSelection" },
        { "key": "ctrl+d", "command": "addNext" },
        { "key": "ctrl+shift+k", "command": "deleteLine" },
    ]"#;

    #[test]
    fn resolve_table() {
        let mut ctx = ContextKeys::default();

        ctx.set("findVisible", true);

        let user = r#"[
            // Remove one binding by key and command, and add a replacement.
            { "key": "ctrl+d", "command": "-addNext" },
            { "key": "ctrl+d", "command": "duplicate", "args": { "n": 2 } },
            { "command": "-deleteLine" },
        ]"#;

        let km = keymap(&[DEFAULTS, user]);

        let cases = [
            ("ctrl+k", "…"),
            ("ctrl+k ctrl+s", "showShortcuts"),
            ("ctrl+k ctrl+x", "-"),
            ("escape", "closeFind"),
            ("ctrl+d", "duplicate"),
            ("ctrl+shift+k", "-"),
            ("f1", "-"),
        ];

        for (keys, expected) in cases {
            assert_eq!(press(&km, keys, &ctx), expected, "{keys}");
        }
    }

    #[test]
    fn last_matching_binding_wins() {
        let mut ctx = ContextKeys::default();

        ctx.set("findVisible", true);

        ctx.set("editorHasSelection", true);

        ctx.set("onMac", true);

        let km = keymap(&[DEFAULTS]);

        assert_eq!(press(&km, "escape", &ctx), "cancelSelection");

        // A later single-key binding beats an earlier chord with the same first key.
        assert_eq!(press(&km, "ctrl+k", &ctx), "deleteToEnd");
    }

    #[test]
    fn removal_with_when_only_removes_that_binding() {
        let km = keymap(&[
            DEFAULTS,
            r#"[{ "key": "escape", "command": "-closeFind", "when": "findVisible" }]"#,
        ]);

        let mut ctx = ContextKeys::default();

        ctx.set("findVisible", true);

        assert_eq!(press(&km, "escape", &ctx), "-");

        assert_eq!(km.bindings().len(), 5);
    }

    #[test]
    fn bad_entries_are_reported_and_skipped() {
        let (rules, errors) = parse_rules(
            r#"[
                { "key": "ctrl+a", "command": "ok" },
                { "key": "hyper+a", "command": "badModifier" },
                { "command": "noKey" },
                { "key": "ctrl+b", "command": "badWhen", "when": "a &&" },
                { "key": "ctrl+c" },
            ]"#,
        );

        assert_eq!(rules.len(), 1);

        assert_eq!(errors.len(), 4, "{errors:?}");
    }

    /// A user file in the style VS Code writes, with comments, chords, args, removals and regex.
    #[test]
    fn real_user_keybindings_file_loads() {
        let src = r#"// Place your key bindings in this file to override the defaults
[
    {
        "key": "ctrl+shift+d",
        "command": "editor.action.copyLinesDownAction",
        "when": "editorTextFocus && !editorReadonly"
    },
    {
        "key": "ctrl+shift+alt+down",
        "command": "-editor.action.copyLinesDownAction",
        "when": "editorTextFocus && !editorReadonly"
    },
    {
        "key": "ctrl+k ctrl+t",
        "command": "workbench.action.selectTheme"
    },
    {
        "key": "ctrl+alt+r",
        "command": "workbench.action.tasks.runTask",
        "args": "build"
    },
    {
        "key": "alt+q",
        "command": "type",
        "args": { "text": "→" },
        "when": "editorTextFocus && editorLangId =~ /^(markdown|plaintext)$/"
    },
    {
        "key": "ctrl+e",
        "command": "-workbench.action.quickOpen"
    }, // trailing comment
]"#;

        let (rules, errors) = parse_rules(src);

        assert!(errors.is_empty(), "{errors:?}");

        assert_eq!(rules.len(), 6);
    }

    #[test]
    fn default_keymaps_parse_without_errors() {
        for (name, src) in [
            (
                "windows",
                include_str!("../../../assets/keybindings/windows.json"),
            ),
            (
                "macos",
                include_str!("../../../assets/keybindings/macos.json"),
            ),
            (
                "linux",
                include_str!("../../../assets/keybindings/linux.json"),
            ),
            (
                "tvscode",
                include_str!("../../../assets/keybindings/tvscode.json"),
            ),
        ] {
            let (rules, errors) = parse_rules(src);

            assert!(errors.is_empty(), "{name}: {errors:?}");

            assert!(!rules.is_empty(), "{name}");
        }
    }
}
