//! Mouse gestures, as VS Code's internal commands for them (`_moveTo`, `_wordSelect`, ...), and
//! scrolling the view without moving the cursor (`editorScroll`).

use super::Editor;
use crate::selection::{Range, Selection};

impl Editor {
    /// `_moveTo`: a click puts a single cursor at `pos`.
    pub fn move_to(&mut self, pos: usize) {
        self.drag_anchor = None;

        self.select(Selection::single(pos));
    }

    /// `_moveToSelect`: a shift-click or a drag extends the primary selection to `pos`.
    pub fn move_to_select(&mut self, pos: usize) {
        let anchor = self.selection.primary().anchor;

        self.select(Selection::new(vec![Range::new(anchor, pos)], 0));
    }

    /// `_createCursor`: an alt-click adds a cursor at `pos`, or removes the one there.
    pub fn create_cursor(&mut self, pos: usize) {
        let ranges = self.selection.ranges();

        if ranges.len() > 1
            && let Some(i) = ranges.iter().position(|r| r.is_empty() && r.head == pos)
        {
            let mut ranges = ranges.to_vec();

            ranges.remove(i);

            self.select(Selection::new(ranges, 0));

            return;
        }

        let mut ranges = ranges.to_vec();

        ranges.push(Range::cursor(pos));

        let primary = ranges.len() - 1;

        self.select(Selection::new(ranges, primary));
    }

    /// `_wordSelect`: a double click selects the word at `pos`, or puts the cursor there.
    pub fn word_select(&mut self, pos: usize) {
        let (start, end) = self.word_range(pos).unwrap_or((pos, pos));

        self.drag_anchor = Some((start, end));

        self.select(Selection::new(vec![Range::new(start, end)], 0));
    }

    /// `_lineSelect`: a triple click (or a click on a line number) selects the line with its
    /// line break.
    pub fn line_select(&mut self, pos: usize) {
        let (start, end) = self.whole_line(pos);

        self.drag_anchor = Some((start, end));

        self.select(Selection::new(vec![Range::new(start, end)], 0));
    }

    /// `_wordSelectDrag` and `_lineSelectDrag`: dragging after a double or triple click extends
    /// by words or lines from the one first selected.
    pub fn unit_select_drag(&mut self, pos: usize, lines: bool) {
        let Some((a, b)) = self.drag_anchor else {
            return self.move_to_select(pos);
        };

        let (start, end) = if lines {
            self.whole_line(pos)
        } else {
            self.word_range(pos).unwrap_or((pos, pos))
        };

        let range = if start < a {
            Range::new(b, start)
        } else {
            Range::new(a, end.max(b))
        };

        self.select(Selection::new(vec![range], 0));
    }

    fn whole_line(&self, pos: usize) -> (usize, usize) {
        let line = self.line_of(pos);

        let end = if line < self.last_line() {
            self.line_start(line + 1)
        } else {
            self.text().len_chars()
        };

        (self.line_start(line), end)
    }

    /// `editorScroll` by rows, and `scrollLineUp`/`Down`, `scrollPageUp`/`Down`: moves the view,
    /// not the cursor.
    pub fn scroll_rows(&mut self, rows: isize) {
        (self.view.top, self.view.top_row) = self.step_row(self.top_row(), rows).0;
    }

    /// Puts `line` at the top of the view, as the scrollbar does.
    pub fn scroll_to_line(&mut self, line: usize) {
        self.view.top = line.min(self.last_line());

        self.view.top_row = 0;
    }

    pub fn scroll_pages(&mut self, pages: isize) {
        let page = self.view.height.saturating_sub(1).max(1) as isize;

        self.scroll_rows(pages * page);
    }

    /// The char position of 1-based `lineNumber` and `column`, as VS Code's positions give them,
    /// kept inside the text.
    pub fn position(&self, line_number: usize, column: usize) -> usize {
        let line = line_number.saturating_sub(1).min(self.last_line());

        let len = self.line_end(line) - self.line_start(line);

        self.line_start(line) + column.saturating_sub(1).min(len)
    }
}
