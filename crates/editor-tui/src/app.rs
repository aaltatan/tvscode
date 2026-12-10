//! App state and the dispatcher that routes every key through the keybinding resolver.
//! File I/O, searches and scans happen on other threads; results arrive as messages.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use crossterm::event::{Event, KeyEvent, KeyEventKind};
use editor_core::Rope;
use editor_core::change::diff;
use editor_core::keybinding::{Keymap, Resolution, default_layers};
use editor_core::search::{self as text_search, Query};
use editor_core::syntax::{SyntaxRequest, SyntaxResult};
use editor_core::{
    Buffer, Change, ClipboardData, ContextKeys, Editor, KeyCombo, Registry, SearchRequest,
    SearchResult,
};
use ignore::overrides::Override;
use serde_json::json;

use crate::commands;
use crate::config;
use crate::explorer::{self, Child, Explorer};
use crate::find::{self, Field, FindWidget};
use crate::input::{self, Keyboard};
use crate::layout::{GroupId, Layout};
use crate::picker::{Entry, Picker};
use crate::quick_input::QuickInput;
use crate::search_view::{self, FileMatches, Params, SearchView};
use crate::state;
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
    /// Matches for the find widget; `None` when cancelled.
    Found {
        doc: DocId,
        version: u64,
        query: Query,
        result: Option<(Vec<(usize, usize)>, bool)>,
    },
    /// Changes for a replace-all in one document.
    Replaced {
        doc: DocId,
        version: u64,
        changes: Option<Vec<Change>>,
        save: bool,
    },
    /// One file's matches from a search across files.
    SearchFile {
        generation: u64,
        file: FileMatches,
    },
    SearchDone {
        generation: u64,
        result: Result<bool, String>,
    },
    /// Matches replaced in files that were not open, and the errors.
    ReplacedFiles {
        count: usize,
        errors: Vec<String>,
    },
    RecentLoaded {
        key: String,
        files: Vec<PathBuf>,
    },
    /// The symbols of a document, for Go to Symbol.
    Symbols {
        doc: DocId,
        symbols: Vec<editor_core::syntax::Symbol>,
    },
    /// User theme files: names and paths.
    Themes(Vec<(String, PathBuf)>),
    ThemeLoaded(Result<editor_core::theme::Theme, String>),
    /// A parse and highlight finished (or its viewport-first part).
    Syntax {
        doc: DocId,
        result: SyntaxResult,
    },
    /// `settings.json` and the theme it names.
    SettingsLoaded {
        result: Result<editor_core::settings::Settings, String>,
        theme: Option<Result<editor_core::theme::Theme, String>>,
    },
    /// The user's `keybindings.json`, for the dispatcher, and its errors.
    Keybindings {
        rules: Vec<editor_core::Rule>,
        errors: Vec<String>,
    },
    SettingWritten(Result<(), String>),
    /// The session and hot-exit backups were written; quitting goes on.
    SessionSaved(io::Result<()>),
    /// A hot-exit backup's text, for a restored document.
    BackupLoaded {
        doc: DocId,
        result: io::Result<Buffer>,
    },
    /// A language server said something, or exited.
    Lsp {
        server: crate::lsp::ServerId,
        generation: u64,
        event: crate::lsp::Event,
    },
    /// Lines of files that are not open, for the References view.
    LinesRead {
        generation: u64,
        lines: Vec<(PathBuf, u32, String)>,
    },
    /// A workspace edit changed files that are not open.
    EditedFiles {
        count: usize,
        errors: Vec<String>,
    },
    /// The picker's matcher has new results.
    Tick,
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
    /// A folder for the explorer, without what `files.exclude` hides.
    List(PathBuf, Override),
    Scan(PathBuf, Override),
    Fs(FsOp),
    Find {
        doc: DocId,
        version: u64,
        text: Rope,
        query: Query,
        cancel: Arc<AtomicBool>,
    },
    ReplaceAll {
        doc: DocId,
        version: u64,
        text: Rope,
        query: Query,
        replace: String,
        preserve_case: bool,
        save: bool,
    },
    /// Streams `Msg::SearchFile` for each file with matches, then ends with `Msg::SearchDone`.
    SearchFiles {
        generation: u64,
        root: PathBuf,
        params: Params,
        /// `files.exclude`.
        exclude: Vec<String>,
        cancel: Arc<AtomicBool>,
    },
    ReplaceFiles {
        paths: Vec<PathBuf>,
        query: Query,
        replace: String,
        preserve_case: bool,
    },
    LoadRecent {
        file: PathBuf,
        key: String,
    },
    Syntax {
        doc: DocId,
        request: SyntaxRequest,
    },
    Symbols {
        doc: DocId,
        language: &'static str,
        tree: editor_core::syntax::Tree,
        text: Rope,
    },
    ListThemes(PathBuf),
    LoadSettings {
        path: PathBuf,
        config_dir: Option<PathBuf>,
    },
    LoadKeybindings(PathBuf),
    SaveSession(crate::session::SessionWrite),
    LoadBackup {
        doc: DocId,
        path: PathBuf,
    },
    WriteSetting {
        path: PathBuf,
        key: String,
        value: String,
    },
    LoadTheme(PathBuf),
    /// A language server process; runs until it exits.
    Server(crate::lsp::Launch),
    ReadLines {
        generation: u64,
        wanted: Vec<(PathBuf, Vec<u32>)>,
    },
    /// Text edits from a server for files that are not open.
    EditFiles {
        files: Vec<(PathBuf, Vec<serde_json::Value>)>,
        encoding: editor_core::lsp::Encoding,
    },
    SaveRecent {
        file: PathBuf,
        key: String,
        files: Vec<PathBuf>,
    },
}

impl Job {
    /// Runs the job. Jobs that stream results send them through `partial` as they go.
    pub fn run(self, partial: &(dyn Fn(Msg) + Sync)) -> Msg {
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
            Job::List(dir, excludes) => Msg::Listed {
                result: explorer::list_dir(&dir, &excludes),
                dir,
            },
            Job::Scan(root, excludes) => Msg::Scanned(explorer::scan(&root, &excludes)),
            Job::Fs(op) => Msg::FsDone {
                result: op.run(),
                op,
            },
            Job::Find {
                doc,
                version,
                text,
                query,
                cancel,
            } => Msg::Found {
                result: text_search::find_limited(&text, &query, find::MATCH_LIMIT, &cancel),
                doc,
                version,
                query,
            },
            Job::ReplaceAll {
                doc,
                version,
                text,
                query,
                replace,
                preserve_case,
                save,
            } => Msg::Replaced {
                doc,
                version,
                changes: text_search::replace_all(
                    &text,
                    &query,
                    &replace,
                    preserve_case,
                    &AtomicBool::new(false),
                ),
                save,
            },
            Job::SearchFiles {
                generation,
                root,
                params,
                exclude,
                cancel,
            } => Msg::SearchDone {
                generation,
                result: search_view::search_files(&root, &params, &exclude, &cancel, &|file| {
                    partial(Msg::SearchFile { generation, file });
                }),
            },
            Job::ReplaceFiles {
                paths,
                query,
                replace,
                preserve_case,
            } => {
                let mut count = 0;

                let mut errors = Vec::new();

                for path in paths {
                    match search_view::replace_in_file(&path, &query, &replace, preserve_case) {
                        Ok(n) => count += n,
                        Err(e) => errors.push(format!("{}: {e}", path.display())),
                    }
                }

                Msg::ReplacedFiles { count, errors }
            }
            Job::Symbols {
                doc,
                language,
                tree,
                text,
            } => Msg::Symbols {
                doc,
                symbols: editor_core::syntax::symbols(language, &tree, &text),
            },
            Job::ListThemes(dir) => Msg::Themes(state::list_themes(&dir)),
            Job::LoadTheme(path) => Msg::ThemeLoaded(state::load_theme(&path)),
            Job::Server(launch) => launch.run(partial),
            Job::ReadLines { generation, wanted } => Msg::LinesRead {
                generation,
                lines: crate::locations::read_lines(wanted),
            },
            Job::EditFiles { files, encoding } => edit_files(files, encoding),
            Job::LoadSettings { path, config_dir } => {
                config::load_settings_msg(&path, config_dir.as_deref())
            }
            Job::SaveSession(write) => Msg::SessionSaved(write.run()),
            Job::LoadBackup { doc, path } => Msg::BackupLoaded {
                doc,
                result: Buffer::load(&path),
            },
            Job::LoadKeybindings(path) => {
                let (rules, errors) = config::read_keybindings(&path);

                Msg::Keybindings { rules, errors }
            }
            Job::WriteSetting { path, key, value } => {
                Msg::SettingWritten(config::write_setting(&path, &key, &value))
            }
            Job::Syntax { doc, request } => Msg::Syntax {
                doc,
                result: request.run(&|result| partial(Msg::Syntax { doc, result })),
            },
            Job::LoadRecent { file, key } => Msg::RecentLoaded {
                files: state::load_recent(&file, &key),
                key,
            },
            Job::SaveRecent { file, key, files } => {
                // Losing the recent list is not worth bothering the user about.
                let _ = state::save_recent(&file, &key, &files);

                Msg::Tick
            }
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

/// Applies a server's text edits to files that are not open, saving each.
fn edit_files(
    files: Vec<(PathBuf, Vec<serde_json::Value>)>,
    encoding: editor_core::lsp::Encoding,
) -> Msg {
    let mut count = 0;

    let mut errors = Vec::new();

    for (path, edits) in files {
        let result = Buffer::load(&path).and_then(|mut buffer| {
            let changes = edits
                .iter()
                .filter_map(|e| editor_core::lsp::text_edit(buffer.text(), e, encoding))
                .collect();

            buffer.apply(&editor_core::ChangeSet::new(changes));

            buffer.save(&path)
        });

        match result {
            Ok(()) => count += 1,
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }

    Msg::EditedFiles { count, errors }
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
    /// `editor.action.toggleWordWrap` flipped wrapping for this document.
    pub wrap_toggled: bool,
    /// The language whose settings were last applied; `None` to apply them again.
    pub(crate) configured: Option<&'static str>,
    /// A hot-exit backup to load once the file has, and tab views to bring back after.
    pub(crate) backup: Option<PathBuf>,
    pub(crate) restore_views: Vec<crate::session::ViewRestore>,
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
            wrap_toggled: false,
            configured: None,
            backup: None,
            restore_views: Vec::new(),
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
    Search,
    /// The Problems or References view.
    List,
}

/// Which view the side bar shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideView {
    Explorer,
    Search,
    Problems,
    References,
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
    pub search: SearchView,
    /// Language servers, and what their features show.
    pub lsp: crate::lsp::Lsp,
    pub assist: crate::assist::Assist,
    pub references: crate::locations::References,
    pub problems: crate::locations::ListView,
    /// A server position to put the cursor at once its document has loaded.
    pub(crate) pending_position: Option<(
        DocId,
        editor_core::lsp::Position,
        editor_core::lsp::Encoding,
    )>,
    pub sidebar_visible: bool,
    pub side_view: SideView,
    pub focus: Focus,
    pub quick_input: Option<QuickInput>,
    pub picker: Option<Picker>,
    pub find: FindWidget,
    /// Where the cursor was before Go to Line started previewing.
    pub(crate) line_preview: Option<(DocId, editor_core::Selection)>,
    /// A match to select once its document has loaded: line and char columns.
    pub(crate) pending_reveal: Option<(DocId, usize, (usize, usize))>,
    /// A command chosen in the palette, run after the current one.
    pub(crate) pending_command: Option<&'static str>,
    /// Command palette entries, built once from the titles, registry and keymap.
    pub(crate) palette: Vec<Entry>,
    /// The colour theme; Dark+ until another is chosen.
    pub theme: editor_core::theme::Theme,
    /// User configuration: themes live in its `themes` folder.
    pub config_dir: Option<PathBuf>,
    /// `settings.json`, and the globs of its `files.exclude` for the open folder.
    pub settings: editor_core::settings::Settings,
    pub(crate) excludes: Override,
    /// Config files as last read, to tell real changes from the watcher's first report.
    pub(crate) config_stamps: HashMap<PathBuf, Stamp>,
    /// When `files.autoSave: afterDelay` saves next, and the edits that set it.
    pub(crate) autosave_at: Option<Instant>,
    pub(crate) autosave_seen: Vec<(DocId, u64)>,
    /// The active document and focus at the last change, for `onFocusChange`.
    pub(crate) last_focus: Option<(Option<DocId>, Focus)>,
    /// Where the last frame drew things, and the mouse gesture in progress.
    pub(crate) hits: crate::mouse::HitMap,
    pub(crate) mouse: crate::mouse::MouseState,
    /// Writing the session before quitting.
    pub(crate) saving_session: bool,
    pub(crate) recent_files: Vec<PathBuf>,
    pub(crate) recent_commands: Vec<&'static str>,
    /// Where recent files are kept between runs; `None` keeps them in memory only.
    pub state_file: Option<PathBuf>,
    /// Wakes the event loop when the picker's matcher has new results.
    pub waker: Arc<dyn Fn() + Send + Sync>,
    pub(crate) nav: Vec<crate::go::Location>,
    pub(crate) nav_index: usize,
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
    pub files: Arc<Vec<PathBuf>>,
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
            search: SearchView::default(),
            lsp: Default::default(),
            assist: Default::default(),
            references: Default::default(),
            problems: Default::default(),
            pending_position: None,
            sidebar_visible: false,
            side_view: SideView::Explorer,
            focus: Focus::Editor,
            quick_input: None,
            picker: None,
            find: FindWidget::default(),
            line_preview: None,
            pending_reveal: None,
            pending_command: None,
            palette: Vec::new(),
            theme: editor_core::theme::Theme::default(),
            config_dir: None,
            settings: Default::default(),
            excludes: Override::empty(),
            config_stamps: HashMap::new(),
            autosave_at: None,
            autosave_seen: Vec::new(),
            last_focus: None,
            hits: Default::default(),
            mouse: Default::default(),
            saving_session: false,
            recent_files: Vec::new(),
            recent_commands: Vec::new(),
            state_file: None,
            waker: Arc::new(|| {}),
            nav: Vec::new(),
            nav_index: 0,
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
            files: Arc::new(Vec::new()),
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

        // The load is done; the first parse still has to run.
        app.effects
            .retain(|e| matches!(e, Effect::Job(Job::Syntax { .. })));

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
            Msg::Scanned(files) => self.files = Arc::new(files),
            Msg::FsDone { op, result } => self.fs_done(op, result),
            Msg::Changed(changes) => self.changed_on_disk(changes),
            Msg::Found {
                doc,
                version,
                query,
                result,
            } => self.found(doc, version, query, result),
            Msg::Replaced {
                doc,
                version,
                changes,
                save,
            } => self.replaced(doc, version, changes, save),
            Msg::SearchFile { generation, file } => self.search.add(generation, file),
            Msg::SearchDone { generation, result } => self.search.done(generation, result),
            Msg::ReplacedFiles { count, errors } => {
                self.status = match errors.first() {
                    Some(e) => format!("Replaced {count} occurrences; failed: {e}"),
                    None => format!("Replaced {count} occurrences in files that were not open"),
                };

                self.search.research();
            }
            Msg::RecentLoaded { key, files } => self.recent_loaded(key, files),
            Msg::Symbols { doc, symbols } => self.symbols_listed(doc, symbols),
            Msg::Themes(themes) => self.themes_listed(themes),
            Msg::ThemeLoaded(Ok(theme)) => {
                self.theme = theme;

                self.save_theme_setting();
            }
            Msg::ThemeLoaded(Err(e)) => self.status = e,
            Msg::Syntax { doc, result } => {
                if let Some(d) = self.docs.get_mut(&doc) {
                    d.editor.apply_syntax(result);
                }

                // Go to Symbol waits for the first parse.
                self.request_symbols();
            }
            Msg::SettingsLoaded { result, theme } => self.settings_loaded(result, theme),
            // The event loop gives these to the dispatcher.
            Msg::Keybindings { .. } => {}
            Msg::SettingWritten(Err(e)) => self.status = format!("Cannot write settings: {e}"),
            Msg::SettingWritten(Ok(())) => {}
            Msg::SessionSaved(result) => self.session_saved(result),
            Msg::BackupLoaded { doc, result } => self.backup_loaded(doc, result),
            Msg::Lsp {
                server,
                generation,
                event,
            } => self.lsp_event(server, generation, event),
            Msg::LinesRead { generation, lines } => self.lines_read(generation, lines),
            Msg::EditedFiles { count, errors } => {
                if let Some(e) = errors.first() {
                    self.status = format!("Changed {count} files; failed: {e}");
                }
            }
            Msg::Tick => {
                if let Some(p) = &mut self.picker {
                    p.tick(0);
                }
            }
        }

        self.after_change();
    }

    /// Parses and highlights the active editor off the UI thread when its text changed or its
    /// view moved past the highlighted lines. Also called after drawing, which scrolls.
    ///
    /// shortcut: only the active view asks; a split showing other lines of the same file gets
    /// highlights when it becomes active. Request per visible view if that shows.
    pub fn request_syntax(&mut self) {
        if let Some(doc) = self.active_doc()
            && let Some(request) = self.active_editor_mut().and_then(Editor::syntax_request)
        {
            self.job(Job::Syntax { doc, request });
        }
    }

    /// Starts searches whose inputs changed, and selects a match waiting for its document.
    pub(crate) fn after_change(&mut self) {
        self.update_find();

        self.configure_docs();

        self.lsp_update();

        self.reveal_position();

        self.request_workspace_symbols();

        self.auto_save_check();

        self.request_syntax();

        if self.side_view == SideView::Search {
            self.update_search();
        }

        self.reveal_pending();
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

        if self.picker.is_some() {
            return self.picker.as_mut().map(|p| &mut p.input);
        }

        if self.focus == Focus::Search && self.search_focused() {
            return self.search.input_mut();
        }

        let doc = self.active_doc()?;

        if self.focus != Focus::Editor || self.docs.get(&doc)?.loading {
            return None;
        }

        match self.find.field.filter(|_| self.find.visible) {
            Some(Field::Find) => Some(&mut self.find.find),
            Some(Field::Replace) => Some(&mut self.find.replace),
            None => self.active_editor_mut(),
        }
    }

    /// Whether keys go to a one-line input (where Enter must not type a line break).
    pub(crate) fn input_focused(&self) -> bool {
        self.quick_input.is_some()
            || self.picker.is_some()
            || self.focus == Focus::Search && self.search_focused()
            || self.focus == Focus::Editor && self.find.visible && self.find.field.is_some()
    }

    pub(crate) fn search_focused(&self) -> bool {
        self.focus == Focus::Search && self.sidebar_visible && self.side_view == SideView::Search
    }

    /// Context keys for `when` clauses, from the current state.
    pub fn context(&self) -> ContextKeys {
        let mut ctx = ContextKeys::with_platform();

        let quick = self.quick_input.as_ref();

        let overlay = quick.is_some() || self.picker.is_some();

        let editor = self.active_editor();

        let in_editor = !overlay && self.focus == Focus::Editor && editor.is_some();

        let find_field = self.find.field.filter(|_| self.find.visible && in_editor);

        let text_focus = in_editor && find_field.is_none();

        ctx.set("editorTextFocus", text_focus);

        // The find widget is part of the editor, so the editor keeps `editorFocus`.
        ctx.set("editorFocus", in_editor);

        ctx.set("editorIsOpen", editor.is_some());

        let search_input = !overlay
            && self.search_focused()
            && self.search.field != crate::search_view::Field::Results;

        let input = text_focus
            || find_field.is_some()
            || quick.is_some_and(|q| q.input.is_some())
            || self.picker.is_some()
            || search_input;

        for key in ["textInputFocus", "inputFocus"] {
            ctx.set(key, input);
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

        if let Some(p) = &self.picker {
            for key in ["inQuickInput", "inQuickOpen"] {
                ctx.set(key, true);
            }

            ctx.set("quickInputType", "quickPick");

            ctx.set("inFilesPicker", p.mode == crate::picker::Mode::Files);

            ctx.set("inCommandsPicker", p.mode == crate::picker::Mode::Commands);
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

            ctx.set("findWidgetVisible", self.find.visible);

            ctx.set("findInputFocussed", find_field == Some(Field::Find));

            ctx.set("replaceInputFocussed", find_field == Some(Field::Replace));
        }

        ctx.set("canNavigateBack", self.can_navigate(true));

        ctx.set("canNavigateForward", self.can_navigate(false));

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

        let explorer_shown = self.sidebar_visible && self.side_view == SideView::Explorer;

        ctx.set("sideBarVisible", self.sidebar_visible);

        ctx.set("explorerViewletVisible", explorer_shown);

        ctx.set("viewContainer.workbench.view.explorer.enabled", true);

        ctx.set(
            "foldersViewVisible",
            explorer_shown && self.explorer.root.is_some(),
        );

        ctx.set("openFolderWorkspaceSupport", true);

        let explorer_focus = !overlay && self.focus == Focus::Explorer && explorer_shown;

        for key in ["explorerViewletFocus", "filesExplorerFocus"] {
            ctx.set(key, explorer_focus);
        }

        ctx.set(
            "sideBarFocus",
            !overlay && self.focus != Focus::Editor && self.sidebar_visible,
        );

        let results_focus = !overlay
            && self.search_focused()
            && self.search.field == crate::search_view::Field::Results;

        let list_focus = !overlay && self.list_focused();

        ctx.set("listFocus", explorer_focus || results_focus || list_focus);

        self.assist_context(&mut ctx, text_focus, list_focus);

        if explorer_focus && let Some(row) = self.explorer.selected() {
            ctx.set("explorerResourceIsFolder", row.is_dir);

            ctx.set("explorerResourceMoveableToTrash", true);

            ctx.set("treeElementCanExpand", row.is_dir && !row.expanded);

            ctx.set("treeElementCanCollapse", row.is_dir && row.expanded);

            ctx.set("treeElementHasChild", row.is_dir && row.expanded);

            ctx.set("treeElementHasParent", row.depth > 0);
        }

        let search_shown = self.sidebar_visible && self.side_view == SideView::Search;

        ctx.set("searchViewletVisible", search_shown);

        ctx.set("searchViewletFocus", !overlay && self.search_focused());

        ctx.set("inputBoxFocus", search_input);

        ctx.set(
            "searchInputBoxFocus",
            search_input && self.search.field == crate::search_view::Field::Query,
        );

        ctx.set("replaceActive", self.search.replace_visible);

        ctx.set("hasSearchResult", !self.search.results.is_empty());

        if results_focus {
            let row = self.search.selected();

            let is_match = matches!(row, Some(crate::search_view::Row::Match(..)));

            let is_file = matches!(row, Some(crate::search_view::Row::File(_)));

            ctx.set("matchFocus", is_match);

            ctx.set("fileMatchFocus", is_file);

            ctx.set("fileMatchOrMatchFocus", is_match || is_file);

            ctx.set("isEditableItem", true);

            ctx.set("firstMatchFocus", self.search.cursor == 1);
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
            .chain(
                [config::SETTINGS, config::KEYBINDINGS]
                    .map(|f| self.config_file(f))
                    .into_iter()
                    .flatten(),
            )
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

    /// Layers the user's `keybindings.json` on the defaults, replacing the previous user layer.
    pub fn set_user_rules(
        &mut self,
        app: &mut App,
        rules: Vec<editor_core::Rule>,
        errors: &[String],
    ) {
        let mut layers = default_layers();

        layers.push(rules);

        self.keymap = Keymap::new(layers);

        self.pending.clear();

        // Key labels in the palette follow the new bindings.
        app.palette.clear();

        if let Some(e) = errors.first() {
            app.status = format!("keybindings.json: {e}");
        }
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

                // One-line inputs take no line breaks.
                let line_break = |t: &String| t.contains(['\n', '\r']);

                if let Some(text) = press
                    .text
                    .filter(|t| !(app.input_focused() && line_break(t)))
                {
                    self.run(app, "type", Some(&json!({ "text": text })));
                }
            }
        }
    }

    /// Command palette entries: commands with a title that are implemented, with a key.
    fn palette(&self) -> Vec<Entry> {
        crate::titles::TITLES
            .iter()
            .filter(|(id, _)| self.registry.contains(id))
            .map(|&(id, title)| {
                let keys = self
                    .keymap
                    .bindings()
                    .iter()
                    .rev()
                    .find(|b| b.command == id)
                    .and_then(|b| b.keys.as_ref())
                    .map(|k| chord_label(k))
                    .unwrap_or_default();

                Entry::command(id, title, keys)
            })
            .collect()
    }

    /// Runs a command by ID, as a key or the command palette would.
    pub fn run(&self, app: &mut App, id: &str, args: Option<&serde_json::Value>) {
        if app.palette.is_empty() {
            app.palette = self.palette();
        }

        if id != "type" && app.status.ends_with("Waiting for next key of chord...") {
            app.status.clear();
        }

        match self.registry.run(app, id, args) {
            Some(Ok(())) => {}
            Some(Err(e)) => app.status = e,
            None => app.status = format!("Command '{id}' is not implemented yet"),
        }

        app.keep_edited_preview();

        app.picker_changed();

        app.assist_after(id);

        let doc = app.active_doc();

        let search = match app.quick_input.as_mut() {
            Some(_) => None,
            None => app.active_editor_mut().and_then(Editor::take_search),
        };

        if let (Some(request), Some(doc)) = (search, doc) {
            app.waiting += 1;

            app.job(Job::Search { doc, request });
        }

        if !id.starts_with("workbench.action.navigate") {
            app.record_location(false);
        }

        app.after_change();

        // A command chosen in the palette runs once the palette has closed.
        if let Some(next) = app.pending_command.take() {
            self.run(app, next, None);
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

        app.effects
            .retain(|e| matches!(e, Effect::Job(Job::Syntax { .. })));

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
                    Effect::Job(job) => {
                        let streamed = std::sync::Mutex::new(Vec::new());

                        let last = job.run(&|m| {
                            if let Ok(mut v) = streamed.lock() {
                                v.push(m);
                            }
                        });

                        for m in streamed.into_inner().unwrap_or_default() {
                            app.handle(m);
                        }

                        app.handle(last);
                    }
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
                { "key": "ctrl+k ctrl+x", "command": "editor.action.notYetImplemented" },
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

        // Ctrl+PageUp and Ctrl+PageDown (Alt+Cmd+Left and Alt+Cmd+Right on macOS).
        let (previous, next) = if cfg!(target_os = "macos") {
            let mods = KeyModifiers::ALT | KeyModifiers::SUPER;

            (key(KeyCode::Left, mods), key(KeyCode::Right, mods))
        } else {
            (
                key(KeyCode::PageUp, KeyModifiers::CONTROL),
                key(KeyCode::PageDown, KeyModifiers::CONTROL),
            )
        };

        press(&mut d, &mut app, &[previous]);

        assert_eq!(active(&app), "b");

        press(&mut d, &mut app, &[next]);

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

        // Ctrl+Shift+PageDown (Cmd+K Shift+Cmd+Right on macOS).
        let move_right: &[KeyEvent] = if cfg!(target_os = "macos") {
            &[
                primary('k'),
                key(KeyCode::Right, KeyModifiers::SUPER | KeyModifiers::SHIFT),
            ]
        } else {
            &[key(
                KeyCode::PageDown,
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            )]
        };

        press(&mut d, &mut app, move_right);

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

        // Right expands `src`; Down, Enter opens lib.rs and focuses the editor. On macOS Enter
        // renames, and Cmd+Down opens.
        let open_key = if cfg!(target_os = "macos") {
            key(KeyCode::Down, KeyModifiers::SUPER)
        } else {
            plain(KeyCode::Enter)
        };

        press(
            &mut d,
            &mut app,
            &[plain(KeyCode::Right), plain(KeyCode::Down), open_key],
        );

        assert_eq!(tab_names(&app), ["lib.rs"]);

        assert_eq!(app.focus, Focus::Editor);

        assert_eq!(text(&app), "fn x() {}\n");

        // Ctrl+Shift+E goes back to the explorer; F2 (Enter on macOS) renames lib.rs and its
        // open document.
        let rename = if cfg!(target_os = "macos") {
            plain(KeyCode::Enter)
        } else {
            plain(KeyCode::F(2))
        };

        press(
            &mut d,
            &mut app,
            &[
                key(KeyCode::Char('E'), primary_mod() | KeyModifiers::SHIFT),
                rename,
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

        // Shift+Delete (Alt+Cmd+Backspace on macOS).
        let delete = if cfg!(target_os = "macos") {
            key(KeyCode::Backspace, KeyModifiers::ALT | KeyModifiers::SUPER)
        } else {
            key(KeyCode::Delete, KeyModifiers::SHIFT)
        };

        press(
            &mut d,
            &mut app,
            &[plain(KeyCode::Esc), delete, plain(KeyCode::Enter)],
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
            // The open editors picker and edit locations are not done yet.
            "workbench.action.showAllEditors",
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

    /// Waits for the picker's matcher to take in every file and finish matching.
    fn wait_picker(app: &mut App) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);

        while std::time::Instant::now() < deadline {
            let Some(p) = &mut app.picker else {
                return;
            };

            if !p.busy() {
                return;
            }

            p.tick(10);

            // The injecting thread may not have started yet; tick returns at once until it has.
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        panic!("picker still busy");
    }

    fn picker_labels(app: &mut App) -> Vec<(String, Option<&'static str>)> {
        let p = app.picker.as_mut().unwrap();

        let len = p.len();

        p.rows(0, len)
            .into_iter()
            .map(|r| (r.entry.label, r.tag))
            .collect()
    }

    fn cursor(app: &App) -> (usize, usize) {
        app.active_editor().unwrap().cursor_position()
    }

    #[test]
    fn quick_open_finds_files_and_lists_recent_ones_first() {
        let dir = temp_dir("quick-open");

        fs::create_dir_all(dir.join("src")).unwrap();

        fs::write(dir.join("src/lib.rs"), "lib\n").unwrap();

        fs::write(dir.join("src/main.rs"), "main\n").unwrap();

        fs::write(dir.join("readme.md"), "readme\n").unwrap();

        let mut app = App::new();

        let mut d = Dispatcher::with_defaults();

        app.open_folder(dir.clone());

        settle(&mut app, &mut None);

        d.run(&mut app, "workbench.action.quickOpen", None);

        type_str(&mut d, &mut app, "lib");

        wait_picker(&mut app);

        assert_eq!(picker_labels(&mut app), [("lib.rs".to_string(), None)]);

        press(&mut d, &mut app, &[plain(KeyCode::Enter)]);

        assert!(app.picker.is_none());

        assert_eq!(tab_names(&app), ["lib.rs"]);

        assert_eq!(text(&app), "lib\n");

        // Reopened empty, the file just opened comes first.
        d.run(&mut app, "workbench.action.quickOpen", None);

        wait_picker(&mut app);

        let labels = picker_labels(&mut app);

        // Like VS Code, an empty query lists only recently opened files.
        assert_eq!(labels, [("lib.rs".to_string(), Some("recently opened"))]);

        press(&mut d, &mut app, &[plain(KeyCode::Esc)]);

        assert!(app.picker.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_palette_runs_commands_and_remembers_them() {
        let mut app = loaded_app("abc");

        let mut d = Dispatcher::with_defaults();

        d.run(&mut app, "workbench.action.showCommands", None);

        assert_eq!(app.picker.as_ref().map(|p| p.text()), Some(">".into()));

        type_str(&mut d, &mut app, "transform to upper");

        wait_picker(&mut app);

        assert_eq!(
            picker_labels(&mut app)[0].0,
            "Transform to Uppercase",
            "{:?}",
            picker_labels(&mut app)
        );

        d.run(&mut app, "editor.action.selectAll", None);

        assert!(
            app.picker.is_some(),
            "Ctrl+A in the palette selects its text"
        );

        press(&mut d, &mut app, &[plain(KeyCode::Enter)]);

        settle(&mut app, &mut None);

        assert_eq!(text(&app), "ABC");

        d.run(&mut app, "workbench.action.showCommands", None);

        assert_eq!(
            picker_labels(&mut app)[0],
            ("Transform to Uppercase".to_string(), Some("recently used"))
        );
    }

    #[test]
    fn go_to_line_previews_and_escape_restores() {
        let mut app = loaded_app("one\ntwo\nthree\nfour\n");

        let mut d = Dispatcher::with_defaults();

        d.run(&mut app, "workbench.action.gotoLine", None);

        type_str(&mut d, &mut app, "3");

        assert_eq!(cursor(&app), (2, 0), "the line is previewed while typing");

        press(&mut d, &mut app, &[plain(KeyCode::Esc)]);

        assert_eq!(cursor(&app), (0, 0));

        d.run(&mut app, "workbench.action.gotoLine", None);

        type_str(&mut d, &mut app, "2:3");

        press(&mut d, &mut app, &[plain(KeyCode::Enter)]);

        assert!(app.picker.is_none());

        assert_eq!(cursor(&app), (1, 2));

        // Back returns to where Go to Line started; forward goes there again.
        d.run(&mut app, "workbench.action.navigateBack", None);

        assert_eq!(cursor(&app), (0, 0));

        d.run(&mut app, "workbench.action.navigateForward", None);

        assert_eq!(cursor(&app), (1, 2));
    }

    #[test]
    fn find_steps_through_matches_and_replaces_all() {
        let mut app = loaded_app("foo bar foo baz foo");

        let mut d = Dispatcher::with_defaults();

        d.run(&mut app, "actions.find", None);

        settle(&mut app, &mut None);

        assert!(app.find.visible);

        assert_eq!(
            app.find.query().text,
            "foo",
            "seeded from the word at the cursor"
        );

        let doc = app.active_doc().unwrap();

        let version = app.active_editor().unwrap().version();

        assert_eq!(app.find.matches_for(doc, version).map(<[_]>::len), Some(3));

        let selected = |app: &App| {
            let r = app.active_editor().unwrap().selection().primary();

            (r.start(), r.end())
        };

        assert_eq!(selected(&app), (0, 3));

        assert_eq!(app.find.count_label(doc, version, (0, 3)), "1 of 3");

        // Enter in the find input goes to the next match, and wraps.
        press(&mut d, &mut app, &[plain(KeyCode::Enter)]);

        assert_eq!(selected(&app), (8, 11));

        press(
            &mut d,
            &mut app,
            &[plain(KeyCode::Enter), plain(KeyCode::Enter)],
        );

        assert_eq!(selected(&app), (0, 3));

        app.find.replace = crate::find::input("X");

        d.run(&mut app, "editor.action.replaceAll", None);

        settle(&mut app, &mut None);

        assert_eq!(text(&app), "X bar X baz X");

        press(&mut d, &mut app, &[plain(KeyCode::Esc)]);

        assert!(!app.find.visible);

        // One undo step, once the editor has focus again.
        d.run(&mut app, "undo", None);

        assert_eq!(text(&app), "foo bar foo baz foo");
    }

    #[test]
    fn search_across_files_opens_results_and_replaces() {
        let dir = temp_dir("search");

        fs::write(dir.join("a.txt"), "hello world\nhello\n").unwrap();

        fs::write(dir.join("b.txt"), "nothing\n").unwrap();

        fs::write(dir.join("c.txt"), "say hello\n").unwrap();

        let mut app = App::new();

        let mut d = Dispatcher::with_defaults();

        app.open_folder(dir.clone());

        settle(&mut app, &mut None);

        d.run(&mut app, "workbench.action.findInFiles", None);

        assert!(app.search_focused());

        type_str(&mut d, &mut app, "hello");

        settle(&mut app, &mut None);

        assert_eq!(app.search.match_count(), 3);

        assert_eq!(app.search.results.len(), 2);

        assert_eq!(app.search.summary(), "3 results in 2 files");

        // F4 opens the first match, selected.
        d.run(&mut app, "search.action.focusNextSearchResult", None);

        settle(&mut app, &mut None);

        assert_eq!(tab_names(&app), ["a.txt"]);

        let r = app.active_editor().unwrap().selection().primary();

        assert_eq!((r.start(), r.end()), (0, 5));

        // Replace every result: a.txt is open, so it is replaced in the editor and saved;
        // c.txt is replaced on disk.
        app.search.replace_visible = true;

        app.search.replace = crate::find::input("bye");

        d.run(&mut app, "search.action.replaceAll", None);

        assert!(app.quick_input.is_some());

        press(&mut d, &mut app, &[plain(KeyCode::Enter)]);

        settle(&mut app, &mut None);

        assert_eq!(text(&app), "bye world\nbye\n");

        assert_eq!(
            fs::read_to_string(dir.join("a.txt")).unwrap(),
            "bye world\nbye\n"
        );

        assert_eq!(fs::read_to_string(dir.join("c.txt")).unwrap(), "say bye\n");

        assert_eq!(fs::read_to_string(dir.join("b.txt")).unwrap(), "nothing\n");

        assert_eq!(
            app.search.match_count(),
            0,
            "searched again after replacing"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn go_to_symbol_lists_the_files_definitions() {
        let mut app = App::new();

        let mut d = Dispatcher::with_defaults();

        open(
            &mut app,
            "x.rs",
            "struct P;\n\nfn main() {}\n\nfn helper() {}\n",
            false,
        );

        // Before the first parse lands, the picker waits for it.
        d.run(&mut app, "workbench.action.gotoSymbol", None);

        assert_eq!(
            app.picker.as_ref().and_then(Picker::message).as_deref(),
            Some("Loading symbols…")
        );

        settle(&mut app, &mut None);

        assert_eq!(
            picker_labels(&mut app)
                .into_iter()
                .map(|(l, _)| l)
                .collect::<Vec<_>>(),
            ["P", "main", "helper"]
        );

        type_str(&mut d, &mut app, "help");

        press(&mut d, &mut app, &[plain(KeyCode::Enter)]);

        assert_eq!(cursor(&app), (4, 3), "on the name, as VS Code reveals it");
    }

    #[test]
    fn theme_picker_switches_to_light() {
        let mut app = loaded_app("x");

        let mut d = Dispatcher::with_defaults();

        assert_eq!(app.theme.name, "Dark+");

        d.run(&mut app, "workbench.action.selectTheme", None);

        let q = app.quick_input.as_ref().unwrap();

        assert_eq!(q.items, ["Dark+", "Light+"]);

        assert_eq!(q.selected, 0, "the current theme is selected");

        press(
            &mut d,
            &mut app,
            &[plain(KeyCode::Down), plain(KeyCode::Enter)],
        );

        assert_eq!(app.theme.name, "Light+");

        assert!(!app.theme.dark);
    }

    #[test]
    fn user_themes_load_from_the_config_folder() {
        let dir = temp_dir("themes");

        fs::create_dir_all(dir.join("themes")).unwrap();

        fs::write(
            dir.join("themes/mine.json"),
            r##"{ "name": "Mine", "include": "./base.json", "colors": { "editor.background": "#102030" } }"##,
        )
        .unwrap();

        fs::write(
            dir.join("themes/base.json"),
            r##"{ "tokenColors": [ { "scope": "keyword", "settings": { "foreground": "#ff0000" } } ] }"##,
        )
        .unwrap();

        let mut app = loaded_app("x");

        app.config_dir = Some(dir.clone());

        let mut d = Dispatcher::with_defaults();

        d.run(&mut app, "workbench.action.selectTheme", None);

        settle(&mut app, &mut None);

        let items = app.quick_input.as_ref().unwrap().items.clone();

        // base.json has no name, so it shows by file name.
        assert_eq!(items, ["Dark+", "Light+", "base", "Mine"]);

        press(
            &mut d,
            &mut app,
            &[
                plain(KeyCode::Down),
                plain(KeyCode::Down),
                plain(KeyCode::Down),
                plain(KeyCode::Enter),
            ],
        );

        assert_eq!(app.theme.name, "Mine");

        assert_eq!(
            app.theme.token("keyword"),
            Some(editor_core::theme::Rgb(0xff, 0, 0))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    /// Runs effects like `settle`, giving keybinding reloads to the dispatcher as the event
    /// loop does.
    fn settle_with(d: &mut Dispatcher, app: &mut App) {
        loop {
            let jobs: Vec<Job> = app
                .take_effects()
                .into_iter()
                .filter_map(|e| match e {
                    Effect::Job(job) => Some(job),
                    _ => None,
                })
                .collect();

            if jobs.is_empty() {
                return;
            }

            for job in jobs {
                match job.run(&|_| {}) {
                    Msg::Keybindings { rules, errors } => d.set_user_rules(app, rules, &errors),
                    msg => app.handle(msg),
                }
            }
        }
    }

    /// The watcher saw `path` change.
    fn touched(app: &mut App, path: &Path) {
        app.handle(Msg::Changed(vec![(path.to_path_buf(), watch::stamp(path))]));
    }

    #[test]
    fn settings_apply_per_language_and_reload() {
        let dir = temp_dir("settings");

        let settings = dir.join("settings.json");

        fs::write(
            &settings,
            r#"{
                // VS Code's own settings file loads unchanged.
                "editor.tabSize": 2,
                "editor.detectIndentation": false,
                "[rust]": { "editor.tabSize": 8, "editor.insertSpaces": false },
                "workbench.colorTheme": "Default Light+",
                "editor.fontFamily": "ignored",
            }"#,
        )
        .unwrap();

        let mut app = App::new();

        app.config_dir = Some(dir.clone());

        app.load_settings_now();

        assert_eq!(app.theme.name, "Light+");

        let mut d = Dispatcher::with_defaults();

        let txt = open(&mut app, "a.txt", "x", false);

        let rs = open(&mut app, "b.rs", "fn f() {}", false);

        settle_with(&mut d, &mut app);

        let indent = |app: &App, doc: DocId| {
            let e = &app.docs[&doc].editor;

            (e.tab_size, e.insert_spaces)
        };

        assert_eq!(indent(&app, txt), (2, true));

        assert_eq!(indent(&app, rs), (8, false));

        // The watcher's first report of a file just read changes nothing.
        touched(&mut app, &settings);

        assert!(
            app.take_effects()
                .iter()
                .all(|e| !matches!(e, Effect::Job(_)))
        );

        fs::write(
            &settings,
            r#"{ "editor.tabSize": 3, "editor.detectIndentation": false }"#,
        )
        .unwrap();

        touched(&mut app, &settings);

        settle_with(&mut d, &mut app);

        assert_eq!(indent(&app, txt), (3, true));

        assert_eq!(indent(&app, rs), (3, true));

        // A broken file is reported and the last good settings stay.
        fs::write(&settings, "{ \"editor.tabSize\": ").unwrap();

        touched(&mut app, &settings);

        settle_with(&mut d, &mut app);

        assert!(app.status.contains("settings.json"), "{}", app.status);

        assert_eq!(indent(&app, txt), (3, true));

        // Picking a theme writes it to settings.json, keeping the rest.
        fs::write(&settings, "{\n    // mine\n    \"editor.tabSize\": 3\n}").unwrap();

        d.run(&mut app, "workbench.action.selectTheme", None);

        settle_with(&mut d, &mut app);

        press(
            &mut d,
            &mut app,
            &[plain(KeyCode::Up), plain(KeyCode::Enter)],
        );

        settle_with(&mut d, &mut app);

        assert_eq!(app.theme.name, "Dark+");

        let written = fs::read_to_string(&settings).unwrap();

        assert!(written.contains("// mine"), "{written}");

        assert!(
            written.contains("\"workbench.colorTheme\": \"Default Dark+\""),
            "{written}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_keybindings_layer_on_the_defaults_and_reload() {
        let dir = temp_dir("keybindings");

        let file = dir.join("keybindings.json");

        fs::write(
            &file,
            r#"[
                { "key": "ctrl+alt+u", "command": "editor.action.transformToUppercase" },
                { "key": "ctrl+d", "command": "-editor.action.addSelectionToNextFindMatch" },
            ]"#,
        )
        .unwrap();

        let mut app = loaded_app("ab");

        app.config_dir = Some(dir.clone());

        let mut d = Dispatcher::with_defaults();

        // The watcher reports the file when it first sees it.
        touched(&mut app, &file);

        settle_with(&mut d, &mut app);

        let mods = KeyModifiers::CONTROL | KeyModifiers::ALT;

        d.run(&mut app, "editor.action.selectAll", None);

        press(&mut d, &mut app, &[key(KeyCode::Char('u'), mods)]);

        assert_eq!(text(&app), "AB");

        assert!(!d.keymap().bindings().iter().any(|b| {
            b.command == "editor.action.addSelectionToNextFindMatch"
                && b.keys
                    .as_ref()
                    .is_some_and(|k| k.len() == 1 && k[0] == KeyCombo::parse("ctrl+d").unwrap())
        }));

        // Errors are reported; good entries still load.
        fs::write(
            &file,
            r#"[ { "key": "ctrl+alt+u", "command": "editor.action.transformToLowercase" }, { "command": 3 } ]"#,
        )
        .unwrap();

        touched(&mut app, &file);

        settle_with(&mut d, &mut app);

        assert!(app.status.starts_with("keybindings.json"), "{}", app.status);

        press(&mut d, &mut app, &[key(KeyCode::Char('u'), mods)]);

        assert_eq!(text(&app), "ab");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_save_after_delay_and_files_exclude() {
        let dir = temp_dir("autosave");

        let config = dir.join("config");

        fs::create_dir_all(&config).unwrap();

        fs::write(
            config.join("settings.json"),
            r#"{ "files.autoSave": "afterDelay", "files.autoSaveDelay": 1, "files.exclude": { "**/*.log": true } }"#,
        )
        .unwrap();

        let root = dir.join("project");

        fs::create_dir_all(&root).unwrap();

        fs::write(root.join("a.txt"), "a").unwrap();

        fs::write(root.join("b.log"), "b").unwrap();

        let mut app = App::new();

        app.config_dir = Some(config);

        app.load_settings_now();

        app.open_folder(root.clone());

        let mut d = Dispatcher::with_defaults();

        settle_with(&mut d, &mut app);

        let names: Vec<String> = (0..app.explorer.len())
            .filter_map(|i| app.explorer.row(i))
            .map(|r| r.name)
            .collect();

        assert_eq!(names, ["a.txt"]);

        assert_eq!(*app.files, [root.join("a.txt")]);

        app.open_file(root.join("a.txt"), false, true);

        settle_with(&mut d, &mut app);

        assert_eq!(app.deadline(), None);

        type_str(&mut d, &mut app, "x");

        assert!(app.deadline().is_some());

        std::thread::sleep(std::time::Duration::from_millis(5));

        app.timer();

        settle_with(&mut d, &mut app);

        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "xa");

        assert_eq!(app.deadline(), None);

        let _ = fs::remove_dir_all(&dir);
    }

    fn mouse_at(
        kind: crossterm::event::MouseEventKind,
        x: u16,
        y: u16,
        mods: KeyModifiers,
    ) -> crossterm::event::MouseEvent {
        crossterm::event::MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: mods,
        }
    }

    fn draw(app: &mut App) {
        let mut screen = crate::grid::Screen::new(60, 12);

        crate::render::draw(app, &mut screen, &mut io::sink()).unwrap();
    }

    fn render_selection(app: &App) -> String {
        let e = app.active_editor().unwrap();

        let ranges: Vec<(usize, usize)> = e
            .selection()
            .ranges()
            .iter()
            .map(|r| (r.anchor, r.head))
            .collect();

        format!("{ranges:?}")
    }

    #[test]
    fn mouse_clicks_drags_and_scrolls_the_text() {
        use crossterm::event::{MouseButton, MouseEventKind as K};

        let text: String = (0..40).map(|i| format!("word{i} other\n")).collect();

        let mut app = loaded_app(&text);

        let mut d = Dispatcher::with_defaults();

        draw(&mut app);

        let g = app.hits.groups[0].clone();

        // The first text cell.
        let (x0, y0) = (g.text.x + g.gutter, g.text.y);

        let none = KeyModifiers::NONE;

        let click = |d: &mut Dispatcher, app: &mut App, x: u16, y: u16, mods| {
            d.handle_mouse(app, mouse_at(K::Down(MouseButton::Left), x, y, mods));

            d.handle_mouse(app, mouse_at(K::Up(MouseButton::Left), x, y, mods));
        };

        // "word1 other" starts at 12: a click puts the cursor before "other".
        click(&mut d, &mut app, x0 + 6, y0 + 1, none);

        assert_eq!(cursor(&app), (1, 6));

        // A second click on the same cell selects the word; a third, the line.
        click(&mut d, &mut app, x0 + 6, y0 + 1, none);

        assert_eq!(render_selection(&app), "[(18, 23)]");

        click(&mut d, &mut app, x0 + 6, y0 + 1, none);

        assert_eq!(render_selection(&app), "[(12, 24)]");

        // Past the line's end, a click lands at its end; dragging selects.
        std::thread::sleep(std::time::Duration::from_millis(1));

        d.handle_mouse(
            &mut app,
            mouse_at(K::Down(MouseButton::Left), x0 + 30, y0, none),
        );

        d.handle_mouse(
            &mut app,
            mouse_at(K::Drag(MouseButton::Left), x0 + 2, y0 + 2, none),
        );

        d.handle_mouse(
            &mut app,
            mouse_at(K::Up(MouseButton::Left), x0 + 2, y0 + 2, none),
        );

        assert_eq!(render_selection(&app), "[(11, 26)]");

        // Alt+click adds a cursor.
        click(&mut d, &mut app, x0, y0 + 3, KeyModifiers::ALT);

        assert_eq!(app.active_editor().unwrap().selection().ranges().len(), 2);

        // The wheel scrolls the view and leaves the cursors.
        draw(&mut app);

        d.handle_mouse(&mut app, mouse_at(K::ScrollDown, x0, y0, none));

        draw(&mut app);

        assert_eq!(app.active_editor().unwrap().view.top, 3);

        assert_eq!(app.active_editor().unwrap().selection().ranges().len(), 2);

        // A click on a line number selects the line.
        click(&mut d, &mut app, g.text.x, y0, none);

        assert_eq!(cursor(&app), (4, 0));

        assert_eq!(render_selection(&app), "[(36, 48)]");
    }

    #[test]
    fn mouse_on_tabs_and_split_dividers() {
        use crossterm::event::{MouseButton, MouseEventKind as K};

        let mut app = loaded_app("a");

        open(&mut app, "second.txt", "b", false);

        let mut d = Dispatcher::with_defaults();

        draw(&mut app);

        let (start, _, index) = app.hits.groups[0].tabs[0];

        assert_eq!(index, 0);

        let none = KeyModifiers::NONE;

        d.handle_mouse(
            &mut app,
            mouse_at(K::Down(MouseButton::Left), start + 1, 0, none),
        );

        assert_eq!(text(&app), "a");

        // Split, then drag the divider between the groups to the right.
        press(&mut d, &mut app, &[primary('\\')]);

        draw(&mut app);

        let left = app.hits.groups[0].rect;

        let divider = left.x + left.width;

        d.handle_mouse(
            &mut app,
            mouse_at(K::Down(MouseButton::Left), divider, 3, none),
        );

        d.handle_mouse(
            &mut app,
            mouse_at(K::Drag(MouseButton::Left), divider + 10, 3, none),
        );

        d.handle_mouse(
            &mut app,
            mouse_at(K::Up(MouseButton::Left), divider + 10, 3, none),
        );

        draw(&mut app);

        assert_eq!(app.hits.groups[0].rect.width, left.width + 10);

        // A middle click closes a tab.
        let tabs = app.hits.groups[0].tabs.len();

        let (x, _, _) = app.hits.groups[0].tabs[0];

        d.handle_mouse(&mut app, mouse_at(K::Down(MouseButton::Middle), x, 0, none));

        draw(&mut app);

        assert_eq!(app.hits.groups[0].tabs.len(), tabs - 1);
    }

    #[test]
    fn session_and_hot_exit_survive_a_restart() {
        let dir = temp_dir("session");

        let root = dir.join("project");

        fs::create_dir_all(&root).unwrap();

        fs::write(root.join("a.txt"), "alpha\nbeta\n").unwrap();

        fs::write(root.join("b.txt"), "bee").unwrap();

        let state = dir.join("state/recent.json");

        let start = || {
            let mut app = App::new();

            app.state_file = Some(state.clone());

            app.open_folder(root.clone());

            app
        };

        let mut d = Dispatcher::with_defaults();

        let mut app = start();

        app.open_file(root.join("a.txt"), false, true);

        settle_with(&mut d, &mut app);

        press(&mut d, &mut app, &[plain(KeyCode::Down)]);

        // b.txt in a group to the right, edited and not saved.
        press(&mut d, &mut app, &[primary('\\')]);

        app.open_file(root.join("b.txt"), false, true);

        settle_with(&mut d, &mut app);

        type_str(&mut d, &mut app, "X");

        // An untitled file with text comes back; an empty one does not.
        d.run(&mut app, "workbench.action.files.newUntitledFile", None);

        type_str(&mut d, &mut app, "draft");

        d.run(&mut app, "workbench.action.files.newUntitledFile", None);

        // Quitting asks nothing: the unsaved text is backed up.
        d.run(&mut app, "workbench.action.quit", None);

        assert!(app.quick_input.is_none());

        settle_with(&mut d, &mut app);

        assert!(app.quit);

        assert_eq!(fs::read_to_string(root.join("b.txt")).unwrap(), "bee");

        let mut app = start();

        assert!(app.restore_session_now());

        settle_with(&mut d, &mut app);

        assert_eq!(app.layout.groups().len(), 2);

        let docs: Vec<(String, String, bool)> = app
            .docs
            .values()
            .map(|d| (d.name(), d.editor.text().to_string(), d.editor.is_dirty()))
            .collect();

        assert_eq!(
            docs,
            [
                ("a.txt".into(), "alpha\nbeta\n".into(), false),
                ("b.txt".into(), "Xbee".into(), true),
                ("Untitled-1".into(), "draft".into(), true),
            ]
        );

        // Cursors come back, and undo returns to the file on disk.
        let a = app.docs.values().find(|d| d.name() == "a.txt").unwrap();

        assert_eq!(a.editor.selection().primary().head, 6);

        let right = app.active_group;

        d.run(&mut app, "workbench.action.focusFirstEditorGroup", None);

        assert_ne!(app.active_group, right);

        assert_eq!(cursor(&app), (1, 0));

        d.run(&mut app, "workbench.action.focusSecondEditorGroup", None);

        let b = app
            .active_group()
            .and_then(|g| g.tabs.iter().find(|t| app.docs[&t.doc].name() == "b.txt"))
            .map(|t| t.doc)
            .unwrap();

        app.docs.get_mut(&b).unwrap().editor.undo().unwrap();

        assert_eq!(app.docs[&b].editor.text().to_string(), "bee");

        assert!(!app.docs[&b].editor.is_dirty());

        let _ = fs::remove_dir_all(&dir);
    }
}
