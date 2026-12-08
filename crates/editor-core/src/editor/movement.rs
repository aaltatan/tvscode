//! Cursor movement, column selection and cursor undo.

use super::{ColumnState, Editor};
use crate::selection::{Range, Selection};
use crate::text;
use crate::words;

impl Editor {
    pub fn cursor_left(&mut self, select: bool) {
        self.move_each(select, |e, r| {
            if !select && !r.is_empty() {
                (r.start(), None)
            } else {
                (text::prev_boundary(e.text(), r.head), None)
            }
        });
    }

    pub fn cursor_right(&mut self, select: bool) {
        self.move_each(select, |e, r| {
            if !select && !r.is_empty() {
                (r.end(), None)
            } else {
                (text::next_boundary(e.text(), r.head), None)
            }
        });
    }

    pub fn cursor_up(&mut self, select: bool) {
        self.move_each(select, |e, r| e.vertical(r, -1, select));
    }

    pub fn cursor_down(&mut self, select: bool) {
        self.move_each(select, |e, r| e.vertical(r, 1, select));
    }

    pub fn cursor_page_up(&mut self, select: bool) {
        let lines = self.page_lines();

        self.view.top = self.step_visible(self.view.top, -(lines as isize));

        self.move_each(select, |e, r| e.vertical(r, -(lines as isize), select));
    }

    pub fn cursor_page_down(&mut self, select: bool) {
        let lines = self.page_lines();

        self.view.top = self.step_visible(self.view.top, lines as isize);

        self.move_each(select, |e, r| e.vertical(r, lines as isize, select));
    }

    /// VS Code's Home: to the first non-whitespace character, or to column 0 when already there.
    pub fn cursor_home(&mut self, select: bool) {
        self.move_each(select, |e, r| {
            let line = e.line_of(r.head);

            let start = e.line_start(line);

            let first_non_ws = text::line_content(e.text(), line)
                .chars()
                .position(|c| c != ' ' && c != '\t')
                .unwrap_or(0);

            let head = if r.head - start == first_non_ws {
                start
            } else {
                start + first_non_ws
            };

            (head, None)
        });
    }

    /// End sticks to line ends for following vertical moves.
    pub fn cursor_end(&mut self, select: bool) {
        self.move_each(select, |e, r| {
            (e.line_end(e.line_of(r.head)), Some(usize::MAX))
        });
    }

    pub fn cursor_top(&mut self, select: bool) {
        self.move_each(select, |_, _| (0, None));
    }

    pub fn cursor_bottom(&mut self, select: bool) {
        self.move_each(select, |e, _| (e.text().len_chars(), None));
    }

    pub fn cursor_word_left(&mut self, select: bool) {
        self.move_each(select, |e, r| (e.word_start_left(r.head, true), None));
    }

    pub fn cursor_word_end_right(&mut self, select: bool) {
        self.move_each(select, |e, r| (e.word_end_right(r.head), None));
    }

    /// Start of the previous word, or the end of the previous line from a line start.
    /// With `skip_lone_separator`, a single separator before a word is skipped (`a.|b` to `|a.b`).
    pub(super) fn word_start_left(&self, pos: usize, skip_lone_separator: bool) -> usize {
        let line = self.line_of(pos);

        let start = self.line_start(line);

        let col = pos - start;

        if col == 0 {
            return if line == 0 {
                0
            } else {
                self.line_end(line - 1)
            };
        }

        let chars: Vec<char> = self.content(line).chars().collect();

        let words = words::words(&chars);

        let before = |col: usize| words.iter().rev().find(|w| w.start < col);

        let word = match before(col) {
            Some(w) if skip_lone_separator && w.is_lone_separator() => before(w.start),
            found => found,
        };

        start + word.map_or(0, |w| w.start)
    }

    /// End of the next word, or the next line start from a line end.
    pub(super) fn word_end_right(&self, pos: usize) -> usize {
        let line = self.line_of(pos);

        let start = self.line_start(line);

        let chars: Vec<char> = self.content(line).chars().collect();

        let col = pos - start;

        if col >= chars.len() {
            return if line < self.last_line() {
                self.line_start(line + 1)
            } else {
                pos
            };
        }

        let words = words::words(&chars);

        let after = |col: usize| words.iter().find(|w| w.end > col);

        let word = match after(col) {
            Some(w) if w.is_lone_separator() => after(w.end),
            found => found,
        };

        start + word.map_or(chars.len(), |w| w.end)
    }

    /// Box selection: moves the head of the column selection by lines and visual columns.
    pub fn column_select(&mut self, lines: isize, cols: isize) {
        let mut state = self.column.unwrap_or_else(|| {
            let primary = self.selection.primary();

            let at = |pos| (self.line_of(pos), self.visual_col(pos));

            ColumnState {
                anchor: at(primary.anchor),
                head: at(primary.head),
            }
        });

        let line = (state.head.0 as isize + lines).clamp(0, self.last_line() as isize);

        state.head = (
            line as usize,
            (state.head.1 as isize + cols).max(0) as usize,
        );

        let (from, to) = (
            state.anchor.0.min(state.head.0),
            state.anchor.0.max(state.head.0),
        );

        let low = state.anchor.1.min(state.head.1);

        let mut ranges = Vec::new();

        let mut primary = 0;

        for line in from..=to {
            let content = self.content(line);

            let width = text::visual_col(&content, usize::MAX, self.tab_size);

            // Lines too short to reach the box are skipped, except the head's line.
            if width < low && line != state.head.0 {
                continue;
            }

            let start = self.line_start(line);

            let pos = |col| start + text::char_at_col(&content, col, self.tab_size);

            if line == state.head.0 {
                primary = ranges.len();
            }

            ranges.push(Range::new(pos(state.anchor.1), pos(state.head.1)));
        }

        self.select(Selection::new(ranges, primary));

        self.column = Some(state);
    }

    pub fn column_select_page(&mut self, down: bool) {
        let lines = self.page_lines() as isize;

        self.column_select(if down { lines } else { -lines }, 0);
    }

    pub fn cursor_undo(&mut self) {
        if let Some(previous) = self.cursor_undo.pop() {
            let current = std::mem::replace(&mut self.selection, previous);

            self.cursor_redo.push(current);
        }
    }

    pub fn cursor_redo(&mut self) {
        if let Some(next) = self.cursor_redo.pop() {
            let current = std::mem::replace(&mut self.selection, next);

            self.cursor_undo.push(current);
        }
    }

    fn page_lines(&self) -> usize {
        self.view.height.saturating_sub(1).max(1)
    }

    /// Moves every head with `f`, which returns the new head and goal column.
    pub(super) fn move_each(
        &mut self,
        select: bool,
        f: impl Fn(&Self, &Range) -> (usize, Option<usize>),
    ) {
        let ranges = self
            .selection
            .ranges()
            .iter()
            .map(|r| {
                let (head, goal) = f(self, r);

                let anchor = if select { r.anchor } else { head };

                Range { anchor, head, goal }
            })
            .collect();

        self.select(Selection::new(ranges, self.selection.primary_index()));
    }

    /// VS Code: without shift, a selection moves from its start going up and its end going down.
    pub(super) fn vertical(&self, r: &Range, lines: isize, select: bool) -> (usize, Option<usize>) {
        let from = match (select || r.is_empty(), lines < 0) {
            (true, _) => r.head,
            (false, true) => r.start(),
            (false, false) => r.end(),
        };

        let goal = r.goal.unwrap_or_else(|| self.visual_col(from));

        let line = self.line_of(from);

        // Folded lines are skipped; at the first or last visible line, to its start or end.
        if !self.hidden.is_empty() {
            let target = self.step_visible(line, lines);

            if target == line && lines != 0 {
                let edge = if lines < 0 {
                    self.line_start(line)
                } else {
                    self.line_end(line)
                };

                return (edge, None);
            }

            let col = text::char_at_col(&self.content(target), goal, self.tab_size);

            return (self.line_start(target) + col, Some(goal));
        }

        let target = line as isize + lines;

        if target < 0 {
            return (0, None);
        }

        if target as usize > self.last_line() {
            return (self.text().len_chars(), None);
        }

        let target = target as usize;

        let col = text::char_at_col(&self.content(target), goal, self.tab_size);

        (self.line_start(target) + col, Some(goal))
    }
}
