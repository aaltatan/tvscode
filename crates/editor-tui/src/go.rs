//! Phase 5 behaviour: the quick-open picker, the find widget, the Search view and navigation
//! history. Every search runs on a background thread; results come back as messages.

use std::path::PathBuf;
use std::sync::Arc;

use editor_core::search::replacement_at;
use editor_core::{Change, Selection};

use crate::app::{App, Focus, Job, SideView};
use crate::find::Field;
use crate::picker::{Pick, Picker, Sources};
use crate::quick_input::{Accept, QuickInput};
use crate::search_view::{self, Row};
use crate::state;
use crate::tabs::DocId;

/// Lines a jump must cover to be a new place in navigation history, as in VS Code.
const NAV_DISTANCE: usize = 10;

/// Places kept in navigation history.
const NAV_LIMIT: usize = 50;

/// A place in navigation history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub doc: DocId,
    pub path: Option<PathBuf>,
    pub line: usize,
    pub col: usize,
}

impl App {
    // --- The picker ---

    /// Opens quick open with `prefix`: "" for files, ">" for commands, ":" for a line.
    pub fn open_picker(&mut self, prefix: &str) {
        self.quick_input = None;

        let cursor = self.active_editor().map(|e| {
            let (line, col) = e.cursor_position();

            (line + 1, col + 1, e.text().len_lines())
        });

        self.line_preview = self
            .active_doc()
            .zip(self.active_editor().map(|e| e.selection().clone()));

        let sources = Sources {
            files: Arc::clone(&self.files),
            root: self.explorer.root.clone(),
            recent_files: self.recent_files.clone(),
            commands: self.palette.clone(),
            recent_commands: self.recent_commands.clone(),
            cursor,
        };

        self.picker = Some(Picker::new(prefix, sources, Arc::clone(&self.waker)));
    }

    /// After a key in the picker: filter again, and preview Go to Line's target.
    pub(crate) fn picker_changed(&mut self) {
        let Some(picker) = &mut self.picker else {
            return;
        };

        picker.refresh();

        if let Some((line, col)) = picker.line_target() {
            self.goto_line(line, col, false);
        }

        self.request_symbols();
    }

    pub fn accept_picker(&mut self) {
        self.forget_symbols();

        let Some(mut picker) = self.picker.take() else {
            return;
        };

        match picker.accept() {
            Some(Pick::File(path)) => {
                self.open_file(path, false, true);
            }
            Some(Pick::Command(id)) => {
                self.note_recent_command(id);

                self.pending_command = Some(id);
            }
            Some(Pick::Line(line, col)) => self.goto_line(line, col, true),
            Some(Pick::Position(path, position, encoding)) => {
                self.goto_position(path, position, encoding)
            }
            None => {}
        }

        if self.line_preview.take().is_some() {
            self.record_location(true);
        }
    }

    /// Closes the picker; a Go to Line preview goes back to where it was.
    pub fn hide_picker(&mut self) {
        self.forget_symbols();

        if self.picker.take().is_none() {
            return;
        }

        if let Some((doc, selection)) = self.line_preview.take()
            && self.active_doc() == Some(doc)
            && let Some(editor) = self.active_editor_mut()
        {
            editor.set_selection(selection);
        }
    }

    pub fn picker_move(&mut self, by: isize) {
        if let Some(p) = &mut self.picker {
            if by.abs() > 1000 {
                p.select_edge(by > 0);
            } else {
                p.move_by(by);
            }
        }
    }

    /// Puts the cursor at a one-based line and column, centred. Recorded in cursor history when
    /// `commit`; a preview is not.
    pub fn goto_line(&mut self, line: usize, col: Option<usize>, commit: bool) {
        let Some(editor) = self.active_editor_mut() else {
            return;
        };

        let text = editor.text();

        let line = line.clamp(1, text.len_lines()) - 1;

        let start = text.line_to_char(line);

        let len = editor_core::text::line_end(text, line) - start;

        let pos = start + col.map_or(0, |c| c.saturating_sub(1).min(len));

        if commit {
            editor.select_ranges(&[(pos, pos)]);
        } else {
            editor.set_selection(Selection::single(pos));
        }

        editor.view.top = line.saturating_sub(editor.view.height / 2);

        editor.view.top_row = 0;

        self.focus = Focus::Editor;
    }

    pub(crate) fn note_recent_file(&mut self, path: PathBuf) {
        self.recent_files.retain(|p| *p != path);

        self.recent_files.insert(0, path);

        self.recent_files.truncate(state::RECENT_LIMIT);

        if let Some(file) = self.state_file.clone() {
            let job = Job::SaveRecent {
                file,
                key: state::key(self.explorer.root.as_deref()),
                files: self.recent_files.clone(),
            };

            self.job(job);
        }
    }

    pub(crate) fn note_recent_command(&mut self, id: &'static str) {
        self.recent_commands.retain(|c| *c != id);

        self.recent_commands.insert(0, id);

        self.recent_commands.truncate(50);
    }

    /// Reads this folder's recent files from the state file.
    pub fn load_recent(&mut self) {
        if let Some(file) = self.state_file.clone() {
            let key = state::key(self.explorer.root.as_deref());

            self.job(Job::LoadRecent { file, key });
        }
    }

    pub(crate) fn recent_loaded(&mut self, key: String, files: Vec<PathBuf>) {
        if key != state::key(self.explorer.root.as_deref()) {
            return;
        }

        // Files opened meanwhile stay first.
        for path in files {
            if !self.recent_files.contains(&path) {
                self.recent_files.push(path);
            }
        }
    }

    // --- The find widget ---

    /// `actions.find` and `editor.action.startFindReplaceAction`.
    pub fn find_start(&mut self, replace: bool) {
        let Some(seed) = self.active_editor().map(|e| e.search_seed()) else {
            return;
        };

        let seeded = seed.is_some();

        if let Some(text) = seed {
            self.find.seed(&text);
        } else {
            self.find.find = crate::find::input(&self.find.query().text);
        }

        self.find.visible = true;

        self.find.replace_visible = replace;

        self.find.field = Some(if replace && seeded {
            Field::Replace
        } else {
            Field::Find
        });

        self.focus = Focus::Editor;

        if let Some(start) = self
            .active_editor()
            .map(|e| e.selection().primary().start())
        {
            self.find.reveal_from = Some(start);
        }
    }

    pub fn find_close(&mut self) {
        self.find.visible = false;

        self.find.field = None;
    }

    /// Next or previous match: from the match list when it can tell, else searched in the
    /// background (keys wait for it, so they apply in order).
    pub fn find_step(&mut self, forward: bool) {
        if self.find.query().text.is_empty() {
            self.find_start(false);

            return;
        }

        let Some(doc) = self.active_doc() else {
            return;
        };

        let query = self.find.query();

        let Some(editor) = self.active_editor() else {
            return;
        };

        let primary = editor.selection().primary();

        let selected = (primary.start(), primary.end());

        let known = self
            .find
            .matches_for(doc, editor.version())
            .is_some()
            .then(|| self.find.step(selected, forward))
            .flatten();

        let Some(editor) = self.active_editor_mut() else {
            return;
        };

        match known {
            Some((start, end)) => editor.select_ranges(&[(start, end)]),
            None => editor.find_request(query, forward),
        }
    }

    /// `editor.action.nextSelectionMatchFindAction`: find the selection (or word) without
    /// opening the widget.
    pub fn find_selection_step(&mut self, forward: bool) {
        if let Some(seed) = self.active_editor().and_then(|e| e.search_seed()) {
            self.find.seed(&seed);
        }

        self.find_step(forward);
    }

    /// `editor.action.selectAllMatches`: a cursor on every known match.
    pub fn select_all_find_matches(&mut self) {
        let Some(doc) = self.active_doc() else {
            return;
        };

        let version = self.active_editor().map_or(0, |e| e.version());

        let matches = self.find.matches_for(doc, version).map(<[_]>::to_vec);

        if let (Some(matches), Some(editor)) = (matches, self.active_editor_mut()) {
            editor.select_ranges(&matches);

            self.find.field = None;
        }
    }

    /// `editor.action.replaceOne`: replaces the selected match, then goes to the next.
    pub fn replace_one(&mut self) {
        let query = self.find.query();

        let replace = self.find.replace_text();

        let preserve = self.find.preserve_case;

        if let Some(editor) = self.active_editor_mut() {
            let primary = editor.selection().primary();

            let change = replacement_at(editor.text(), &query, primary.start(), &replace, preserve)
                .filter(|c: &Change| c.end == primary.end() && !primary.is_empty());

            if let Some(change) = change
                && let Err(e) = editor.edit(vec![change])
            {
                self.status = e;

                return;
            }
        }

        self.find_step(true);
    }

    /// `editor.action.replaceAll`, computed in the background.
    pub fn replace_all_in_editor(&mut self) {
        let Some(doc) = self.active_doc() else {
            return;
        };

        let Some(editor) = self.active_editor() else {
            return;
        };

        let job = Job::ReplaceAll {
            doc,
            version: editor.version(),
            text: editor.text().clone(),
            query: self.find.query(),
            replace: self.find.replace_text(),
            preserve_case: self.find.preserve_case,
            save: false,
        };

        self.waiting += 1;

        self.job(job);
    }

    pub(crate) fn replaced(
        &mut self,
        doc: DocId,
        version: u64,
        changes: Option<Vec<Change>>,
        save: bool,
    ) {
        if !save {
            self.waiting = self.waiting.saturating_sub(1);
        }

        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };

        let Some(changes) = changes.filter(|_| d.editor.version() == version) else {
            return;
        };

        let count = changes.len();

        if count > 0
            && let Err(e) = d.editor.edit(changes)
        {
            self.status = e;

            return;
        }

        if save {
            self.save(doc);
        } else {
            self.status = format!("Replaced {count} occurrences");
        }
    }

    /// Starts a search for the find widget when its query or the text changed.
    pub(crate) fn update_find(&mut self) {
        if !self.find.visible {
            return;
        }

        let Some(doc) = self.active_doc() else {
            return;
        };

        let Some(editor) = self.active_editor() else {
            return;
        };

        let version = editor.version();

        let text = editor.text().clone();

        if let Some((query, cancel)) = self.find.needs_search(doc, version) {
            self.job(Job::Find {
                doc,
                version,
                text,
                query,
                cancel,
            });
        }
    }

    pub(crate) fn found(
        &mut self,
        doc: DocId,
        version: u64,
        query: editor_core::search::Query,
        result: Option<(Vec<(usize, usize)>, bool)>,
    ) {
        if !self.find.found(doc, version, query, result) || self.active_doc() != Some(doc) {
            return;
        }

        // Find as you type: the first match from where typing started.
        if let Some(from) = self.find.reveal_from.take()
            && let Some((start, end)) = self.find.first_from(from)
            && let Some(editor) = self.active_editor_mut()
        {
            editor.select_ranges(&[(start, end)]);
        }
    }

    // --- The Search view ---

    /// `workbench.action.findInFiles` (and `replaceInFiles` with `replace`).
    pub fn show_search(&mut self, replace: bool) {
        let seed = self
            .active_editor()
            .filter(|e| !e.selection().primary().is_empty())
            .and_then(|e| e.search_seed());

        if let Some(text) = &seed {
            self.search.query = crate::find::input(text);
        } else {
            let text = self.search.params().query.text;

            self.search.query = crate::find::input(&text);
        }

        self.sidebar_visible = true;

        self.side_view = SideView::Search;

        self.focus = Focus::Search;

        if replace {
            self.search.replace_visible = true;
        }

        self.search.field = if replace && seed.is_some() {
            search_view::Field::Replace
        } else {
            search_view::Field::Query
        };
    }

    /// Starts a search across files when the Search view's inputs changed.
    pub(crate) fn update_search(&mut self) {
        let Some((generation, params, cancel)) = self.search.needs_search() else {
            return;
        };

        let Some(root) = self.explorer.root.clone() else {
            self.search
                .done(generation, Err("Open a folder to search in files.".into()));

            return;
        };

        self.job(Job::SearchFiles {
            generation,
            root,
            params,
            exclude: self.settings.files_exclude(),
            cancel,
        });
    }

    /// Opens a match from the Search view, selecting it once the file has loaded.
    pub fn open_search_result(&mut self, row: Row, focus_editor: bool) {
        let Some((path, line, cols)) = self.search.location(row) else {
            return;
        };

        let focus = self.focus;

        self.open_file(path, true, true);

        if let Some(doc) = self.active_doc() {
            self.pending_reveal = Some((doc, line, cols));

            self.reveal_pending();
        }

        if !focus_editor {
            self.focus = focus;
        }
    }

    /// Selects a search match in its document once the document has loaded.
    pub(crate) fn reveal_pending(&mut self) {
        let Some((doc, line, (start, end))) = self.pending_reveal else {
            return;
        };

        if self.docs.get(&doc).is_none_or(|d| d.loading) || self.active_doc() != Some(doc) {
            return;
        }

        self.pending_reveal = None;

        if let Some(editor) = self.active_editor_mut() {
            let text = editor.text();

            let line = line.min(text.len_lines() - 1);

            let base = text.line_to_char(line);

            let limit = editor_core::text::line_end(text, line);

            let (s, e) = ((base + start).min(limit), (base + end).min(limit));

            editor.select_ranges(&[(s, e)]);

            editor.view.top = line.saturating_sub(editor.view.height / 2);

            editor.view.top_row = 0;
        }
    }

    /// `search.action.focusNextSearchResult` and `focusPreviousSearchResult`.
    pub fn search_step(&mut self, forward: bool) {
        if let Some(row) = self.search.step_match(forward) {
            let focus_editor = self.focus != Focus::Search;

            self.open_search_result(row, focus_editor);
        }
    }

    /// `search.action.replaceAll`: asks first, as VS Code does.
    pub fn prompt_replace_in_files(&mut self) {
        let count = self.search.match_count();

        if count == 0 {
            return;
        }

        let files = self.search.results.len();

        let s = |n: usize| if n == 1 { "" } else { "s" };

        self.quick_input = Some(QuickInput::pick(
            format!(
                "Replace {count} occurrence{} across {files} file{} with '{}'?",
                s(count),
                s(files),
                self.search.replace_text()
            ),
            vec!["Replace", "Cancel"],
            Accept::ReplaceInFiles,
        ));
    }

    /// Replaces every result: open documents as undoable edits that are then saved, other files
    /// on disk.
    pub(crate) fn replace_in_files(&mut self) {
        let params = self.search.params();

        let replace = self.search.replace_text();

        let preserve_case = self.search.preserve_case;

        let mut on_disk = Vec::new();

        let paths: Vec<PathBuf> = self.search.results.iter().map(|f| f.path.clone()).collect();

        for path in paths {
            let open = self
                .docs
                .iter()
                .find(|(_, d)| d.path.as_ref() == Some(&path))
                .map(|(&id, d)| (id, d.editor.version(), d.editor.text().clone()));

            match open {
                Some((doc, version, text)) => self.job(Job::ReplaceAll {
                    doc,
                    version,
                    text,
                    query: params.query.clone(),
                    replace: replace.clone(),
                    preserve_case,
                    save: true,
                }),
                None => on_disk.push(path),
            }
        }

        if !on_disk.is_empty() {
            self.job(Job::ReplaceFiles {
                paths: on_disk,
                query: params.query,
                replace,
                preserve_case,
            });
        }

        self.search.research();
    }

    // --- Navigation history ---

    fn location(&self) -> Option<Location> {
        let doc = self.active_doc()?;

        let d = self.docs.get(&doc)?;

        let text = d.editor.text();

        let pos = d.editor.selection().primary().head.min(text.len_chars());

        let line = text.char_to_line(pos);

        Some(Location {
            doc,
            path: d.path.clone(),
            line,
            col: pos - text.line_to_char(line),
        })
    }

    /// After a command: a new place when the editor changed or the cursor jumped more than ten
    /// lines; a small move updates the current place. A `jump` (Go to Line) is always a new
    /// place. Go to Line's preview is not recorded.
    pub(crate) fn record_location(&mut self, jump: bool) {
        if self.picker.is_some() {
            return;
        }

        let Some(here) = self.location() else {
            return;
        };

        match self.nav.get(self.nav_index) {
            Some(current)
                if current.doc == here.doc
                    && (!jump && current.line.abs_diff(here.line) <= NAV_DISTANCE
                        || (current.line, current.col) == (here.line, here.col)) =>
            {
                self.nav[self.nav_index] = here;
            }
            _ => {
                self.nav.truncate(self.nav_index + 1);

                self.nav.push(here);

                if self.nav.len() > NAV_LIMIT {
                    self.nav.remove(0);
                }

                self.nav_index = self.nav.len() - 1;
            }
        }
    }

    pub fn can_navigate(&self, back: bool) -> bool {
        if back {
            self.nav_index > 0
        } else {
            self.nav_index + 1 < self.nav.len()
        }
    }

    /// `workbench.action.navigateBack` and `navigateForward`.
    pub fn navigate(&mut self, back: bool) {
        if !self.can_navigate(back) {
            return;
        }

        self.nav_index = if back {
            self.nav_index - 1
        } else {
            self.nav_index + 1
        };

        let target = self.nav[self.nav_index].clone();

        let open = self.docs.contains_key(&target.doc);

        if open {
            self.show_doc(target.doc, false);
        } else if let Some(path) = target.path.clone() {
            // A closed file opens again; its document has a new ID.
            self.open_file(path, false, true);

            if let Some(doc) = self.active_doc() {
                self.nav[self.nav_index].doc = doc;
            }
        } else {
            return;
        }

        self.focus = Focus::Editor;

        if let Some(doc) = self.active_doc() {
            self.pending_reveal = Some((doc, target.line, (target.col, target.col)));

            self.reveal_pending();
        }
    }
}

impl App {
    /// Lists the active file's symbols when Go to Symbol wants them and the file has a tree.
    /// Without a grammar, or for a file too large to parse whole, there are none.
    pub(crate) fn request_symbols(&mut self) {
        if !self.picker.as_ref().is_some_and(Picker::wants_symbols) {
            return;
        }

        let Some(doc) = self.active_doc() else {
            return;
        };

        let Some(editor) = self.active_editor() else {
            return;
        };

        let language = editor.language().id;

        let text = editor.text().clone();

        let tree = editor.syntax().tree().cloned();

        let never = !editor_core::syntax::has_grammar(language)
            || text.len_bytes() > editor_core::syntax::LARGE_FILE;

        let Some(picker) = &mut self.picker else {
            return;
        };

        match tree {
            Some(tree) => {
                picker.symbols_requested = true;

                self.job(Job::Symbols {
                    doc,
                    language,
                    tree,
                    text,
                });
            }
            None if never => picker.set_symbols(Vec::new()),
            // The first parse is still running; asked again when it lands.
            None => {}
        }
    }

    pub(crate) fn symbols_listed(&mut self, doc: DocId, symbols: Vec<editor_core::syntax::Symbol>) {
        if self.active_doc() != Some(doc) {
            return;
        }

        if let Some(picker) = &mut self.picker {
            picker.set_symbols(
                symbols
                    .into_iter()
                    .map(|s| (s.name, s.kind, s.line, s.col))
                    .collect(),
            );
        }
    }
}
