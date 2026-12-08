//! App state and the dispatcher that routes every key through the keybinding resolver.
//! File I/O, searches and scans happen on other threads; results arrive as messages.

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};

use crossterm::event::{Event, KeyEvent, KeyEventKind};
use editor_core::Rope;
use editor_core::change::diff;
use editor_core::keybinding::{Keymap, Resolution, default_layers};
use editor_core::{
    Buffer, Change, ClipboardData, ContextKeys, Editor, KeyCombo, Registry, SearchRequest,
    SearchResult,
};
use serde_json::json;

use crate::commands;
use crate::explorer::{self, Child, Explorer};
use crate::input::{self, Keyboard};
use crate::layout::{GroupId, Layout};
use crate::quick_input::QuickInput;
use crate::tabs::{DocId, Group};
use crate::watch::{self, Stamp};

pub enum Msg {
    Input(io::Result<Event>),
    Loaded {
        doc: DocId,
        result: io::Result<(Buffer, Stamp)>,
    },
    Saved {
        doc: DocId,
        version: u64,
        result: io::Result<Stamp>,
    },
    Reloaded {
        doc: DocId,
        version: u64,
        result: io::Result<(Buffer, Option<Change>, Stamp)>,
    },
    Searched {
        doc: DocId,
        result: SearchResult,
    },
    /// The system clipboard's text, `None` when it is unavailable.
    ClipboardText(Option<String>),
    Listed {
        dir: PathBuf,
        result: io::Result<Vec<Child>>,
    },
    Scanned(Vec<PathBuf>),
    FsDone {
        op: FsOp,
        result: io::Result<()>,
    },
    /// Watched paths whose modified time or size changed.
    Changed(Vec<(PathBuf, Stamp)>),
}

/// Work a command asks for that happens outside the UI thread or outside the app.
pub enum Effect {
    /// Runs on a background thread; its result comes back as a message.
    Job(Job),
    /// Put text on the system clipboard (and the terminal's, via OSC 52).
    Copy(String),
    /// Read the system clipboard for a paste; the answer comes back as `Msg::ClipboardText`.
    ReadClipboard,
    /// The new list of paths for the file watcher.
    Watch(Vec<PathBuf>),
}

/// Background work. The text it reads is a cheap snapshot (ropes share their nodes).
pub enum Job {
    Load {
        doc: DocId,
        path: PathBuf,
    },
    Save {
        doc: DocId,
        buffer: Buffer,
        path: PathBuf,
        version: u64,
    },
    Reload {
        doc: DocId,
        path: PathBuf,
        old: Rope,
        version: u64,
    },
    Search {
        doc: DocId,
        request: SearchRequest,
    },
    List(PathBuf),
    Scan(PathBuf),
    Fs(FsOp),
}

impl Job {
    pub fn run(self) -> Msg {
        match self {
            Job::Load { doc, path } => Msg::Loaded {
                doc,
                result: Buffer::load(&path).map(|b| (b, watch::stamp(&path))),
            },
            Job::Save {
                doc,
                buffer,
                path,
                version,
            } => Msg::Saved {
                doc,
                version,
                result: buffer.save(&path).map(|()| watch::stamp(&path)),
            },
            Job::Reload {
                doc,
                path,
                old,
                version,
            } => Msg::Reloaded {
                doc,
                version,
                result: Buffer::load(&path).map(|b| {
                    let change = diff(&old, b.text());

                    (b, change, watch::stamp(&path))
                }),
            },
            Job::Search { doc, request } => Msg::Searched {
                doc,
                result: request.run(),
            },
            Job::List(dir) => Msg::Listed {
                result: explorer::list_dir(&dir),
                dir,
            },
            Job::Scan(root) => Msg::Scanned(explorer::scan(&root)),
            Job::Fs(op) => Msg::FsDone {
                result: op.run(),
                op,
            },
        }
    }
}

/// File operations from the explorer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsOp {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf, PathBuf),
    Trash(PathBuf),
    Delete(PathBuf),
}

impl FsOp {
    fn run(&self) -> io::Result<()> {
        use std::fs;

        let make_parent = |path: &Path| match path.parent() {
            Some(parent) => fs::create_dir_all(parent),
            None => Ok(()),
        };

        match self {
            FsOp::NewFile(path) => {
                make_parent(path)?;

                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .map(drop)
            }
            FsOp::NewFolder(path) => {
                make_parent(path)?;

                fs::create_dir(path)
            }
            FsOp::Rename(from, to) => {
                // Allow changing only the case of a name on case-insensitive file systems.
                let same =
                    from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();

                if to.exists() && !same {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "a file or folder with that name already exists",
                    ));
                }

                make_parent(to)?;

                fs::rename(from, to)
            }
            FsOp::Trash(path) => trash::delete(path).map_err(io::Error::other),
            FsOp::Delete(path) => {
                if fs::symlink_metadata(path)?.is_dir() {
                    fs::remove_dir_all(path)
                } else {
                    fs::remove_file(path)
                }
            }
        }
    }
}

/// An open text document: one buffer, shown by one or more tabs.
pub struct Doc {
    pub editor: Editor,
    pub path: Option<PathBuf>,
    /// N in "Untitled-N", for documents without a path.
    pub untitled: u32,
    pub loading: bool,
    pub(crate) saving: bool,
    pub(crate) save_again: bool,
    /// The file as this app last read or wrote it, to tell other programs' changes apart.
    pub(crate) disk: Stamp,
    /// The file changed on disk while this document had unsaved changes.
    pub conflict: bool,
    /// Close the document's tabs once a save succeeds.
    pub(crate) close_after_save: bool,
    /// The user chose not to save: close without asking again.
    pub(crate) discard: bool,
}

impl Doc {
    pub fn new(path: Option<PathBuf>, untitled: u32) -> Self {
        Self {
            editor: Editor::new(Buffer::from_text("")),
            loading: path.is_some(),
            path,
            untitled,
            saving: false,
            save_again: false,
            disk: None,
            conflict: false,
            close_after_save: false,
            discard: false,
        }
    }

    pub fn name(&self) -> String {
        match &self.path {
            Some(path) => path
                .file_name()
                .map_or_else(|| path.to_string_lossy(), |n| n.to_string_lossy())
                .into_owned(),
            None => format!("Untitled-{}", self.untitled),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Editor,
    Explorer,
}

pub struct App {
    pub docs: BTreeMap<DocId, Doc>,
    pub(crate) next_doc: DocId,
    pub(crate) untitled_count: u32,
    pub groups: Vec<Group>,
    pub layout: Layout,
    pub active_group: GroupId,
    pub(crate) next_group: GroupId,
    /// Only the active group is shown.
    pub maximized: bool,
    pub explorer: Explorer,
    pub sidebar_visible: bool,
    pub focus: Focus,
    pub quick_input: Option<QuickInput>,
    pub status: String,
    /// Shown when there is no status message, e.g. about missing keyboard support.
    pub notice: Option<String>,
    pub quit: bool,
    /// Saving everything before quitting.
    pub(crate) quitting: bool,
    /// Tabs to close, each `(doc, view)`, waiting for an answer about unsaved changes.
    pub(crate) closing: VecDeque<(DocId, u64)>,
    /// Ticks on each tab switch, for most-recently-used order.
    pub(crate) clock: u64,
    pub(crate) effects: Vec<Effect>,
    /// What this app copied last, so a paste of the same text keeps VS Code's paste rules.
    pub(crate) clipboard: Option<ClipboardData>,
    /// Searches and clipboard reads in flight. Keys wait until they finish, so they apply in order.
    pub(crate) waiting: usize,
    pub(crate) recently_closed: Vec<PathBuf>,
    /// Files of the open folder that `.gitignore` does not hide, for quick open.
    pub files: Vec<PathBuf>,
    watched: Vec<PathBuf>,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    /// An empty window: one empty editor group, no folder.
    pub fn new() -> Self {
        Self {
            docs: BTreeMap::new(),
            next_doc: 1,
            untitled_count: 0,
            groups: vec![Group::new(1)],
            layout: Layout::new(1),
            active_group: 1,
            next_group: 2,
            maximized: false,
            explorer: Explorer::new(None),
            sidebar_visible: false,
            focus: Focus::Editor,
            quick_input: None,
            status: String::new(),
            notice: None,
            quit: false,
            quitting: false,
            closing: VecDeque::new(),
            clock: 0,
            effects: Vec::new(),
            clipboard: None,
            waiting: 0,
            recently_closed: Vec::new(),
            files: Vec::new(),
            watched: Vec::new(),
        }
    }

    /// A window with one document already loaded from `buffer`. For tests and benchmarks.
    pub fn with_buffer(path: PathBuf, buffer: Buffer) -> Self {
        let mut app = Self::new();

        app.open_file(path, false, true);

        let doc = app.next_doc - 1;

        app.handle(Msg::Loaded {
            doc,
            result: Ok((buffer, None)),
        });

        app.effects.clear();

        app
    }

    /// Work requested since the last call, for the event loop to start.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        self.update_watch();

        std::mem::take(&mut self.effects)
    }

    /// Whether key input must wait for a search or clipboard read to finish.
    pub fn busy(&self) -> bool {
        self.waiting > 0
    }

    pub(crate) fn job(&mut self, job: Job) {
        self.effects.push(Effect::Job(job));
    }

    /// Handles a message other than input.
    pub fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Input(_) => {}
            Msg::Loaded { doc, result } => self.loaded(doc, result),
            Msg::Saved {
                doc,
                version,
                result,
            } => self.saved(doc, version, result),
            Msg::Reloaded {
                doc,
                version,
                result,
            } => self.reloaded(doc, version, result),
            Msg::Searched { doc, result } => {
                self.waiting = self.waiting.saturating_sub(1);

                if let Some(d) = self.docs.get_mut(&doc) {
                    d.editor.apply_search(result);
                }
            }
            Msg::ClipboardText(text) => self.clipboard_text(text),
            Msg::Listed { dir, result } => self.explorer.listed(dir, result),
            Msg::Scanned(files) => self.files = files,
            Msg::FsDone { op, result } => self.fs_done(op, result),
            Msg::Changed(changes) => self.changed_on_disk(changes),
        }
    }

    /// Finishes a paste with the system clipboard's text, or this app's own copy without it.
    fn clipboard_text(&mut self, text: Option<String>) {
        self.waiting = self.waiting.saturating_sub(1);

        let text = text.or_else(|| self.clipboard.as_ref().map(|c| c.text.clone()));

        if let Some(text) = text {
            self.paste(&text);
        }
    }

    /// Pastes text, e.g. from the terminal's bracketed paste, as one undo step.
    pub fn paste(&mut self, text: &str) {
        if let Some(input) = self.quick_input.as_mut().and_then(|q| q.input.as_mut()) {
            let _ = input.paste(&text.replace(['\r', '\n'], ""), None);

            return;
        }

        let clipboard = self.clipboard.clone();

        if let Some(editor) = self.focused_editor()
            && let Err(e) = editor.paste(text, clipboard.as_ref())
        {
            self.status = e;
        }

        self.keep_edited_preview();
    }

    pub(crate) fn copy(&mut self, data: ClipboardData) {
        if data.text.is_empty() {
            return;
        }

        self.effects.push(Effect::Copy(data.text.clone()));

        self.clipboard = Some(data);
    }

    pub fn active_group(&self) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == self.active_group)
    }

    pub(crate) fn active_group_mut(&mut self) -> Option<&mut Group> {
        let id = self.active_group;

        self.groups.iter_mut().find(|g| g.id == id)
    }

    /// The document of the active group's active tab.
    pub fn active_doc(&self) -> Option<DocId> {
        self.active_group()?.active_tab().map(|t| t.doc)
    }

    /// The active tab's editor, switched to the tab's view.
    pub fn active_editor_mut(&mut self) -> Option<&mut Editor> {
        let tab = self.active_group()?.active_tab()?.clone();

        let doc = self.docs.get_mut(&tab.doc)?;

        doc.editor.activate_view(tab.view);

        Some(&mut doc.editor)
    }

    /// The active tab's editor. Its active view is the tab's view after any command or frame.
    pub fn active_editor(&self) -> Option<&Editor> {
        self.docs.get(&self.active_doc()?).map(|d| &d.editor)
    }

    /// Where editing commands go: the quick-input field, or the active editor when it has focus
    /// and its file has loaded.
    pub(crate) fn focused_editor(&mut self) -> Option<&mut Editor> {
        if self.quick_input.is_some() {
            return self.quick_input.as_mut().and_then(|q| q.input.as_mut());
        }

        let doc = self.active_doc()?;

        if self.focus != Focus::Editor || self.docs.get(&doc)?.loading {
            return None;
        }

        self.active_editor_mut()
    }

    /// Context keys for `when` clauses, from the current state.
    pub fn context(&self) -> ContextKeys {
        let mut ctx = ContextKeys::with_platform();

        let quick = self.quick_input.as_ref();

        let text_field = quick.is_some_and(|q| q.input.is_some());

        let editor = self.active_editor();

        let editor_focus = quick.is_none() && self.focus == Focus::Editor && editor.is_some();

        for key in ["editorFocus", "editorTextFocus"] {
            ctx.set(key, editor_focus);
        }

        for key in ["textInputFocus", "inputFocus"] {
            ctx.set(key, editor_focus || text_field);
        }

        if let Some(q) = quick {
            ctx.set("inQuickInput", true);

            ctx.set(
                "quickInputType",
                if q.input.is_some() {
                    "inputBox"
                } else {
                    "quickPick"
                },
            );
        }

        if let Some(editor) = editor {
            let selection = editor.selection();

            ctx.set(
                "editorHasSelection",
                selection.ranges().iter().any(|r| !r.is_empty()),
            );

            ctx.set("editorHasMultipleSelections", selection.ranges().len() > 1);

            ctx.set("editorReadonly", editor.buffer().read_only());

            ctx.set("editorLangId", editor.language().id);
        }

        let group = self.active_group();

        ctx.set(
            "activeEditorGroupEmpty",
            group.is_none_or(|g| g.tabs.is_empty()),
        );

        ctx.set(
            "activeEditorIsPinned",
            group.and_then(Group::active_tab).is_some_and(|t| t.pinned),
        );

        for key in ["multipleEditorGroups", "editorPartMultipleEditorGroups"] {
            ctx.set(key, self.groups.len() > 1);
        }

        ctx.set("editorPartMaximizedEditorGroup", self.maximized);

        for key in [
            "sideBarVisible",
            "explorerViewletVisible",
            "viewContainer.workbench.view.explorer.enabled",
        ] {
            ctx.set(key, self.sidebar_visible || key.starts_with("view"));
        }

        ctx.set(
            "foldersViewVisible",
            self.sidebar_visible && self.explorer.root.is_some(),
        );

        ctx.set("openFolderWorkspaceSupport", true);

        let list_focus = quick.is_none() && self.focus == Focus::Explorer;

        for key in [
            "sideBarFocus",
            "explorerViewletFocus",
            "filesExplorerFocus",
            "listFocus",
        ] {
            ctx.set(key, list_focus);
        }

        if list_focus && let Some(row) = self.explorer.selected() {
            ctx.set("explorerResourceIsFolder", row.is_dir);

            ctx.set("explorerResourceMoveableToTrash", true);

            ctx.set("treeElementCanExpand", row.is_dir && !row.expanded);

            ctx.set("treeElementCanCollapse", row.is_dir && row.expanded);

            ctx.set("treeElementHasChild", row.is_dir && row.expanded);

            ctx.set("treeElementHasParent", row.depth > 0);
        }

        ctx
    }

    /// An edited preview tab stays open, as in VS Code.
    pub(crate) fn keep_edited_preview(&mut self) {
        let Some(doc) = self.active_doc() else {
            return;
        };

        let dirty = self.docs.get(&doc).is_some_and(|d| d.editor.is_dirty());

        if let Some(tab) = self.active_group_mut().and_then(Group::active_tab_mut)
            && dirty
        {
            tab.preview = false;
        }
    }

    /// Sends the watcher the open files and shown folders when they changed.
    fn update_watch(&mut self) {
        let mut paths: Vec<PathBuf> = self
            .docs
            .values()
            .filter_map(|d| d.path.clone())
            .chain(self.explorer.shown_dirs())
            .collect();

        paths.sort();

        paths.dedup();

        if paths != self.watched {
            self.watched = paths.clone();

            self.effects.push(Effect::Watch(paths));
        }
    }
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
            registry: commands::registry(),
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

    pub fn registry(&self) -> &Registry<App> {
        &self.registry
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

                self.run(app, command, args);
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
                    self.run(app, "type", Some(&json!({ "text": text })));
                }
            }
        }
    }

    /// Runs a command by ID, as a key or the command palette would.
    pub fn run(&self, app: &mut App, id: &str, args: Option<&serde_json::Value>) {
        if id != "type" && app.status.ends_with("Waiting for next key of chord...") {
            app.status.clear();
        }

        match self.registry.run(app, id, args) {
            Some(Ok(())) => {}
            Some(Err(e)) => app.status = e,
            None => app.status = format!("Command '{id}' is not implemented yet"),
        }

        app.keep_edited_preview();

        let doc = app.active_doc();

        let search = match app.quick_input.as_mut() {
            Some(_) => None,
            None => app.active_editor_mut().and_then(Editor::take_search),
        };

        if let (Some(request), Some(doc)) = (search, doc) {
            app.waiting += 1;

            app.job(Job::Search { doc, request });
        }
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
    use std::fs;

    use crossterm::event::{KeyCode, KeyModifiers};
    use editor_core::keybinding::parse_rules;

    use super::*;
    use crate::quick_input::Accept;

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    /// Ctrl, or Cmd on macOS: the modifier of the default keymap's common shortcuts.
    fn primary_mod() -> KeyModifiers {
        if cfg!(target_os = "macos") {
            KeyModifiers::SUPER
        } else {
            KeyModifiers::CONTROL
        }
    }

    fn primary(c: char) -> KeyEvent {
        key(KeyCode::Char(c), primary_mod())
    }

    fn ctrl(c: char) -> KeyEvent {
        key(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn char_key(c: char) -> KeyEvent {
        key(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn plain(code: KeyCode) -> KeyEvent {
        key(code, KeyModifiers::NONE)
    }

    fn loaded_app(text: &str) -> App {
        App::with_buffer(PathBuf::from("x.txt"), Buffer::from_text(text))
    }

    fn text(app: &App) -> String {
        app.active_editor()
            .map(|e| e.text().to_string())
            .unwrap_or_default()
    }

    fn save_version(app: &mut App) -> Option<u64> {
        app.take_effects().into_iter().find_map(|e| match e {
            Effect::Job(Job::Save { version, .. }) => Some(version),
            _ => None,
        })
    }

    /// Opens a file whose contents are `contents`, as if read from disk.
    fn open(app: &mut App, name: &str, contents: &str, preview: bool) -> DocId {
        app.open_file(PathBuf::from(name), preview, true);

        let doc = app.active_doc().unwrap();

        app.handle(Msg::Loaded {
            doc,
            result: Ok((Buffer::from_text(contents), None)),
        });

        app.effects.clear();

        doc
    }

    /// Runs the background effects inline, with `clipboard` standing in for the system one.
    fn settle(app: &mut App, clipboard: &mut Option<String>) {
        loop {
            let effects = app.take_effects();

            if effects.is_empty() {
                return;
            }

            for effect in effects {
                match effect {
                    Effect::Job(job) => app.handle(job.run()),
                    Effect::Copy(text) => *clipboard = Some(text),
                    Effect::ReadClipboard => app.handle(Msg::ClipboardText(clipboard.clone())),
                    Effect::Watch(_) => {}
                }
            }
        }
    }

    fn press(d: &mut Dispatcher, app: &mut App, keys: &[KeyEvent]) {
        let mut clipboard = None;

        for &k in keys {
            d.handle_key(app, k);

            settle(app, &mut clipboard);
        }
    }

    fn type_str(d: &mut Dispatcher, app: &mut App, s: &str) {
        for c in s.chars() {
            d.handle_key(app, char_key(c));
        }
    }

    fn tab_names(app: &App) -> Vec<String> {
        app.active_group()
            .map(|g| g.tabs.iter().map(|t| app.docs[&t.doc].name()).collect())
            .unwrap_or_default()
    }

    /// A fresh temporary folder.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tvscode-app-{name}"));

        let _ = fs::remove_dir_all(&dir);

        fs::create_dir_all(&dir).unwrap();

        dir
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

        for event in [char_key('a'), char_key('b'), plain(KeyCode::Left)] {
            d.handle_key(&mut app, event);
        }

        d.handle_key(&mut app, plain(KeyCode::Enter));

        d.handle_key(&mut app, plain(KeyCode::Backspace));

        assert_eq!(text(&app), "ab");

        assert_eq!(app.active_editor().unwrap().selection().primary().head, 1);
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

        assert_eq!(text(&app), "λ");

        d.handle_key(&mut app, ctrl('k'));

        d.handle_key(&mut app, char_key('z'));

        assert!(
            app.status.contains("(Ctrl+K Z) is not a command"),
            "{}",
            app.status
        );

        assert_eq!(text(&app), "λ", "the second key does not type");

        d.handle_key(&mut app, ctrl('k'));

        d.handle_key(&mut app, ctrl('x'));

        assert!(app.status.contains("not implemented"), "{}", app.status);
    }

    #[test]
    fn clean_buffer_quits_at_once() {
        let mut app = loaded_app("x");

        test_keymap().handle_key(&mut app, ctrl('q'));

        assert!(app.quit);
    }

    #[test]
    fn keys_are_ignored_while_loading() {
        let mut app = App::new();

        app.open_file(PathBuf::from("x.txt"), false, true);

        app.effects.clear();

        let mut d = test_keymap();

        d.handle_key(&mut app, char_key('a'));

        d.handle_key(&mut app, ctrl('s'));

        assert!(save_version(&mut app).is_none());

        assert_eq!(text(&app), "");
    }

    #[test]
    fn save_while_saving_saves_again_after() {
        let mut app = loaded_app("");

        let mut d = test_keymap();

        let doc = app.active_doc().unwrap();

        d.handle_key(&mut app, char_key('a'));

        d.handle_key(&mut app, ctrl('s'));

        let first = save_version(&mut app).unwrap();

        d.handle_key(&mut app, char_key('b'));

        d.handle_key(&mut app, ctrl('s'));

        assert!(save_version(&mut app).is_none());

        app.handle(Msg::Saved {
            doc,
            version: first,
            result: Ok(None),
        });

        assert!(
            app.active_editor().unwrap().is_dirty(),
            "edit after the first save is unsaved"
        );

        assert!(save_version(&mut app).is_some_and(|v| v > first));
    }

    #[test]
    fn unreadable_file_clears_the_path() {
        let mut app = App::new();

        app.open_file(PathBuf::from("x.txt"), false, true);

        let doc = app.active_doc().unwrap();

        app.handle(Msg::Loaded {
            doc,
            result: Err(io::Error::from(io::ErrorKind::PermissionDenied)),
        });

        assert!(app.docs[&doc].path.is_none());

        let mut new_file = App::new();

        new_file.open_file(PathBuf::from("x.txt"), false, true);

        let doc = new_file.active_doc().unwrap();

        new_file.handle(Msg::Loaded {
            doc,
            result: Err(io::Error::from(io::ErrorKind::NotFound)),
        });

        assert!(new_file.docs[&doc].path.is_some());
    }

    /// The real default keymap drives the Phase 1 actions.
    #[test]
    fn default_keymap_drives_basic_editing() {
        let mut app = loaded_app("");

        let mut d = Dispatcher::with_defaults();

        for event in [
            char_key('a'),
            plain(KeyCode::Enter),
            char_key('b'),
            key(KeyCode::Left, KeyModifiers::SHIFT),
            plain(KeyCode::Backspace),
            plain(KeyCode::Home),
            plain(KeyCode::Up),
            plain(KeyCode::End),
            plain(KeyCode::Delete),
        ] {
            d.handle_key(&mut app, event);
        }

        assert_eq!(text(&app), "a");

        d.handle_key(&mut app, primary('s'));

        assert!(save_version(&mut app).is_some());
    }

    /// A bracketed paste is one undo step, however many lines it has.
    #[test]
    fn bracketed_paste_undoes_at_once() {
        // An LF file, so the pasted line breaks stay LF on every platform.
        let mut app = loaded_app("x\n");

        let mut d = Dispatcher::with_defaults();

        app.paste("one\ntwo\nthree ");

        assert_eq!(text(&app), "one\ntwo\nthree x\n");

        d.handle_key(&mut app, primary('z'));

        assert_eq!(text(&app), "x\n");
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
            plain(KeyCode::End),
            primary('v'),
        ] {
            d.handle_key(&mut app, event);

            settle(&mut app, &mut clipboard);
        }

        assert_eq!(clipboard.as_deref(), Some("foo\nfoo"));

        assert_eq!(text(&app), "foofoo\nbar foofoo\n");

        assert!(!app.busy());

        d.handle_key(&mut app, primary('z'));

        assert_eq!(text(&app), "foo\nbar foo\n");
    }

    // --- Phase 4 ---

    /// Quit with unsaved changes asks; Escape cancels; "Don't Save" quits.
    #[test]
    fn quit_asks_about_unsaved_changes() {
        let mut app = loaded_app("");

        let mut d = Dispatcher::with_defaults();

        press(&mut d, &mut app, &[char_key('a'), ctrl('q')]);

        assert!(!app.quit);

        assert_eq!(
            app.quick_input.as_ref().map(|q| &q.accept),
            Some(&Accept::Quit)
        );

        // Typing does not reach the editor while the question is open.
        press(&mut d, &mut app, &[char_key('z'), plain(KeyCode::Esc)]);

        assert!(app.quick_input.is_none());

        assert_eq!(text(&app), "a");

        press(
            &mut d,
            &mut app,
            &[ctrl('q'), plain(KeyCode::Down), plain(KeyCode::Enter)],
        );

        assert!(app.quit);
    }

    /// "Save All" saves, then quits once the save is done.
    #[test]
    fn quit_with_save_all_waits_for_the_save() {
        let mut app = loaded_app("");

        let mut d = Dispatcher::with_defaults();

        let doc = app.active_doc().unwrap();

        d.handle_key(&mut app, char_key('a'));

        d.handle_key(&mut app, ctrl('q'));

        d.handle_key(&mut app, plain(KeyCode::Enter));

        let version = save_version(&mut app).unwrap();

        assert!(!app.quit);

        app.handle(Msg::Saved {
            doc,
            version,
            result: Ok(None),
        });

        assert!(app.quit);
    }

    /// Closing a tab with unsaved changes asks; "Don't Save" closes it.
    #[test]
    fn close_asks_about_unsaved_changes() {
        let mut app = App::new();

        let mut d = Dispatcher::with_defaults();

        open(&mut app, "a.txt", "", false);

        open(&mut app, "b.txt", "", false);

        press(&mut d, &mut app, &[char_key('x'), primary('w')]);

        assert_eq!(tab_names(&app), ["a.txt", "b.txt"]);

        assert_eq!(
            app.quick_input.as_ref().map(|q| &q.accept),
            Some(&Accept::Close)
        );

        press(
            &mut d,
            &mut app,
            &[plain(KeyCode::Down), plain(KeyCode::Enter)],
        );

        assert_eq!(tab_names(&app), ["a.txt"]);

        // Clean tabs close without asking; the last group stays, empty.
        press(&mut d, &mut app, &[primary('w')]);

        assert!(app.docs.is_empty());

        assert_eq!(app.groups.len(), 1);

        // Ctrl+Shift+T reopens the most recently closed file.
        d.handle_key(
            &mut app,
            key(KeyCode::Char('T'), primary_mod() | KeyModifiers::SHIFT),
        );

        assert_eq!(tab_names(&app), ["a.txt"]);
    }

    /// Ctrl+\ splits; both groups show one buffer; Ctrl+1 and Ctrl+2 move focus; closing the
    /// last tab of a group closes the group.
    #[test]
    fn split_shares_the_buffer_and_closes_empty_groups() {
        let mut app = loaded_app("ab");

        let mut d = Dispatcher::with_defaults();

        press(&mut d, &mut app, &[primary('\\')]);

        assert_eq!(app.layout.groups().len(), 2);

        let second = app.active_group;

        press(&mut d, &mut app, &[plain(KeyCode::End), char_key('!')]);

        press(&mut d, &mut app, &[primary('1')]);

        assert_ne!(app.active_group, second);

        assert_eq!(text(&app), "ab!");

        // The first view's cursor stayed where it was.
        assert_eq!(app.active_editor().unwrap().selection().primary().head, 0);

        press(&mut d, &mut app, &[primary('2'), primary('w')]);

        assert_eq!(app.groups.len(), 1);

        assert_eq!(text(&app), "ab!");

        assert_eq!(
            app.docs.values().next().map(|d| d.editor.view_count()),
            Some(1)
        );
    }

    /// Ctrl+K Ctrl+\ splits down, not in every direction at once.
    #[test]
    fn split_orthogonal_chord() {
        let mut app = loaded_app("ab");

        let mut d = Dispatcher::with_defaults();

        press(&mut d, &mut app, &[primary('k'), primary('\\')]);

        assert_eq!(app.layout.groups().len(), 2);

        let area = crate::layout::Rect {
            x: 0,
            y: 0,
            width: 80,
            height: 40,
        };

        let rects = app.layout.rects(area);

        assert_eq!(rects[0].1.x, rects[1].1.x, "{rects:?}");
    }

    /// Tab switching and moving with the default keys.
    #[test]
    fn tab_keys() {
        let mut app = App::new();

        let mut d = Dispatcher::with_defaults();

        for name in ["a", "b", "c"] {
            open(&mut app, name, "", false);
        }

        let active = |app: &App| app.docs[&app.active_doc().unwrap()].name();

        press(&mut d, &mut app, &[key(KeyCode::PageUp, primary_mod())]);

        assert_eq!(active(&app), "b");

        press(&mut d, &mut app, &[key(KeyCode::PageDown, primary_mod())]);

        assert_eq!(active(&app), "c");

        // Alt+1 is the first tab (Ctrl+1 on macOS).
        let first = if cfg!(target_os = "macos") {
            ctrl('1')
        } else {
            key(KeyCode::Char('1'), KeyModifiers::ALT)
        };

        press(&mut d, &mut app, &[first]);

        assert_eq!(active(&app), "a");

        // Ctrl+Tab goes back to the previously used tab.
        press(
            &mut d,
            &mut app,
            &[key(KeyCode::Tab, KeyModifiers::CONTROL)],
        );

        assert_eq!(active(&app), "c");

        app.activate_tab(0);

        press(
            &mut d,
            &mut app,
            &[key(KeyCode::PageDown, primary_mod() | KeyModifiers::SHIFT)],
        );

        assert_eq!(tab_names(&app), ["b", "a", "c"]);
    }

    /// A preview tab is replaced by the next preview, and kept once edited.
    #[test]
    fn preview_tabs() {
        let mut app = App::new();

        let mut d = Dispatcher::with_defaults();

        open(&mut app, "a", "", true);

        open(&mut app, "b", "", true);

        assert_eq!(tab_names(&app), ["b"]);

        assert_eq!(app.docs.len(), 1, "the replaced document is closed");

        d.handle_key(&mut app, char_key('x'));

        open(&mut app, "c", "", true);

        assert_eq!(tab_names(&app), ["b", "c"]);
    }

    /// Untitled files ask for a name on save; the name is relative to the open folder.
    #[test]
    fn save_as_writes_the_file() {
        let dir = temp_dir("save-as");

        let mut app = App::new();

        app.open_folder(dir.clone());

        app.new_untitled();

        let mut d = Dispatcher::with_defaults();

        type_str(&mut d, &mut app, "hi");

        press(&mut d, &mut app, &[primary('s')]);

        let q = app.quick_input.as_ref().unwrap();

        assert_eq!(q.value(), dir.join("Untitled-1").to_string_lossy());

        // The name is selected, so typing replaces it.
        type_str(&mut d, &mut app, "note.txt");

        press(&mut d, &mut app, &[plain(KeyCode::Enter)]);

        assert_eq!(fs::read_to_string(dir.join("note.txt")).unwrap(), "hi");

        assert_eq!(tab_names(&app), ["note.txt"]);

        assert!(!app.active_editor().unwrap().is_dirty());

        let _ = fs::remove_dir_all(&dir);
    }

    /// The explorer: focus, move, expand, open, new file, rename and delete.
    #[test]
    fn explorer_keys() {
        let dir = temp_dir("explorer");

        fs::create_dir_all(dir.join("src")).unwrap();

        fs::write(dir.join("src/lib.rs"), "fn x() {}\n").unwrap();

        fs::write(dir.join("readme.md"), "hello\n").unwrap();

        let mut app = App::new();

        let mut d = Dispatcher::with_defaults();

        app.open_folder(dir.clone());

        settle(&mut app, &mut None);

        assert_eq!(app.focus, Focus::Explorer);

        assert_eq!(app.files.len(), 2);

        // Right expands `src`; Down, Enter opens lib.rs and focuses the editor.
        press(
            &mut d,
            &mut app,
            &[
                plain(KeyCode::Right),
                plain(KeyCode::Down),
                plain(KeyCode::Enter),
            ],
        );

        assert_eq!(tab_names(&app), ["lib.rs"]);

        assert_eq!(app.focus, Focus::Editor);

        assert_eq!(text(&app), "fn x() {}\n");

        // Ctrl+Shift+E goes back to the explorer; F2 renames lib.rs and its open document.
        press(
            &mut d,
            &mut app,
            &[
                key(KeyCode::Char('E'), primary_mod() | KeyModifiers::SHIFT),
                plain(KeyCode::F(2)),
            ],
        );

        type_str(&mut d, &mut app, "main");

        press(&mut d, &mut app, &[plain(KeyCode::Enter)]);

        assert!(dir.join("src/main.rs").exists());

        assert_eq!(tab_names(&app), ["main.rs"]);

        assert_eq!(
            app.explorer.selected().map(|r| r.name).as_deref(),
            Some("main.rs")
        );

        // A new file goes in the selected file's folder and opens.
        app.prompt_new(false);

        type_str(&mut d, &mut app, "new.rs");

        press(&mut d, &mut app, &[plain(KeyCode::Enter)]);

        assert!(dir.join("src/new.rs").exists());

        assert_eq!(tab_names(&app), ["main.rs", "new.rs"]);

        // Delete asks to move to the trash; Shift+Delete deletes for good after asking.
        app.focus = Focus::Explorer;

        app.explorer.select_path(&dir.join("readme.md"));

        press(&mut d, &mut app, &[plain(KeyCode::Delete)]);

        assert_eq!(
            app.quick_input.as_ref().and_then(QuickInput::choice),
            Some("Move to Trash")
        );

        press(
            &mut d,
            &mut app,
            &[
                plain(KeyCode::Esc),
                key(KeyCode::Delete, KeyModifiers::SHIFT),
                plain(KeyCode::Enter),
            ],
        );

        assert!(!dir.join("readme.md").exists());

        assert!(
            (0..app.explorer.len())
                .all(|i| app.explorer.row(i).is_some_and(|r| r.name != "readme.md"))
        );

        // Ctrl+B hides the side bar and returns focus to the editor.
        press(&mut d, &mut app, &[primary('b')]);

        assert!(!app.sidebar_visible);

        assert_eq!(app.focus, Focus::Editor);

        let _ = fs::remove_dir_all(&dir);
    }

    /// A clean document follows the file on disk; an edited one is flagged and asks before
    /// overwriting.
    #[test]
    fn external_changes() {
        let dir = temp_dir("watch");

        let path = dir.join("a.txt");

        fs::write(&path, "one\n").unwrap();

        let mut app = App::new();

        app.open_file(path.clone(), false, true);

        settle(&mut app, &mut None);

        fs::write(&path, "one\ntwo\n").unwrap();

        app.handle(Msg::Changed(vec![(path.clone(), watch::stamp(&path))]));

        settle(&mut app, &mut None);

        assert_eq!(text(&app), "one\ntwo\n");

        assert!(!app.active_editor().unwrap().is_dirty());

        let mut d = Dispatcher::with_defaults();

        d.handle_key(&mut app, char_key('x'));

        fs::write(&path, "three\n").unwrap();

        app.handle(Msg::Changed(vec![(path.clone(), watch::stamp(&path))]));

        settle(&mut app, &mut None);

        assert_eq!(text(&app), "xone\ntwo\n", "unsaved edits are kept");

        press(&mut d, &mut app, &[primary('s')]);

        assert_eq!(
            app.quick_input.as_ref().map(|q| &q.accept),
            Some(&Accept::Overwrite(app.active_doc().unwrap()))
        );

        press(&mut d, &mut app, &[plain(KeyCode::Enter)]);

        assert_eq!(fs::read_to_string(&path).unwrap(), "xone\ntwo\n");

        let _ = fs::remove_dir_all(&dir);
    }

    /// Every split, group and tab command bound in the default keymap is implemented, apart
    /// from the ones that need later phases.
    #[test]
    fn default_split_and_tab_bindings_are_implemented() {
        let d = Dispatcher::with_defaults();

        let later = [
            // Pickers and navigation history: Phase 5.
            "workbench.action.showAllEditors",
            "workbench.action.navigateBack",
            "workbench.action.navigateForward",
            "workbench.action.navigateToLastEditLocation",
            // Two sides of one editor in a single group.
            "workbench.action.splitEditorInGroup",
            "workbench.action.joinEditorInGroup",
        ];

        let missing: Vec<&str> = d
            .keymap()
            .bindings()
            .iter()
            .map(|b| b.command.as_str())
            .filter(|c| {
                // Not terminal, chat or other views' commands.
                let workbench = c
                    .strip_prefix("workbench.action.")
                    .is_some_and(|rest| !rest.contains('.'));

                let about_editors = [
                    "Editor",
                    "Group",
                    "split",
                    "closeActive",
                    "nextEditor",
                    "previousEditor",
                ]
                .iter()
                .any(|w| c.contains(w));

                workbench && about_editors
            })
            .filter(|c| {
                !c.contains("Modal") && !c.contains("compareEditor") && !c.contains("Dictation")
            })
            .filter(|c| !c.contains("NewWindow") && !c.contains("quickOpenNavigate"))
            .filter(|c| !later.contains(c) && !d.registry().contains(c))
            .collect();

        assert!(missing.is_empty(), "{missing:?}");
    }
}
