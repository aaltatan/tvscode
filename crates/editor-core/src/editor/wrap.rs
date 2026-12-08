//! Rows: what the screen shows of each line. Without word wrap a visible line is one row; with
//! it a line breaks into rows at the wrap column, after spaces and punctuation where it can, and
//! continuation rows keep the line's indentation (VS Code's `wrappingIndent: "same"`). Vertical
//! movement, paging and scrolling step by rows.
//!
//! Rows are computed for the lines in use only. The rows of one very long line are kept, and an
//! edit drops only the rows it may have moved, as with column checkpoints.

use std::borrow::Cow;

use ropey::RopeSlice;
use unicode_segmentation::UnicodeSegmentation;

use super::Editor;
use crate::change::ChangeSet;
use crate::text;

/// Lines shorter than this get their rows computed each time.
const LONG_LINE: usize = 16 * 1024;

/// Chars looked at past the wrap column, for graphemes of several chars.
const LOOKAHEAD: usize = 8;

/// A row may end after these (VS Code's `wordWrapBreakAfterCharacters`, ASCII part).
const BREAK_AFTER: &str = " \t})]?|/&.,;:!%";

/// A row may end before these (`wordWrapBreakBeforeCharacters`, ASCII part).
const BREAK_BEFORE: &str = "([{+";

/// Where a row starts: char offset in its line and visual column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RowStart {
    offset: usize,
    col: usize,
}

const FIRST: RowStart = RowStart { offset: 0, col: 0 };

/// One screen row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub line: usize,
    /// Which row of its line, from 0.
    pub index: usize,
    /// Char positions of the row's text; the last row ends at the line's content end.
    pub start: usize,
    pub end: usize,
    /// Visual column of `start` in its line.
    pub start_col: usize,
    /// Blank cells before the text: the indentation of a wrapped line's continuation rows.
    pub indent: usize,
    pub last: bool,
}

/// The rows of one long line.
#[derive(Clone, Debug, Default)]
pub(super) struct RowCache {
    key: Option<(usize, usize, usize, usize)>,
    starts: Vec<RowStart>,
    complete: bool,
}

impl RowCache {
    /// Drops rows an edit may have moved: a row's start depends on the text from the previous
    /// row's start to just past the wrap column.
    pub(super) fn edited(&mut self, changes: &ChangeSet, width: usize) {
        let (Some((start, ..)), Some(first)) = (self.key, changes.changes().first()) else {
            return;
        };

        if first.start < start {
            *self = Self::default();

            return;
        }

        let at = first.start - start;

        let keep = self
            .starts
            .windows(2)
            .take_while(|w| w[0].offset + width + LOOKAHEAD < at)
            .count()
            + 1;

        self.starts.truncate(keep);

        self.complete = false;
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Where the row starting at `from` ends: the start of the next row, or `None` when the rest of
/// the line fits.
fn next_row(line: RopeSlice, from: RowStart, room: usize, tab: usize) -> Option<RowStart> {
    let len = line.len_chars();

    let take = from.offset.saturating_add(room + LOOKAHEAD).min(len);

    let window: Cow<str> = line.slice(from.offset..take).into();

    let (mut pos, mut col) = (from.offset, from.col);

    let mut opening: Option<RowStart> = None;

    let mut after = false;

    for g in window.graphemes(true) {
        let width = text::grapheme_width(g, col, tab);

        let c = g.chars().next().unwrap_or(' ');

        let blank = c == ' ' || c == '\t';

        if pos > from.offset && (after || width == 2 || BREAK_BEFORE.contains(c)) {
            opening = Some(RowStart { offset: pos, col });
        }

        // Spaces may hang past the edge, so a row never starts with the space that ended a word.
        if !blank && pos > from.offset && col + width - from.col > room {
            return Some(opening.unwrap_or(RowStart { offset: pos, col }));
        }

        after = width == 2 || BREAK_AFTER.contains(c);

        pos += g.chars().count();

        col += width;
    }

    (pos < len).then_some(RowStart { offset: pos, col })
}

impl Editor {
    /// `editor.wordWrap`: wrap at `columns` (the view width, or `editor.wordWrapColumn`), or not.
    pub fn set_wrap(&mut self, columns: Option<usize>) {
        let columns = columns.map(|c| c.max(1));

        if self.wrap != columns {
            self.wrap = columns;

            self.rows.get_mut().clear();

            self.reveal = true;

            if columns.is_some() {
                self.view.left = 0;
            }
        }
    }

    pub fn wrap(&self) -> Option<usize> {
        self.wrap
    }

    /// Cells of indentation for `line`'s continuation rows: its own, unless that leaves less
    /// than half the width.
    fn wrap_indent(&self, line: usize, width: usize) -> usize {
        let content = text::line_content(self.text(), line);

        let blanks = content
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .count();

        let indent = text::visual_col(content, blanks, self.tab_size);

        if indent * 2 <= width { indent } else { 0 }
    }

    /// Calls `f` with the row starts of `line` up to the row holding char offset `upto` (and the
    /// next one, when there is one), or all of them for `usize::MAX`, and the indentation.
    fn with_rows<R>(
        &self,
        line: usize,
        upto: usize,
        f: impl FnOnce(&[RowStart], bool, usize) -> R,
    ) -> R {
        let Some(width) = self.wrap else {
            return f(&[FIRST], true, 0);
        };

        let content = text::line_content(self.text(), line);

        let indent = self.wrap_indent(line, width);

        let room = |r: &RowStart| if r.offset == 0 { width } else { width - indent };

        let tab = self.tab_size;

        let fill = |starts: &mut Vec<RowStart>, complete: &mut bool| {
            while !*complete && starts.last().is_some_and(|r| r.offset <= upto) {
                let Some(&last) = starts.last() else {
                    break;
                };

                match next_row(content, last, room(&last), tab) {
                    Some(next) => starts.push(next),
                    None => *complete = true,
                }
            }
        };

        if content.len_chars() < LONG_LINE {
            let mut starts = vec![FIRST];

            let mut complete = false;

            fill(&mut starts, &mut complete);

            return f(&starts, complete, indent);
        }

        let key = Some((self.line_start(line), width, tab, indent));

        let mut cache = self.rows.borrow_mut();

        if cache.key != key {
            *cache = RowCache {
                key,
                starts: vec![FIRST],
                complete: false,
            };
        }

        let RowCache {
            starts, complete, ..
        } = &mut *cache;

        fill(starts, complete);

        f(starts, *complete, indent)
    }

    /// Rows in `line`.
    pub(crate) fn row_count(&self, line: usize) -> usize {
        self.with_rows(line, usize::MAX, |starts, _, _| starts.len())
    }

    /// Row `index` of `line` (its last row when past the end).
    pub fn row(&self, line: usize, index: usize) -> Row {
        let upto = if index == 0 { 0 } else { usize::MAX };

        let line_start = self.line_start(line);

        let len = text::content_len(self.text().line(line));

        self.with_rows(line, upto, |starts, complete, indent| {
            // Rows are filled up to the one holding `upto`; for row `index` look further.
            let index = index.min(starts.len() - 1);

            let start = starts[index];

            let next = starts.get(index + 1);

            Row {
                line,
                index,
                start: line_start + start.offset,
                end: line_start + next.map_or(len, |n| n.offset),
                start_col: start.col,
                indent: if index == 0 { 0 } else { indent },
                last: next.is_none() && complete,
            }
        })
    }

    /// The row showing char `pos`: a position where one row ends and the next starts is shown at
    /// the start of the next.
    pub fn row_of(&self, pos: usize) -> Row {
        let line = self.line_of(pos);

        let offset = pos - self.line_start(line);

        let index = self.with_rows(line, offset, |starts, _, _| {
            starts.partition_point(|r| r.offset <= offset) - 1
        });

        self.row(line, index)
    }

    /// The row `n` rows from `(line, index)` (up when negative), skipping folded lines, and
    /// whether it stopped at the first or last row first.
    pub(crate) fn step_row(
        &self,
        (line, index): (usize, usize),
        n: isize,
    ) -> ((usize, usize), bool) {
        if self.wrap.is_none() {
            let target = self.step_visible(line, n);

            let moved = target.abs_diff(line);

            return ((target, 0), moved < n.unsigned_abs());
        }

        let mut at = (line, index);

        for _ in 0..n.unsigned_abs() {
            let next = if n > 0 {
                if at.1 + 1 < self.row_count(at.0) {
                    (at.0, at.1 + 1)
                } else {
                    let l = self.step_visible(at.0, 1);

                    if l == at.0 {
                        return (at, true);
                    }

                    (l, 0)
                }
            } else if at.1 > 0 {
                (at.0, at.1 - 1)
            } else {
                let l = self.step_visible(at.0, -1);

                if l == at.0 {
                    return (at, true);
                }

                (l, self.row_count(l) - 1)
            };

            at = next;
        }

        (at, false)
    }

    /// Up to `count` rows from `(line, index)`, for drawing and mouse clicks.
    pub fn rows_from(&self, (line, index): (usize, usize), count: usize) -> Vec<Row> {
        if self.wrap.is_none() {
            return self
                .visible_lines(line, count)
                .into_iter()
                .map(|l| self.row(l, 0))
                .collect();
        }

        let mut rows = Vec::with_capacity(count);

        let mut at = (line, index);

        while rows.len() < count {
            rows.push(self.row(at.0, at.1));

            let (next, stopped) = self.step_row(at, 1);

            if stopped {
                break;
            }

            at = next;
        }

        rows
    }

    /// The rows in view.
    pub fn view_rows(&self) -> Vec<Row> {
        self.rows_from(self.top_row(), self.view.height.max(1))
    }

    /// The view's first row, moved onto a visible line.
    pub(crate) fn top_row(&self) -> (usize, usize) {
        let line = self.visible_at(self.view.top.min(self.last_line()), true);

        let index = if self.wrap.is_some() && line == self.view.top {
            self.view.top_row.min(self.row_count(line) - 1)
        } else {
            0
        };

        (line, index)
    }

    /// Rows from `from` to `to`, counting at most `limit`.
    fn rows_between(&self, from: (usize, usize), to: (usize, usize), limit: usize) -> usize {
        if self.wrap.is_none() {
            return self.visible_rows_between(from.0, to.0).min(limit);
        }

        let mut at = from;

        let mut n = 0;

        while at < to && n < limit {
            let (next, stopped) = self.step_row(at, 1);

            if stopped {
                break;
            }

            at = next;

            n += 1;
        }

        n
    }

    /// Scrolls the least amount that shows the primary cursor.
    pub fn scroll_to_cursor(&mut self) {
        let head = self.selection.primary().head;

        let row = self.row_of(head);

        let cursor = (row.line, row.index);

        let mut top = self.top_row();

        let height = self.view.height;

        if cursor < top {
            top = cursor;
        } else if height > 0 && self.rows_between(top, cursor, height) >= height {
            top = self.step_row(cursor, -(height as isize - 1)).0;
        }

        (self.view.top, self.view.top_row) = top;

        let col = self.visual_col(head);

        let view = &mut self.view;

        if self.wrap.is_some() {
            view.left = 0;
        } else if col < view.left {
            view.left = col;
        } else if view.width > 0 && col >= view.left + view.width {
            view.left = col + 1 - view.width;
        }
    }

    /// Screen cell of char `pos` in `row`: cells from the text area's left edge.
    pub fn cell_in_row(&self, row: &Row, pos: usize) -> usize {
        let left = if self.wrap.is_some() {
            row.start_col
        } else {
            self.view.left
        };

        (row.indent + self.visual_col(pos)).saturating_sub(left)
    }

    /// The char a click on cell `x` of `row` lands on: the nearest grapheme boundary.
    pub fn pos_in_row(&self, row: &Row, x: usize) -> usize {
        let col = if self.wrap.is_some() {
            row.start_col + x.saturating_sub(row.indent)
        } else {
            self.view.left + x
        };

        self.clamp_to_row(row, self.pos_at_col(row.line, col))
    }

    /// `pos` kept inside `row`: a row other than its line's last cannot hold the position where
    /// it ends, which shows at the start of the next.
    fn clamp_to_row(&self, row: &Row, pos: usize) -> usize {
        let end = if row.last || row.end == row.start {
            row.end
        } else {
            text::prev_boundary(self.text(), row.end).max(row.start)
        };

        pos.clamp(row.start, end)
    }

    /// Cursor up or down by rows, keeping the goal: its cell in the row. Without shift, a selection
    /// moves from its start going up and its end going down, as in VS Code.
    pub(super) fn vertical(
        &self,
        r: &crate::selection::Range,
        rows: isize,
        select: bool,
    ) -> (usize, Option<usize>) {
        let from = match (select || r.is_empty(), rows < 0) {
            (true, _) => r.head,
            (false, true) => r.start(),
            (false, false) => r.end(),
        };

        let row = self.row_of(from);

        let goal = r
            .goal
            .unwrap_or_else(|| row.indent + self.visual_col(from).saturating_sub(row.start_col));

        let (target, stopped) = self.step_row((row.line, row.index), rows);

        // At the first or last row: to the start or end of the line.
        if stopped {
            let edge = if rows < 0 {
                self.line_start(target.0)
            } else {
                self.line_end(target.0)
            };

            return (edge, None);
        }

        let to = self.row(target.0, target.1);

        let col = to.start_col.saturating_add(goal.saturating_sub(to.indent));

        (
            self.clamp_to_row(&to, self.pos_at_col(to.line, col)),
            Some(goal),
        )
    }
}
