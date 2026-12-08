//! A buffer with its selections, viewport and undo history, and the commands that act on them.
//! Every command works on the whole selection list.

mod assist;
mod columns;
mod edits;
mod folding;
pub(crate) mod lines;
mod movement;
mod pointer;
mod select;
#[cfg(test)]
mod tests;
mod wrap;

use std::cell::RefCell;
use std::mem;

use ropey::Rope;

use crate::buffer::Buffer;
use crate::change::{Assoc, Change, ChangeSet};
use crate::language::{self, Language};
use crate::search::Query;
use crate::selection::{Range, Selection};
use crate::syntax::{self, Syntax, SyntaxRequest, SyntaxResult};
use crate::text;
use crate::view::Viewport;

pub use assist::Marker;
pub use edits::{ClipboardData, title_case};
pub use lines::CommentMode;
pub use select::{SearchRequest, SearchResult};
pub use wrap::Row;

/// VS Code's default `editor.tabSize`.
const TAB_SIZE: usize = 4;

const READ_ONLY: &str = "Read-only: the file is not valid UTF-8";

/// Cursor states kept for `cursorUndo`, as in VS Code.
const CURSOR_HISTORY: usize = 50;

/// How far word commands look on each side of the cursor.
const WORD_WINDOW: usize = 1000;

/// VS Code's edit operation types, which decide where undo groups split.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditKind {
    Other,
    TypingOther,
    TypingFirstSpace,
    TypingConsecutiveSpace,
    Enter,
    DeletingLeft,
    DeletingRight,
}

impl EditKind {
    fn is_typing(self) -> bool {
        matches!(
            self,
            Self::TypingOther | Self::TypingFirstSpace | Self::TypingConsecutiveSpace | Self::Enter
        )
    }

    fn normalized(self) -> Self {
        match self {
            Self::TypingConsecutiveSpace => Self::TypingFirstSpace,
            Self::Enter => Self::TypingOther,
            kind => kind,
        }
    }

    /// VS Code's `shouldPushStackElementBetween`. Other edits and Enter always start a group.
    fn starts_group(prev: Self, next: Self) -> bool {
        if prev == Self::Other || next == Self::Other || next == Self::Enter {
            return true;
        }

        if prev.is_typing() && !next.is_typing() {
            return true;
        }

        // `abc |d` stays one group; `abc  |d` splits after the spaces.
        if prev == Self::TypingFirstSpace {
            return false;
        }

        prev.normalized() != next.normalized()
    }
}

/// One undo step: the change sets applied, their inverses, and the selections around them.
#[derive(Clone, Debug)]
struct Group {
    id: u64,
    redo: Vec<ChangeSet>,
    undo: Vec<ChangeSet>,
    before: Selection,
    after: Selection,
}

/// Box selection in lines and visual columns. The head column may be past a line's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ColumnState {
    anchor: (usize, usize),
    head: (usize, usize),
}

/// The state of one view of the buffer, kept aside while another view of it is active.
#[derive(Clone, Debug)]
struct ViewState {
    id: u64,
    selection: Selection,
    view: Viewport,
    column: Option<ColumnState>,
    find_session: Option<Query>,
    expand_stack: Vec<Selection>,
    auto_closed: Vec<usize>,
    cursor_undo: Vec<Selection>,
    cursor_redo: Vec<Selection>,
}

/// One buffer and its history, shown in one or more views. The active view's state lives in
/// the fields below; the other views are parked and follow every edit.
#[derive(Clone, Debug)]
pub struct Editor {
    buffer: Buffer,
    view_id: u64,
    next_view_id: u64,
    parked: Vec<ViewState>,
    selection: Selection,
    pub view: Viewport,
    pub tab_size: usize,
    pub insert_spaces: bool,
    language: Language,
    undo_stack: Vec<Group>,
    redo_stack: Vec<Group>,
    last_kind: EditKind,
    next_group_id: u64,
    /// ID of the last applied undo group: equal IDs mean equal text.
    state: u64,
    saved_state: u64,
    /// The version with nothing to undo: 0, or the text last loaded.
    base_state: u64,
    cursor_undo: Vec<Selection>,
    cursor_redo: Vec<Selection>,
    column: Option<ColumnState>,
    /// Query of the running `Ctrl+D` session.
    find_session: Option<Query>,
    expand_stack: Vec<Selection>,
    /// Positions of closing characters inserted by auto-closing, which typing may overtype.
    auto_closed: Vec<usize>,
    request: Option<SearchRequest>,
    syntax: Syntax,
    /// Collapsed folds as char positions: the header line's start and the last hidden line's start.
    folded: Vec<(usize, usize)>,
    /// Hidden line intervals `(first, last)`, sorted and merged, from `folded`.
    hidden: Vec<(usize, usize)>,
    /// Column checkpoints on one long line.
    checkpoints: RefCell<columns::Checkpoints>,
    /// `editor.wordWrap` column, and the rows of one long line.
    wrap: Option<usize>,
    rows: RefCell<wrap::RowCache>,
    /// `editor.tabSize`, `editor.insertSpaces` and `editor.detectIndentation`.
    indentation: (usize, bool, bool),
    /// The selection or text changed: the view should scroll to the cursor.
    reveal: bool,
    /// The word or line a double or triple click selected, which dragging extends from.
    drag_anchor: Option<(usize, usize)>,
    /// Edits not yet sent to the language server, in its position encoding; `None` without one.
    sync: Option<(crate::lsp::Encoding, crate::lsp::Pending)>,
    /// Diagnostics, sorted by start.
    markers: Vec<Marker>,
    snippet: Option<assist::Session>,
}

impl Editor {
    pub fn new(buffer: Buffer) -> Self {
        let (insert_spaces, tab_size) =
            language::detect_indentation(buffer.text()).unwrap_or((true, TAB_SIZE));

        Self {
            buffer,
            view_id: 0,
            next_view_id: 0,
            parked: Vec::new(),
            selection: Selection::single(0),
            view: Viewport::default(),
            tab_size,
            insert_spaces,
            language: language::PLAINTEXT,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_kind: EditKind::Other,
            next_group_id: 0,
            state: 0,
            saved_state: 0,
            base_state: 0,
            cursor_undo: Vec::new(),
            cursor_redo: Vec::new(),
            column: None,
            find_session: None,
            expand_stack: Vec::new(),
            auto_closed: Vec::new(),
            request: None,
            syntax: Syntax::default(),
            folded: Vec::new(),
            hidden: Vec::new(),
            checkpoints: RefCell::default(),
            wrap: None,
            rows: RefCell::default(),
            indentation: (TAB_SIZE, true, true),
            reveal: true,
            drag_anchor: None,
            sync: None,
            markers: Vec::new(),
            snippet: None,
        }
    }

    /// Sets the indentation settings and applies them: detected from the text when allowed and
    /// found, else as set.
    pub fn set_indentation(&mut self, tab_size: usize, insert_spaces: bool, detect: bool) {
        self.indentation = (tab_size.max(1), insert_spaces, detect);

        self.apply_indentation();
    }

    fn apply_indentation(&mut self) {
        let (tab_size, insert_spaces, detect) = self.indentation;

        let found = detect
            .then(|| language::detect_indentation(self.text()))
            .flatten();

        (self.insert_spaces, self.tab_size) = found.unwrap_or((insert_spaces, tab_size));
    }

    /// Whether the cursor should be scrolled into view, clearing the request. The view stays
    /// where scrolling put it until the selection or text changes.
    pub fn take_reveal(&mut self) -> bool {
        mem::take(&mut self.reveal)
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn text(&self) -> &Rope {
        self.buffer.text()
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn set_language(&mut self, language: Language) {
        self.language = language;

        self.syntax.set_language(language.id);
    }

    pub fn syntax(&self) -> &Syntax {
        &self.syntax
    }

    /// A parse and highlight to run off the UI thread, when the text changed or the view moved
    /// past the highlighted lines.
    pub fn syntax_request(&mut self) -> Option<SyntaxRequest> {
        let top = self.view.top;

        let last = self.view_rows().last().map_or(top, |r| r.line + 1);

        let view = top..last.max(top + 1);

        // Long lines are highlighted around the cursor, or around the view when the cursor is off it.
        let head = self.selection.primary().head;

        let focus = if view.contains(&self.line_of(head)) {
            head
        } else {
            self.line_start(top) + self.grapheme_at_col(top, self.view.left).0
        };

        self.syntax.request(self.buffer.text(), view, focus)
    }

    pub fn apply_syntax(&mut self, result: SyntaxResult) {
        self.syntax.apply(result);
    }

    /// `editor.action.jumpToBracket`: from a bracket to its partner, else to the bracket
    /// enclosing the cursor.
    pub fn jump_to_bracket(&mut self) {
        let Some(tree) = self.syntax.tree() else {
            return;
        };

        let text = self.buffer.text();

        let ranges = self
            .selection
            .ranges()
            .iter()
            .map(|r| {
                let target = syntax::matching_bracket(tree, text, r.head)
                    .map(|(_, partner)| partner)
                    .or_else(|| {
                        let (start, _) = syntax::enclosing_bracket(tree, text, r.head)?;

                        Some(start)
                    });

                target.map_or(*r, Range::cursor)
            })
            .collect();

        self.select(Selection::new(ranges, self.selection.primary_index()));
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    /// Replaces the selection without recording it for `cursorUndo`.
    pub fn set_selection(&mut self, selection: Selection) {
        self.selection = self.clamped(selection);

        self.reveal = true;
    }

    /// Selects char ranges, e.g. find matches; the first is primary. Recorded for `cursorUndo`.
    pub fn select_ranges(&mut self, ranges: &[(usize, usize)]) {
        if ranges.is_empty() {
            return;
        }

        let ranges = ranges.iter().map(|&(s, e)| Range::new(s, e)).collect();

        self.select(Selection::new(ranges, 0));
    }

    /// Applies changes as one undoable edit, e.g. a replace; selections move with the text.
    pub fn edit(&mut self, changes: Vec<Change>) -> Result<(), String> {
        self.push_undo_stop();

        let result = self.transact(EditKind::Other, changes, Self::mapped_selection);

        self.push_undo_stop();

        result
    }

    /// Identifies the text state: equal after undoing back to it.
    pub fn version(&self) -> u64 {
        self.state
    }

    pub fn is_dirty(&self) -> bool {
        self.state != self.saved_state
    }

    pub fn mark_saved(&mut self, version: u64) {
        self.saved_state = version;
    }

    /// The next edit starts a new undo group. Called on save, so saved text has its own version.
    pub fn push_undo_stop(&mut self) {
        self.last_kind = EditKind::Other;
    }

    /// Line and visual column of the primary cursor.
    pub fn cursor_position(&self) -> (usize, usize) {
        let head = self.selection.primary().head;

        let line = self.text().char_to_line(head);

        (line, self.visual_col(head))
    }

    pub fn undo(&mut self) -> Result<(), String> {
        let Some(group) = self.undo_stack.pop() else {
            return Ok(());
        };

        for changes in group.undo.iter().rev() {
            self.apply(changes);
        }

        self.state = self.next_group_id_of_top();

        self.after_history_step(group.before.clone());

        self.redo_stack.push(group);

        Ok(())
    }

    pub fn redo(&mut self) -> Result<(), String> {
        let Some(group) = self.redo_stack.pop() else {
            return Ok(());
        };

        for changes in &group.redo {
            self.apply(changes);
        }

        self.state = group.id;

        self.after_history_step(group.after.clone());

        self.undo_stack.push(group);

        Ok(())
    }

    fn after_history_step(&mut self, selection: Selection) {
        self.snippet = None;

        self.selection = self.clamped(selection);

        self.reveal_cursors();

        self.last_kind = EditKind::Other;

        self.clear_transient();

        self.auto_closed.clear();

        self.cursor_undo.clear();

        self.cursor_redo.clear();
    }

    /// A selection change that is not an edit: recorded for `cursorUndo`, ends undo grouping.
    pub(crate) fn select(&mut self, selection: Selection) {
        let selection = self.clamped(selection);

        if selection != self.selection {
            let previous = mem::replace(&mut self.selection, selection);

            self.cursor_undo.push(previous);

            if self.cursor_undo.len() > CURSOR_HISTORY {
                self.cursor_undo.remove(0);
            }

            self.cursor_redo.clear();
        }

        self.last_kind = EditKind::Other;

        self.auto_closed.clear();

        self.clear_transient();

        self.check_snippet();

        self.reveal_cursors();
    }

    /// Drops state that only lives while the user repeats one kind of command.
    fn clear_transient(&mut self) {
        self.column = None;

        self.find_session = None;

        self.expand_stack.clear();
    }

    fn clamped(&self, selection: Selection) -> Selection {
        let len = self.text().len_chars();

        if selection.ranges().iter().all(|r| r.end() <= len) {
            return selection;
        }

        let ranges = selection
            .ranges()
            .iter()
            .map(|r| Range {
                anchor: r.anchor.min(len),
                head: r.head.min(len),
                goal: r.goal,
            })
            .collect();

        Selection::new(ranges, selection.primary_index())
    }

    /// Applies `changes` as one edit. `after` builds the new selection from the applied change set.
    fn transact(
        &mut self,
        kind: EditKind,
        changes: Vec<Change>,
        after: impl FnOnce(&Self, &ChangeSet) -> Selection,
    ) -> Result<(), String> {
        if self.buffer.read_only() {
            return Err(READ_ONLY.into());
        }

        let changes = ChangeSet::new(changes);

        if changes.is_empty() {
            return Ok(());
        }

        let inverse = changes.inverse(self.text());

        let before = self.selection.clone();

        self.apply(&changes);

        let selection = after(self, &changes);

        let selection = self.clamped(selection);

        self.auto_closed = self
            .auto_closed
            .iter()
            .map(|&p| changes.map(p, Assoc::After))
            .collect();

        self.redo_stack.clear();

        match self.undo_stack.last_mut() {
            Some(group) if !EditKind::starts_group(self.last_kind, kind) => {
                group.redo.push(changes);

                group.undo.push(inverse);

                group.after = selection.clone();
            }
            _ => {
                self.next_group_id += 1;

                self.undo_stack.push(Group {
                    id: self.next_group_id,
                    redo: vec![changes],
                    undo: vec![inverse],
                    before,
                    after: selection.clone(),
                });
            }
        }

        self.state = self.next_group_id_of_top();

        self.last_kind = kind;

        self.selection = selection;

        self.clear_transient();

        self.check_snippet();

        self.reveal_cursors();

        self.cursor_undo.clear();

        self.cursor_redo.clear();

        Ok(())
    }

    /// The version of the text the undo stack leads to: its top group, or the text as loaded.
    fn next_group_id_of_top(&self) -> u64 {
        self.undo_stack.last().map_or(self.base_state, |g| g.id)
    }

    /// Replaces each range with a change. The new selection is placed by offsets into the
    /// inserted text, `(anchor, head)`, or at its end when `None`.
    fn replace_each(
        &mut self,
        kind: EditKind,
        f: impl Fn(&Self, &Range) -> (Change, Option<(usize, usize)>),
    ) -> Result<(), String> {
        let items: Vec<(Change, Option<(usize, usize)>)> =
            self.selection.ranges().iter().map(|r| f(self, r)).collect();

        // Changes follow the sorted ranges, so a running delta gives each one's new start.
        let mut delta = 0isize;

        let mut ranges = Vec::with_capacity(items.len());

        for (change, rel) in &items {
            let start = (change.start as isize + delta).max(0) as usize;

            let inserted = change.text.chars().count();

            ranges.push(match rel {
                Some((a, h)) => Range::new(start + a, start + h),
                None => Range::cursor(start + inserted),
            });

            delta += inserted as isize - (change.end - change.start) as isize;
        }

        let selection = Selection::new(ranges, self.selection.primary_index());

        self.transact(kind, items.into_iter().map(|(c, _)| c).collect(), |_, _| {
            selection
        })
    }

    /// Maps the selection through `changes`.
    fn mapped_selection(&self, changes: &ChangeSet) -> Selection {
        map_selection(&self.selection, changes)
    }

    /// Applies changes to the buffer and moves the parked views' selections with them.
    fn apply(&mut self, changes: &ChangeSet) {
        self.checkpoints.get_mut().edited(changes);

        if let Some(width) = self.wrap {
            self.rows.get_mut().edited(changes, width);
        }

        self.syntax.edit(self.buffer.text(), changes);

        self.record_sync(changes);

        self.map_markers(changes);

        self.map_folds(changes);

        self.buffer.apply(changes);

        if !self.folded.is_empty() {
            self.refresh_folds();
        }

        for v in &mut self.parked {
            v.selection = map_selection(&v.selection, changes);

            v.auto_closed.clear();

            v.column = None;

            v.cursor_undo.clear();

            v.cursor_redo.clear();
        }
    }

    /// ID of the active view.
    pub fn view_id(&self) -> u64 {
        self.view_id
    }

    pub fn view_count(&self) -> usize {
        1 + self.parked.len()
    }

    /// Adds a view with a copy of the active view's selection and scroll position.
    pub fn add_view(&mut self) -> u64 {
        self.next_view_id += 1;

        self.parked.push(ViewState {
            id: self.next_view_id,
            selection: self.selection.clone(),
            view: self.view,
            column: None,
            find_session: None,
            expand_stack: Vec::new(),
            auto_closed: Vec::new(),
            cursor_undo: Vec::new(),
            cursor_redo: Vec::new(),
        });

        self.next_view_id
    }

    /// Makes view `id` the one commands act on. False when there is no such view.
    pub fn activate_view(&mut self, id: u64) -> bool {
        if id == self.view_id {
            return true;
        }

        let Some(i) = self.parked.iter().position(|v| v.id == id) else {
            return false;
        };

        let mut v = self.parked.swap_remove(i);

        self.swap_view(&mut v);

        self.parked.push(v);

        true
    }

    /// Removes a view. Removing the active one activates another, if any is left.
    pub fn remove_view(&mut self, id: u64) {
        if id != self.view_id {
            self.parked.retain(|v| v.id != id);
        } else if let Some(mut v) = self.parked.pop() {
            self.swap_view(&mut v);
        }
    }

    fn swap_view(&mut self, v: &mut ViewState) {
        mem::swap(&mut self.view_id, &mut v.id);

        mem::swap(&mut self.selection, &mut v.selection);

        mem::swap(&mut self.view, &mut v.view);

        mem::swap(&mut self.column, &mut v.column);

        mem::swap(&mut self.find_session, &mut v.find_session);

        mem::swap(&mut self.expand_stack, &mut v.expand_stack);

        mem::swap(&mut self.auto_closed, &mut v.auto_closed);

        mem::swap(&mut self.cursor_undo, &mut v.cursor_undo);

        mem::swap(&mut self.cursor_redo, &mut v.cursor_redo);
    }

    /// Replaces the whole text, e.g. when a file finishes loading. Clears the history, detects
    /// the indentation again and keeps every view, with cursors moved to the start.
    pub fn replace_buffer(&mut self, buffer: Buffer) {
        self.sync_full();

        self.markers.clear();

        self.snippet = None;

        self.checkpoints.get_mut().clear();

        self.rows.get_mut().clear();

        self.syntax.reset();

        self.folded.clear();

        self.hidden.clear();

        self.buffer = buffer;

        self.apply_indentation();

        self.undo_stack.clear();

        self.redo_stack.clear();

        self.next_group_id += 1;

        self.state = self.next_group_id;

        self.base_state = self.state;

        self.saved_state = self.state;

        self.last_kind = EditKind::Other;

        for v in &mut self.parked {
            v.selection = Selection::single(0);

            v.view.top = 0;

            v.view.top_row = 0;

            v.view.left = 0;
        }

        self.selection = Selection::single(0);

        self.view.top = 0;

        self.view.top_row = 0;

        self.view.left = 0;

        self.clear_transient();

        self.auto_closed.clear();

        self.cursor_undo.clear();

        self.cursor_redo.clear();
    }

    /// Takes in the file's new contents after it changed on disk, when the text is still at
    /// `version`. `change` (from `change::diff`) turns the current text into the new one and is
    /// applied as one undoable edit, as VS Code does; the result counts as saved.
    pub fn reload(&mut self, buffer: Buffer, change: Option<Change>, version: u64) -> bool {
        if version != self.version() {
            return false;
        }

        if self.buffer.read_only() || buffer.read_only() {
            // Read-only text cannot be edited, so start over with the new contents.
            self.replace_buffer(buffer);

            return true;
        }

        if let Some(change) = change {
            self.push_undo_stop();

            if self
                .transact(EditKind::Other, vec![change], Self::mapped_selection)
                .is_err()
            {
                return false;
            }

            self.push_undo_stop();
        }

        // Same text; this also takes the file's line ending and BOM.
        self.buffer = buffer;

        self.saved_state = self.state;

        true
    }

    fn line_of(&self, pos: usize) -> usize {
        self.text().char_to_line(pos)
    }

    fn line_start(&self, line: usize) -> usize {
        self.text().line_to_char(line)
    }

    fn line_end(&self, line: usize) -> usize {
        text::line_end(self.text(), line)
    }

    /// The chars of `pos`'s line within [`WORD_WINDOW`] of it, and the position of the first.
    /// Word commands look no further, so they stay fast on very long lines.
    fn word_window(&self, pos: usize) -> (usize, Vec<char>) {
        let line = self.line_of(pos);

        let (start, end) = (self.line_start(line), self.line_end(line));

        let from = pos.saturating_sub(WORD_WINDOW).max(start);

        let to = pos.saturating_add(WORD_WINDOW).min(end).max(from);

        (from, self.text().slice(from..to).chars().collect())
    }

    fn content(&self, line: usize) -> String {
        text::line_string(self.text(), line).into_owned()
    }

    fn last_line(&self) -> usize {
        self.text().len_lines() - 1
    }

    fn eol(&self) -> &'static str {
        self.buffer.line_ending().as_str()
    }

    /// One level of indentation: a tab, or `tab_size` spaces.
    fn indent_unit(&self) -> String {
        if self.insert_spaces {
            " ".repeat(self.tab_size)
        } else {
            "\t".into()
        }
    }

    /// Line ranges covered by the selections, inclusive, merged where they share a line.
    /// A selection ending at the start of a line does not cover that line, as in VS Code.
    fn line_blocks(&self) -> Vec<(usize, usize)> {
        self.blocks(false)
    }

    /// Like `line_blocks`, also merging blocks on consecutive lines (for moving lines).
    fn touching_line_blocks(&self) -> Vec<(usize, usize)> {
        self.blocks(true)
    }

    fn blocks(&self, merge_touching: bool) -> Vec<(usize, usize)> {
        let reach = usize::from(merge_touching);

        let mut blocks: Vec<(usize, usize)> = Vec::new();

        for r in self.selection.ranges() {
            let first = self.line_of(r.start());

            let mut last = self.line_of(r.end());

            if !r.is_empty() && last > first && r.end() == self.line_start(last) {
                last -= 1;
            }

            match blocks.last_mut() {
                Some(block) if first <= block.1 + reach => block.1 = block.1.max(last),
                _ => blocks.push((first, last)),
            }
        }

        blocks
    }

    /// Takes the search a command asked for, to run off the UI thread.
    pub fn take_search(&mut self) -> Option<SearchRequest> {
        self.request.take()
    }
}

/// Maps a selection through `changes`. A non-empty range keeps its start before text inserted
/// exactly there, so indenting a selected block keeps it selected.
fn map_selection(selection: &Selection, changes: &ChangeSet) -> Selection {
    let map_range = |r: &Range| {
        let start_assoc = if r.is_empty() {
            Assoc::After
        } else {
            Assoc::Before
        };

        let start = changes.map(r.start(), start_assoc);

        let end = changes.map(r.end(), Assoc::After);

        if r.head < r.anchor {
            Range::new(end, start)
        } else {
            Range::new(start, end)
        }
    };

    Selection::new(
        selection.ranges().iter().map(map_range).collect(),
        selection.primary_index(),
    )
}

/// Converts `\r\n` and `\r` to `\n`, then `\n` to `eol`.
fn normalize_eol(text: &str, eol: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");

    if eol == "\n" {
        text
    } else {
        text.replace('\n', eol)
    }
}
