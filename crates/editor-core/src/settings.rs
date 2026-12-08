//! User settings from `settings.json`, in VS Code's format, for the subset tvscode supports.
//! Language overrides (`"[rust]": { ... }`, `"[c][cpp]": { ... }`) apply on top of the rest.
//! Unknown keys are ignored and values of the wrong type fall back to VS Code's defaults, as VS
//! Code does.

use serde_json::{Map, Value};

use crate::jsonc;

/// `editor.wordWrap`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordWrap {
    Off,
    /// At the view's width.
    On,
    /// At `editor.wordWrapColumn`.
    Column,
    /// At the smaller of the two.
    Bounded,
}

/// `files.autoSave`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoSave {
    Off,
    AfterDelay,
    /// When an editor loses focus.
    OnFocusChange,
    /// When the terminal window loses focus.
    OnWindowChange,
}

/// Settings for one document, with its language's overrides applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorSettings {
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub detect_indentation: bool,
    pub word_wrap: WordWrap,
    pub word_wrap_column: usize,
    pub line_numbers: bool,
    /// `editor.scrollbar.vertical` is not `"hidden"`.
    pub scrollbar: bool,
    pub trim_trailing_whitespace: bool,
    pub insert_final_newline: bool,
}

/// VS Code's default `files.exclude`.
const FILES_EXCLUDE: &[&str] = &[
    "**/.git",
    "**/.svn",
    "**/.hg",
    "**/CVS",
    "**/.DS_Store",
    "**/Thumbs.db",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    global: Map<String, Value>,
    /// Language IDs and their overrides, in file order.
    languages: Vec<(Vec<String>, Map<String, Value>)>,
}

impl Settings {
    /// Parses a settings file. An empty file is no settings.
    pub fn parse(src: &str) -> Result<Self, String> {
        if src.trim().is_empty() {
            return Ok(Self::default());
        }

        let Value::Object(map) = jsonc::parse(src)? else {
            return Err("expected a JSON object".into());
        };

        let mut settings = Self::default();

        for (key, value) in map {
            match (language_ids(&key), value) {
                (Some(ids), Value::Object(overrides)) => settings.languages.push((ids, overrides)),
                (Some(_), _) => {}
                (None, value) => {
                    settings.global.insert(key, value);
                }
            }
        }

        Ok(settings)
    }

    /// The value of `key` for `language`: its override when one sets it, else the global value.
    pub fn get(&self, key: &str, language: &str) -> Option<&Value> {
        self.languages
            .iter()
            .rev()
            .filter(|(ids, _)| ids.iter().any(|id| id == language))
            .find_map(|(_, map)| map.get(key))
            .or_else(|| self.global.get(key))
    }

    fn bool(&self, key: &str, language: &str, default: bool) -> bool {
        self.get(key, language)
            .and_then(Value::as_bool)
            .unwrap_or(default)
    }

    fn number(&self, key: &str, language: &str, default: usize, max: usize) -> usize {
        self.get(key, language)
            .and_then(Value::as_u64)
            .map_or(default, |n| (n as usize).clamp(1, max))
    }

    fn string(&self, key: &str, language: &str) -> Option<&str> {
        self.get(key, language).and_then(Value::as_str)
    }

    pub fn editor(&self, language: &str) -> EditorSettings {
        let word_wrap = match self.string("editor.wordWrap", language) {
            Some("on") => WordWrap::On,
            Some("wordWrapColumn") => WordWrap::Column,
            Some("bounded") => WordWrap::Bounded,
            _ => WordWrap::Off,
        };

        // A string "tabSize" ("auto" in some configs) keeps the default, like other bad values.
        EditorSettings {
            tab_size: self.number("editor.tabSize", language, 4, 100),
            insert_spaces: self.bool("editor.insertSpaces", language, true),
            detect_indentation: self.bool("editor.detectIndentation", language, true),
            word_wrap,
            word_wrap_column: self.number("editor.wordWrapColumn", language, 80, 10_000),
            line_numbers: self.string("editor.lineNumbers", language) != Some("off"),
            scrollbar: self
                .get("editor.scrollbar", language)
                .and_then(|s| s.get("vertical"))
                .and_then(Value::as_str)
                != Some("hidden"),
            trim_trailing_whitespace: self.bool("files.trimTrailingWhitespace", language, false),
            insert_final_newline: self.bool("files.insertFinalNewline", language, false),
        }
    }

    pub fn auto_save(&self) -> AutoSave {
        match self.string("files.autoSave", "") {
            Some("afterDelay") => AutoSave::AfterDelay,
            Some("onFocusChange") => AutoSave::OnFocusChange,
            Some("onWindowChange") => AutoSave::OnWindowChange,
            _ => AutoSave::Off,
        }
    }

    /// `files.autoSaveDelay` in milliseconds.
    pub fn auto_save_delay(&self) -> u64 {
        self.number("files.autoSaveDelay", "", 1000, 3_600_000) as u64
    }

    /// `files.hotExit`: whether quitting keeps unsaved changes for the next start instead of
    /// asking. On by default (`"onExit"`).
    pub fn hot_exit(&self) -> bool {
        self.string("files.hotExit", "") != Some("off")
    }

    /// `workbench.colorTheme`.
    pub fn color_theme(&self) -> Option<&str> {
        self.string("workbench.colorTheme", "")
    }

    /// The `files.exclude` globs that are on: VS Code's defaults merged with the user's, where
    /// `false` turns a default off.
    pub fn files_exclude(&self) -> Vec<String> {
        let user = self.global.get("files.exclude").and_then(Value::as_object);

        let mut globs: Vec<String> = FILES_EXCLUDE
            .iter()
            .filter(|g| user.and_then(|u| u.get(**g)).and_then(Value::as_bool) != Some(false))
            .map(|g| g.to_string())
            .collect();

        // shortcut: `{"when": ...}` conditions count as on.
        for (glob, on) in user.into_iter().flatten() {
            let on = on.as_bool().unwrap_or(on.is_object());

            if on && !globs.contains(glob) {
                globs.push(glob.clone());
            }
        }

        globs
    }
}

/// `"[rust]"` and `"[c][cpp]"` name languages; other keys do not.
fn language_ids(key: &str) -> Option<Vec<String>> {
    let inner = key.strip_prefix('[')?.strip_suffix(']')?;

    Some(inner.split("][").map(str::to_string).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_language_overrides() {
        let src = r#"{
            // Comments and trailing commas, as VS Code allows.
            "editor.tabSize": 2,
            "editor.wordWrap": "on",
            "editor.insertSpaces": "yes",
            "[python]": { "editor.tabSize": 4 },
            "[c][cpp]": { "editor.insertSpaces": false, },
            "files.exclude": { "**/.git": false, "target": true, "**/*.tmp": { "when": "x" } },
            "files.autoSave": "afterDelay",
        }"#;

        let s = Settings::parse(src).unwrap();

        let rust = s.editor("rust");

        assert_eq!((rust.tab_size, rust.insert_spaces), (2, true));

        assert_eq!(rust.word_wrap, WordWrap::On);

        assert_eq!(s.editor("python").tab_size, 4);

        assert!(!s.editor("cpp").insert_spaces);

        assert_eq!(s.auto_save(), AutoSave::AfterDelay);

        assert_eq!(s.auto_save_delay(), 1000);

        assert!(s.hot_exit());

        let exclude = s.files_exclude();

        assert!(!exclude.contains(&"**/.git".to_string()));

        assert!(exclude.contains(&"**/.hg".to_string()));

        assert!(exclude.contains(&"target".to_string()));

        assert!(exclude.contains(&"**/*.tmp".to_string()));

        assert_eq!(Settings::parse("").unwrap(), Settings::default());

        assert!(Settings::parse("[1]").is_err());

        assert_eq!(Settings::default().editor("rust").tab_size, 4);
    }
}
