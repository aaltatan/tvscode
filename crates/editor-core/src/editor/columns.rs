//! Visual columns on very long lines. Finding the column of a position means walking the line
//! from its start, so for one long line at a time the editor keeps checkpoints: grapheme
//! boundaries with their columns, every [`EVERY`] chars. A lookup walks from the nearest one, and
//! an edit drops only the checkpoints at or after it, so typing at the end of a 10 MB line walks
//! a few thousand chars, not ten million.

use super::Editor;
use crate::change::ChangeSet;
use crate::text;

/// Lines shorter than this are walked from the start.
const LONG_LINE: usize = 16 * 1024;

/// Chars between checkpoints.
const EVERY: usize = 4096;

#[derive(Clone, Debug, Default)]
pub(super) struct Checkpoints {
    /// Char position of the line's start; `None` when empty.
    line_start: Option<usize>,
    tab_size: usize,
    /// `(char offset in the line, visual column)`, sorted.
    marks: Vec<(usize, usize)>,
}

impl Checkpoints {
    /// Drops checkpoints an edit may have moved. Offsets before the first change keep their
    /// column: the text before them is unchanged, and so are the chars on both sides of them.
    pub(super) fn edited(&mut self, changes: &ChangeSet) {
        let (Some(start), Some(first)) = (self.line_start, changes.changes().first()) else {
            return;
        };

        if first.start < start {
            *self = Self::default();

            return;
        }

        let keep = self
            .marks
            .partition_point(|&(offset, _)| start + offset < first.start);

        self.marks.truncate(keep);
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

impl Editor {
    /// `text::advance` on `line`'s content, through the checkpoints when the line is long.
    pub(crate) fn line_advance(
        &self,
        line: usize,
        max_pos: usize,
        max_col: usize,
    ) -> (usize, usize) {
        let content = text::line_content(self.text(), line);

        let tab = self.tab_size;

        if content.len_chars() < LONG_LINE {
            return text::advance(content, max_pos, max_col, tab);
        }

        let start = self.line_start(line);

        let mut cp = self.checkpoints.borrow_mut();

        if cp.line_start != Some(start) || cp.tab_size != tab {
            *cp = Checkpoints {
                line_start: Some(start),
                tab_size: tab,
                marks: Vec::new(),
            };
        }

        let i = cp
            .marks
            .partition_point(|&(p, c)| p <= max_pos && c <= max_col);

        let mut from = i.checked_sub(1).map_or((0, 0), |i| cp.marks[i]);

        loop {
            let step = from.0.saturating_add(EVERY).min(max_pos);

            let next = text::advance_from(content, from, step, max_col, tab);

            // Stopped short of the step: at the line end, the column limit or `max_pos`.
            if next.0 < step || step == max_pos {
                return next;
            }

            if cp.marks.last().is_none_or(|m| m.0 < next.0) {
                cp.marks.push(next);
            }

            from = next;
        }
    }

    /// Visual column of char `pos`.
    pub fn visual_col(&self, pos: usize) -> usize {
        let line = self.line_of(pos);

        self.line_advance(line, pos - self.line_start(line), usize::MAX)
            .1
    }

    /// Char position of the grapheme boundary at or before visual column `col` of `line`.
    pub(crate) fn pos_at_col(&self, line: usize, col: usize) -> usize {
        self.line_start(line) + self.line_advance(line, usize::MAX, col).0
    }

    /// The first grapheme of `line` that reaches visual column `col`: its char offset in the line
    /// and its column, which is less than `col` when it straddles it. For drawing from a column.
    pub fn grapheme_at_col(&self, line: usize, col: usize) -> (usize, usize) {
        self.line_advance(line, usize::MAX, col)
    }
}

#[cfg(test)]
mod tests {
    use crate::buffer::Buffer;
    use crate::editor::Editor;
    use crate::selection::{Range, Selection};
    use crate::text;

    /// Columns through checkpoints match a walk from the start, before and after edits at,
    /// before and after them.
    #[test]
    fn checkpoints_follow_edits() {
        let unit = "ab\tcd e\u{301}f 漢 xyz;";

        let line = unit.repeat(4000);

        let mut editor = Editor::new(Buffer::from_text(&format!("x\n{line}\n")));

        let check = |e: &Editor, line: usize| {
            let content = text::line_content(e.text(), line);

            let start = e.text().line_to_char(line);

            for pos in [0, 5, 4095, 4096, 9000, 20_000, 33_333, content.len_chars()] {
                let pos = text::prev_grapheme(content, (pos + 1).min(content.len_chars()));

                let col = text::visual_col(content, pos, e.tab_size);

                assert_eq!(e.visual_col(start + pos), col, "pos {pos}");

                assert_eq!(e.pos_at_col(line, col), start + pos, "col {col}");
            }
        };

        check(&editor, 1);

        let start = editor.text().line_to_char(1);

        for at in [30_000, 10, 0] {
            editor.set_selection(Selection::new(vec![Range::cursor(start + at)], 0));

            editor.type_text("\t").unwrap();

            check(&editor, 1);
        }

        editor.set_selection(Selection::new(vec![Range::cursor(0)], 0));

        editor.type_text("\n").unwrap();

        check(&editor, 2);
    }
}
