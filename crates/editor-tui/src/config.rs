//! `settings.json` and `keybindings.json` in the config folder. Settings are read before the
//! first frame, since indentation, wrapping and the theme show in it; keybindings load after.
//! Both reload when the watcher sees them change, and a broken file keeps the last good
//! configuration. Also auto save, which settings drive.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use editor_core::keybinding::{Rule, parse_rules};
use editor_core::settings::{AutoSave, EditorSettings, Settings, WordWrap};
use editor_core::theme::Theme;
use ignore::overrides::{Override, OverrideBuilder};

use crate::app::{App, Job, Msg};
use crate::tabs::DocId;
use crate::watch::{self, Stamp};

pub const SETTINGS: &str = "settings.json";

pub const KEYBINDINGS: &str = "keybindings.json";

/// Built-in themes and the names VS Code's settings use for them.
const THEME_NAMES: &[(&str, &[&str])] = &[
    ("Dark+", &["Default Dark+", "Dark+ (default dark)", "Dark+"]),
    (
        "Light+",
        &["Default Light+", "Light+ (default light)", "Light+"],
    ),
];

/// The name VS Code writes to `workbench.colorTheme` for a theme.
pub fn setting_name(theme: &str) -> &str {
    THEME_NAMES
        .iter()
        .find(|(name, _)| *name == theme)
        .map_or(theme, |(_, names)| names[0])
}

/// Reads a settings file; a missing one is no settings.
pub fn read_settings(path: &Path) -> Result<Settings, String> {
    match std::fs::read_to_string(path) {
        Ok(src) => Settings::parse(&src).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The theme a `workbench.colorTheme` value names: built in, or a file in the `themes` folder.
pub fn find_theme(config_dir: Option<&Path>, name: &str) -> Option<Result<Theme, String>> {
    if let Some((builtin, _)) = THEME_NAMES.iter().find(|(_, names)| names.contains(&name)) {
        return Theme::builtin(builtin).map(Ok);
    }

    let dir = config_dir?.join("themes");

    let (_, path) = crate::state::list_themes(&dir)
        .into_iter()
        .find(|(n, _)| n == name)?;

    Some(crate::state::load_theme(&path))
}

/// The user's keybindings, and errors to report. A missing file is none.
pub fn read_keybindings(path: &Path) -> (Vec<Rule>, Vec<String>) {
    match std::fs::read_to_string(path) {
        Ok(src) => parse_rules(&src),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Vec::new(), Vec::new()),
        Err(e) => (Vec::new(), vec![e.to_string()]),
    }
}

/// Paths matched by `files.exclude` under `root`. Bad globs are skipped.
pub fn excludes(root: &Path, globs: &[String]) -> Override {
    let mut builder = OverrideBuilder::new(root);

    for glob in globs {
        let _ = builder.add(&format!("!{glob}"));
    }

    builder.build().unwrap_or_else(|_| Override::empty())
}

/// The wrap column for a view `width` cells wide.
///
/// shortcut: `wordWrapColumn` wider than the view wraps at the view's edge, like `bounded`,
/// instead of scrolling sideways. Scroll wrapped rows if that is missed.
pub fn wrap_column(settings: &EditorSettings, toggled: bool, width: usize) -> Option<usize> {
    let mode = match (settings.word_wrap, toggled) {
        (WordWrap::Off, true) => WordWrap::On,
        (_, true) => WordWrap::Off,
        (mode, false) => mode,
    };

    match mode {
        WordWrap::Off => None,
        WordWrap::On => Some(width),
        WordWrap::Column | WordWrap::Bounded => Some(width.min(settings.word_wrap_column)),
    }
}

impl App {
    pub fn config_file(&self, name: &str) -> Option<PathBuf> {
        self.config_dir.as_ref().map(|d| d.join(name))
    }

    /// Reads `settings.json` and the theme it names now, before the first frame.
    pub fn load_settings_now(&mut self) {
        let Some(path) = self.config_file(SETTINGS) else {
            return;
        };

        self.config_stamps.insert(path.clone(), watch::stamp(&path));

        let result = read_settings(&path);

        let theme = result
            .as_ref()
            .ok()
            .and_then(Settings::color_theme)
            .and_then(|name| find_theme(self.config_dir.as_deref(), name));

        self.settings_loaded(result, theme);
    }

    pub(crate) fn settings_loaded(
        &mut self,
        result: Result<Settings, String>,
        theme: Option<Result<Theme, String>>,
    ) {
        let settings = match result {
            Ok(settings) => settings,
            Err(e) => {
                self.status = e;

                return;
            }
        };

        match theme {
            Some(Ok(theme)) if theme.name != self.theme.name => self.theme = theme,
            Some(Err(e)) => self.status = e,
            _ => {}
        }

        let exclude_changed = settings.files_exclude() != self.settings.files_exclude();

        self.settings = settings;

        self.lsp.recheck();

        for d in self.docs.values_mut() {
            d.configured = None;
        }

        self.configure_docs();

        if exclude_changed && let Some(root) = self.explorer.root.clone() {
            self.excludes = excludes(&root, &self.settings.files_exclude());

            for dir in self.explorer.shown_dirs() {
                self.job(Job::List(dir, self.excludes.clone()));
            }

            self.job(Job::Scan(root, self.excludes.clone()));
        }
    }

    /// The settings for a document, by its language.
    pub fn doc_settings(&self, doc: DocId) -> EditorSettings {
        let language = self.docs.get(&doc).map_or("", |d| d.editor.language().id);

        self.settings.editor(language)
    }

    /// Applies indentation settings to documents that are new, changed language (on load, save
    /// as or rename) or whose settings changed. A reload keeps them: the editor detects again.
    pub(crate) fn configure_docs(&mut self) {
        let settings = &self.settings;

        for d in self.docs.values_mut() {
            let language = d.editor.language().id;

            if d.configured != Some(language) {
                let s = settings.editor(language);

                d.editor
                    .set_indentation(s.tab_size, s.insert_spaces, s.detect_indentation);

                d.configured = Some(language);
            }
        }
    }

    /// A watched path changed: reloads it if it is a config file. Returns whether it was one.
    pub(crate) fn config_changed(&mut self, path: &Path, stamp: Stamp) -> bool {
        let name = if self.config_file(SETTINGS).as_deref() == Some(path) {
            SETTINGS
        } else if self.config_file(KEYBINDINGS).as_deref() == Some(path) {
            KEYBINDINGS
        } else {
            return false;
        };

        let seen = self.config_stamps.insert(path.to_path_buf(), stamp);

        if seen == Some(stamp) {
            return true;
        }

        let path = path.to_path_buf();

        if name == SETTINGS {
            self.job(Job::LoadSettings {
                path,
                config_dir: self.config_dir.clone(),
            });
        } else {
            self.job(Job::LoadKeybindings(path));
        }

        true
    }

    /// Writes `workbench.colorTheme` to `settings.json`, as VS Code does when a theme is picked.
    pub(crate) fn save_theme_setting(&mut self) {
        if let Some(path) = self.config_file(SETTINGS) {
            let value = serde_json::Value::String(setting_name(&self.theme.name).to_string());

            self.job(Job::WriteSetting {
                path,
                key: "workbench.colorTheme".into(),
                value: value.to_string(),
            });
        }
    }

    /// `editor.action.toggleWordWrap`: flips wrapping for the active document.
    pub fn toggle_word_wrap(&mut self) {
        if let Some(doc) = self.active_doc()
            && let Some(d) = self.docs.get_mut(&doc)
        {
            d.wrap_toggled = !d.wrap_toggled;
        }
    }

    // --- Auto save ---

    /// When the next timer is due, for the event loop to wait until.
    pub fn deadline(&self) -> Option<Instant> {
        self.autosave_at
    }

    /// Runs timers that are due.
    pub fn timer(&mut self) {
        if self.autosave_at.is_some_and(|at| at <= Instant::now()) {
            self.autosave_at = None;

            self.save_dirty(None);
        }
    }

    /// Saves every changed document that has a file (or only `only`), as auto save does.
    fn save_dirty(&mut self, only: Option<DocId>) {
        let dirty: Vec<DocId> = self
            .docs
            .iter()
            .filter(|(id, d)| {
                only.is_none_or(|o| o == **id)
                    && d.path.is_some()
                    && d.editor.is_dirty()
                    && !d.loading
                    && !d.saving
                    && !d.conflict
            })
            .map(|(id, _)| *id)
            .collect();

        for doc in dirty {
            self.save(doc);
        }
    }

    /// After each change: schedules `afterDelay` saves, and saves the editor that lost focus for
    /// `onFocusChange`.
    pub(crate) fn auto_save_check(&mut self) {
        let mode = self.settings.auto_save();

        match mode {
            AutoSave::AfterDelay => {
                let versions: Vec<(DocId, u64)> = self
                    .docs
                    .iter()
                    .filter(|(_, d)| d.path.is_some() && d.editor.is_dirty())
                    .map(|(id, d)| (*id, d.editor.version()))
                    .collect();

                if versions != self.autosave_seen {
                    self.autosave_at = (!versions.is_empty()).then(|| {
                        Instant::now() + Duration::from_millis(self.settings.auto_save_delay())
                    });

                    self.autosave_seen = versions;
                }
            }
            AutoSave::OnFocusChange => {
                let now = (self.active_doc(), self.focus);

                if let Some((Some(doc), _)) = self.last_focus
                    && self.last_focus != Some(now)
                {
                    self.save_dirty(Some(doc));
                }

                self.last_focus = Some(now);
            }
            AutoSave::Off | AutoSave::OnWindowChange => self.autosave_at = None,
        }
    }

    /// The terminal lost focus: `onWindowChange` and `onFocusChange` save everything.
    pub fn window_blurred(&mut self) {
        if matches!(
            self.settings.auto_save(),
            AutoSave::OnWindowChange | AutoSave::OnFocusChange
        ) {
            self.save_dirty(None);
        }
    }
}

/// What a config job reads, for `Job::run`.
pub(crate) fn load_settings_msg(path: &Path, config_dir: Option<&Path>) -> Msg {
    let result = read_settings(path);

    let theme = result
        .as_ref()
        .ok()
        .and_then(Settings::color_theme)
        .and_then(|name| find_theme(config_dir, name));

    Msg::SettingsLoaded { result, theme }
}

/// Reads, edits and writes back one setting, keeping the file's comments.
pub(crate) fn write_setting(path: &Path, key: &str, value: &str) -> Result<(), String> {
    let src = match std::fs::read_to_string(path) {
        Ok(src) => src,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };

    let out = editor_core::jsonc::set_top_level(&src, key, value)?;

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }

    std::fs::write(path, out).map_err(|e| e.to_string())
}
