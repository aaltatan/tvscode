//! App state, its commands, and the dispatcher that routes every key through the keybinding
//! resolver. File I/O happens on other threads; results arrive as messages.

use std::io;
use std::path::PathBuf;

use crossterm::event::{Event, KeyEvent, KeyEventKind};
use editor_core::command::register_editor_commands;
use editor_core::keybinding::{Keymap, Resolution, default_layers};
use editor_core::{
    Buffer, ClipboardData, ContextKeys, Editor, KeyCombo, Registry, SearchRequest, SearchResult,
    language,
};
use serde_json::json;

use crate::input::{self, Keyboard};

pub enum Msg {
    Input(io::Result<Event>),
    Loaded(io::Result<Buffer>),
    Saved {
        version: u64,
        result: io::Result<()>,
    },
    Searched(SearchResult),
    /// The system clipboard's text, `None` when it is unavailable.
    ClipboardText(Option<String>),
}

/// Work a command asks for that happens outside the UI thread or outside the app.
pub enum Effect {
    Save(SaveJob),
    Search(SearchRequest),
    /// Put text on the system clipboard (and the terminal's, via OSC 52).
    Copy(String),
    /// Read the system clipboard for a paste; the answer comes back as `Msg::ClipboardText`.
    ReadClipboard,
}

/// A save to run off the UI thread. The buffer is a cheap snapshot (the rope is shared).
pub struct SaveJob {
    buffer: Buffer,
    path: PathBuf,
    pub version: u64,
}

impl SaveJob {
    pub fn run(self) -> Msg {
        Msg::Saved {
            version: self.version,
            result: self.buffer.save(&self.path),
        }
    }
}

const SAVE: &str = "workbench.action.files.save";

const QUIT: &str = "workbench.action.quit";

/// In a terminal there is one window, so closing it quits.
const CLOSE_WINDOW: &str = "workbench.action.closeWindow";

pub struct App {
    pub editor: Editor,
    pub path: Option<PathBuf>,
    pub status: String,
    /// Shown when there is no status message, e.g. about missing keyboard support.
    pub notice: Option<String>,
    pub quit: bool,
    loading: bool,
    quit_armed: bool,
    saving: bool,
    save_again: bool,
    effects: Vec<Effect>,
    /// What this app copied last, so a paste of the same text keeps VS Code's paste rules.
    clipboard: Option<ClipboardData>,
    /// Searches and clipboard reads in flight. Keys wait until they finish, so they apply in order.
    waiting: usize,
}

impl App {
    pub fn new(path: Option<PathBuf>) -> Self {
        let loading = path.is_some();

        Self {
            editor: Editor::new(Buffer::from_text("")),
            path,
            status: if loading {
                "Loading…".into()
            } else {
                String::new()
            },
            notice: None,
            quit: false,
            loading,
            quit_armed: false,
            saving: false,
            save_again: false,
            effects: Vec::new(),
            clipboard: None,
            waiting: 0,
        }
    }

    /// Work requested since the last call, for the event loop to start.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// Whether key input must wait for a search or clipboard read to finish.
    pub fn busy(&self) -> bool {
        self.waiting > 0
    }

    pub fn searched(&mut self, result: SearchResult) {
        self.waiting = self.waiting.saturating_sub(1);

        self.editor.apply_search(result);
    }

    /// Finishes a paste with the system clipboard's text, or this app's own copy without it.
    pub fn clipboard_text(&mut self, text: Option<String>) {
        self.waiting = self.waiting.saturating_sub(1);

        let text = text.or_else(|| self.clipboard.as_ref().map(|c| c.text.clone()));

        if let Some(text) = text {
            self.paste(&text);
        }
    }

    /// Pastes text, e.g. from the terminal's bracketed paste, as one undo step.
    pub fn paste(&mut self, text: &str) {
        if self.loading {
            return;
        }

        if let Err(e) = self.editor.paste(text, self.clipboard.as_ref()) {
            self.status = e;
        }
    }

    fn copy(&mut self, data: ClipboardData) {
        if data.text.is_empty() {
            return;
        }

        self.effects.push(Effect::Copy(data.text.clone()));

        self.clipboard = Some(data);
    }

    pub fn loaded(&mut self, result: io::Result<Buffer>) {
        self.loading = false;

        self.status.clear();

        match result {
            Ok(buffer) => {
                if buffer.read_only() {
                    self.status = "Not valid UTF-8: opened read-only".into();
                }

                self.editor = Editor::new(buffer);

                if let Some(path) = &self.path {
                    self.editor.set_language(language::from_path(path));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.status = "New file".into(),
            Err(e) => {
                self.status = format!("Cannot open file: {e}");

                // Never save over something that could not be read.
                self.path = None;
            }
        }
    }

    pub fn saved(&mut self, version: u64, result: io::Result<()>) {
        self.saving = false;

        match result {
            Ok(()) => {
                self.editor.mark_saved(version);

                self.status = "Saved".into();
            }
            Err(e) => self.status = format!("Save failed: {e}"),
        }

        if std::mem::take(&mut self.save_again) {
            self.save();
        }
    }

    /// Context keys for `when` clauses, from the current state.
    pub fn context(&self) -> ContextKeys {
        let mut ctx = ContextKeys::with_platform();

        let selection = self.editor.selection();

        for key in [
            "editorFocus",
            "editorTextFocus",
            "textInputFocus",
            "inputFocus",
        ] {
            ctx.set(key, true);
        }

        ctx.set(
            "editorHasSelection",
            selection.ranges().iter().any(|r| !r.is_empty()),
        );

        ctx.set("editorHasMultipleSelections", selection.ranges().len() > 1);

        ctx.set("editorReadonly", self.editor.buffer().read_only());

        ctx.set("editorLangId", self.editor.language().id);

        ctx
    }

    fn save(&mut self) {
        if self.loading {
            return;
        }

        let Some(path) = self.path.clone() else {
            self.status = "No file name. Start with a path: tvscode <file>".into();

            return;
        };

        if self.editor.buffer().read_only() {
            self.status = "Read-only: the file is not valid UTF-8".into();

            return;
        }

        if self.saving {
            self.save_again = true;

            return;
        }

        self.saving = true;

        self.status = "Saving…".into();

        // Edits after this point form a new version, so the saved one stays identifiable.
        self.editor.push_undo_stop();

        self.effects.push(Effect::Save(SaveJob {
            buffer: self.editor.buffer().clone(),
            path,
            version: self.editor.version(),
        }));
    }

    fn request_quit(&mut self) {
        if !self.editor.is_dirty() || self.quit_armed {
            self.quit = true;

            return;
        }

        self.quit_armed = true;

        self.status = "Unsaved changes. Run Quit again to quit without saving.".into();
    }
}

/// All commands the app implements.
pub fn registry() -> Registry<App> {
    let mut registry = Registry::default();

    register_editor_commands(&mut registry, |app: &mut App| -> &mut Editor {
        &mut app.editor
    });

    registry.register(SAVE, |app, _| {
        app.save();

        Ok(())
    });

    for id in [QUIT, CLOSE_WINDOW] {
        registry.register(id, |app, _| {
            app.request_quit();

            Ok(())
        });
    }

    registry.register("editor.action.clipboardCopyAction", |app, _| {
        let data = app.editor.copy();

        app.copy(data);

        Ok(())
    });

    registry.register("editor.action.clipboardCutAction", |app, _| {
        let data = app.editor.cut()?;

        app.copy(data);

        Ok(())
    });

    registry.register("editor.action.clipboardPasteAction", |app, _| {
        app.waiting += 1;

        app.effects.push(Effect::ReadClipboard);

        Ok(())
    });

    registry
}

/// Routes key events through the keybinding resolver to commands. No key is handled elsewhere.
pub struct Dispatcher {
    registry: Registry<App>,
    keymap: Keymap,
    pending: Vec<KeyCombo>,
}

impl Dispatcher {
    pub fn new(keymap: Keymap) -> Self {
        Self {
            registry: registry(),
            keymap,
            pending: Vec::new(),
        }
    }

    /// VS Code's defaults for this platform plus tvscode's additions.
    pub fn with_defaults() -> Self {
        Self::new(Keymap::new(default_layers()))
    }

    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    /// Default bindings the terminal cannot deliver.
    pub fn unavailable(&self, keyboard: Keyboard) -> usize {
        self.keymap
            .bindings()
            .iter()
            .filter(|b| {
                b.keys
                    .iter()
                    .flatten()
                    .any(|combo| !keyboard.can_send(combo))
            })
            .count()
    }

    pub fn handle_key(&mut self, app: &mut App, event: KeyEvent) {
        if event.kind == KeyEventKind::Release {
            return;
        }

        let Some(press) = input::translate(&event) else {
            return;
        };

        self.pending.push(press.combo);

        let ctx = app.context();

        match self.keymap.resolve(&self.pending, &ctx) {
            Resolution::Pending => {
                app.status = format!(
                    "({}) was pressed. Waiting for next key of chord...",
                    chord_label(&self.pending)
                );
            }
            Resolution::Command { command, args } => {
                self.pending.clear();

                run(&self.registry, app, command, args);
            }
            Resolution::NoMatch if self.pending.len() > 1 => {
                app.status = format!(
                    "The key combination ({}) is not a command.",
                    chord_label(&self.pending)
                );

                self.pending.clear();
            }
            // Unbound keys that produce text type it, like VS Code's editor input.
            Resolution::NoMatch => {
                self.pending.clear();

                if let Some(text) = press.text {
                    run(&self.registry, app, "type", Some(&json!({ "text": text })));
                }
            }
        }
    }
}

fn run(registry: &Registry<App>, app: &mut App, id: &str, args: Option<&serde_json::Value>) {
    if id != QUIT && id != CLOSE_WINDOW {
        app.quit_armed = false;
    }

    if app.loading && id != SAVE && id != QUIT && id != CLOSE_WINDOW {
        return;
    }

    match registry.run(app, id, args) {
        Some(Ok(())) => {}
        Some(Err(e)) => app.status = e,
        None => app.status = format!("Command '{id}' is not implemented yet"),
    }

    if let Some(search) = app.editor.take_search() {
        app.waiting += 1;

        app.effects.push(Effect::Search(search));
    }
}

fn chord_label(keys: &[KeyCombo]) -> String {
    keys.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};
    use editor_core::keybinding::parse_rules;

    use super::*;

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    /// Ctrl, or Cmd on macOS: the modifier of the default keymap's common shortcuts.
    fn primary(c: char) -> KeyEvent {
        let m = if cfg!(target_os = "macos") {
            KeyModifiers::SUPER
        } else {
            KeyModifiers::CONTROL
        };

        key(KeyCode::Char(c), m)
    }

    fn ctrl(c: char) -> KeyEvent {
        key(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn char_key(c: char) -> KeyEvent {
        key(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn save_version(app: &mut App) -> Option<u64> {
        app.take_effects().into_iter().find_map(|e| match e {
            Effect::Save(job) => Some(job.version),
            _ => None,
        })
    }

    fn loaded_app(text: &str) -> App {
        let mut app = App::new(Some(PathBuf::from("x.txt")));

        app.loaded(Ok(Buffer::from_text(text)));

        app
    }

    fn test_keymap() -> Dispatcher {
        let (rules, errors) = parse_rules(
            r#"[
                { "key": "ctrl+q", "command": "workbench.action.quit" },
                { "key": "ctrl+s", "command": "workbench.action.files.save" },
                { "key": "left", "command": "cursorLeft", "when": "textInputFocus" },
                { "key": "backspace", "command": "deleteLeft", "when": "textInputFocus && !editorReadonly" },
                { "key": "ctrl+k ctrl+x", "command": "editor.action.formatDocument" },
                { "key": "ctrl+k ctrl+l", "command": "type", "args": { "text": "λ" } },
                { "key": "tab", "command": "tab" },
            ]"#,
        );

        assert!(errors.is_empty(), "{errors:?}");

        Dispatcher::new(Keymap::new([rules]))
    }

    #[test]
    fn keys_run_commands_and_unbound_keys_type() {
        let mut app = loaded_app("");

        let mut d = test_keymap();

        for event in [
            char_key('a'),
            char_key('b'),
            key(KeyCode::Left, KeyModifiers::NONE),
        ] {
            d.handle_key(&mut app, event);
        }

        d.handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE));

        d.handle_key(&mut app, key(KeyCode::Backspace, KeyModifiers::NONE));

        assert_eq!(app.editor.text().to_string(), "ab");

        assert_eq!(app.editor.selection().primary().head, 1);
    }

    #[test]
    fn chords() {
        let mut app = loaded_app("");

        let mut d = test_keymap();

        d.handle_key(&mut app, ctrl('k'));

        assert!(
            app.status.contains("(Ctrl+K) was pressed"),
            "{}",
            app.status
        );

        d.handle_key(&mut app, ctrl('l'));

        assert_eq!(app.editor.text().to_string(), "λ");

        d.handle_key(&mut app, ctrl('k'));

        d.handle_key(&mut app, char_key('z'));

        assert!(
            app.status.contains("(Ctrl+K Z) is not a command"),
            "{}",
            app.status
        );

        assert_eq!(
            app.editor.text().to_string(),
            "λ",
            "the second key does not type"
        );

        d.handle_key(&mut app, ctrl('k'));

        d.handle_key(&mut app, ctrl('x'));

        assert!(app.status.contains("not implemented"), "{}", app.status);
    }

    #[test]
    fn quit_with_unsaved_changes_needs_a_second_press() {
        let mut app = loaded_app("");

        let mut d = test_keymap();

        d.handle_key(&mut app, char_key('a'));

        d.handle_key(&mut app, ctrl('q'));

        assert!(!app.quit);

        // Another command disarms.
        d.handle_key(&mut app, key(KeyCode::Left, KeyModifiers::NONE));

        d.handle_key(&mut app, ctrl('q'));

        assert!(!app.quit);

        d.handle_key(&mut app, ctrl('q'));

        assert!(app.quit);
    }

    #[test]
    fn clean_buffer_quits_at_once() {
        let mut app = loaded_app("x");

        test_keymap().handle_key(&mut app, ctrl('q'));

        assert!(app.quit);
    }

    #[test]
    fn keys_are_ignored_while_loading() {
        let mut app = App::new(Some(PathBuf::from("x.txt")));

        let mut d = test_keymap();

        d.handle_key(&mut app, char_key('a'));

        d.handle_key(&mut app, ctrl('s'));

        assert!(save_version(&mut app).is_none());

        assert_eq!(app.editor.text().len_chars(), 0);
    }

    #[test]
    fn save_while_saving_saves_again_after() {
        let mut app = loaded_app("");

        let mut d = test_keymap();

        d.handle_key(&mut app, char_key('a'));

        d.handle_key(&mut app, ctrl('s'));

        assert!(save_version(&mut app).is_some());

        d.handle_key(&mut app, char_key('b'));

        d.handle_key(&mut app, ctrl('s'));

        assert!(save_version(&mut app).is_none());

        app.saved(1, Ok(()));

        assert!(
            app.editor.is_dirty(),
            "edit after the first save is unsaved"
        );

        assert_eq!(save_version(&mut app), Some(2));
    }

    #[test]
    fn unreadable_file_clears_the_path() {
        let mut app = App::new(Some(PathBuf::from("x.txt")));

        app.loaded(Err(io::Error::from(io::ErrorKind::PermissionDenied)));

        assert!(app.path.is_none());

        let mut new_file = App::new(Some(PathBuf::from("x.txt")));

        new_file.loaded(Err(io::Error::from(io::ErrorKind::NotFound)));

        assert!(new_file.path.is_some());
    }

    /// The real default keymap drives the Phase 1 actions.
    #[test]
    fn default_keymap_drives_basic_editing() {
        let mut app = loaded_app("");

        let mut d = Dispatcher::with_defaults();

        for event in [
            char_key('a'),
            key(KeyCode::Enter, KeyModifiers::NONE),
            char_key('b'),
            key(KeyCode::Left, KeyModifiers::SHIFT),
            key(KeyCode::Backspace, KeyModifiers::NONE),
            key(KeyCode::Home, KeyModifiers::NONE),
            key(KeyCode::Up, KeyModifiers::NONE),
            key(KeyCode::End, KeyModifiers::NONE),
            key(KeyCode::Delete, KeyModifiers::NONE),
        ] {
            d.handle_key(&mut app, event);
        }

        assert_eq!(app.editor.text().to_string(), "a");

        d.handle_key(&mut app, primary('s'));

        assert!(save_version(&mut app).is_some());

        d.handle_key(&mut app, ctrl('q'));

        d.handle_key(&mut app, ctrl('q'));

        assert!(app.quit);
    }

    /// Runs the background effects inline, with `clipboard` standing in for the system one.
    fn settle(app: &mut App, clipboard: &mut Option<String>) {
        while !app.effects.is_empty() {
            for effect in app.take_effects() {
                match effect {
                    Effect::Search(request) => app.searched(request.run()),
                    Effect::Copy(text) => *clipboard = Some(text),
                    Effect::ReadClipboard => app.clipboard_text(clipboard.clone()),
                    Effect::Save(_) => {}
                }
            }
        }
    }

    /// A bracketed paste is one undo step, however many lines it has.
    #[test]
    fn bracketed_paste_undoes_at_once() {
        // An LF file, so the pasted line breaks stay LF on every platform.
        let mut app = loaded_app("x\n");

        let mut d = Dispatcher::with_defaults();

        app.paste("one\ntwo\nthree ");

        assert_eq!(app.editor.text().to_string(), "one\ntwo\nthree x\n");

        d.handle_key(&mut app, primary('z'));

        assert_eq!(app.editor.text().to_string(), "x\n");
    }

    /// Ctrl+D twice, copy, End, paste spreads one part per cursor, and undo restores the text.
    #[test]
    fn default_keymap_multi_cursor_clipboard() {
        let mut app = loaded_app("foo\nbar foo\n");

        let mut d = Dispatcher::with_defaults();

        let mut clipboard = None;

        for event in [
            primary('d'),
            primary('d'),
            primary('c'),
            key(KeyCode::End, KeyModifiers::NONE),
            primary('v'),
        ] {
            d.handle_key(&mut app, event);

            settle(&mut app, &mut clipboard);
        }

        assert_eq!(clipboard.as_deref(), Some("foo\nfoo"));

        assert_eq!(app.editor.text().to_string(), "foofoo\nbar foofoo\n");

        assert!(!app.busy());

        d.handle_key(&mut app, primary('z'));

        assert_eq!(app.editor.text().to_string(), "foo\nbar foo\n");
    }
}
