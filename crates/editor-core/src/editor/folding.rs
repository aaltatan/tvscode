//! Code folding. Foldable ranges come from the syntax tree; collapsing one hides its lines from
//! drawing and from vertical movement. Collapsed folds are kept as char positions, so edits move
//! them, and a merged list of hidden line intervals answers "is this line hidden" by binary
//! search.

use super::Editor;
use crate::change::{Assoc, ChangeSet};
use crate::selection::{Range, Selection};

impl Editor {
    /// Whether `line` is inside a collapsed fold.
    pub fn is_hidden(&self, line: usize) -> bool {
        self.hidden_interval(line).is_some()
    }

    /// The hidden interval holding `line`, as `(first, last)` lines.
    fn hidden_interval(&self, line: usize) -> Option<(usize, usize)> {
        let i = self.hidden.partition_point(|&(first, _)| first <= line);

        let &(first, last) = self.hidden.get(i.checked_sub(1)?)?;

        (first <= line && line <= last).then_some((first, last))
    }

    /// Whether `line` heads a collapsed fold (drawn with `⋯` after it).
    pub fn is_folded(&self, line: usize) -> bool {
        self.folded_lines().any(|(header, _)| header == line)
    }

    /// Collapsed folds as `(header, last hidden line)`.
    fn folded_lines(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let text = self.text();

        self.folded
            .iter()
            .map(|&(start, end)| (text.char_to_line(start), text.char_to_line(end)))
    }

    /// Up to `count` visible lines from `from` (itself, when visible), in order.
    pub fn visible_lines(&self, from: usize, count: usize) -> Vec<usize> {
        let last = self.last_line();

        let mut out = Vec::with_capacity(count);

        let mut line = from;

        while out.len() < count && line <= last {
            match self.hidden_interval(line) {
                Some((_, end)) => line = end + 1,
                None => {
                    out.push(line);

                    line += 1;
                }
            }
        }

        out
    }

    /// The line `n` visible lines from `line` (up when negative), stopping at the ends.
    pub(crate) fn step_visible(&self, line: usize, n: isize) -> usize {
        let mut line = self.visible_at(line, n < 0);

        for _ in 0..n.unsigned_abs() {
            let next = if n < 0 {
                match line.checked_sub(1) {
                    Some(l) => self.visible_at(l, true),
                    None => break,
                }
            } else if line < self.last_line() {
                self.visible_at(line + 1, false)
            } else {
                break;
            };

            if self.is_hidden(next) {
                break;
            }

            line = next;
        }

        line
    }

    /// `line`, or the nearest visible line before it (`up`) or after it.
    fn visible_at(&self, line: usize, up: bool) -> usize {
        match self.hidden_interval(line) {
            Some((first, _)) if up => first - 1,
            Some((_, last)) if last < self.last_line() => last + 1,
            Some((first, _)) => first - 1,
            None => line,
        }
    }

    /// Visible lines in `from..to`, for placing the cursor on screen.
    pub fn visible_rows_between(&self, from: usize, to: usize) -> usize {
        if to <= from {
            return 0;
        }

        let hidden: usize = self
            .hidden
            .iter()
            .map(|&(first, last)| {
                let (a, b) = (first.max(from), (last + 1).min(to));

                b.saturating_sub(a)
            })
            .sum();

        to - from - hidden
    }

    /// Keeps the view's top on a visible line, and scrolls so the cursor's line is on screen.
    pub(super) fn scroll_lines_to(&mut self, line: usize) {
        self.view.top = self.visible_at(self.view.top.min(self.last_line()), true);

        let height = self.view.height;

        if line < self.view.top {
            self.view.top = line;
        } else if height > 0 && self.visible_rows_between(self.view.top, line) >= height {
            self.view.top = self.step_visible(line, -(height as isize - 1));
        }
    }

    /// Moves collapsed folds with an edit; a fold whose lines merged away opens.
    pub(super) fn map_folds(&mut self, changes: &ChangeSet) {
        if self.folded.is_empty() {
            return;
        }

        for f in &mut self.folded {
            // Both are line starts: text inserted there goes before the line, so they move on.
            *f = (
                changes.map(f.0, Assoc::After),
                changes.map(f.1, Assoc::After),
            );
        }
    }

    /// After the text changed: drops folds that no longer span lines and rebuilds the hidden
    /// intervals.
    pub(super) fn refresh_folds(&mut self) {
        let text = self.buffer.text();

        let len = text.len_chars();

        self.folded
            .retain(|&(s, e)| s <= len && e <= len && text.char_to_line(e) > text.char_to_line(s));

        let mut hidden: Vec<(usize, usize)> = self
            .folded_lines()
            .map(|(header, last)| (header + 1, last))
            .collect();

        hidden.sort_unstable();

        let mut merged: Vec<(usize, usize)> = Vec::with_capacity(hidden.len());

        for (first, last) in hidden {
            match merged.last_mut() {
                Some(m) if first <= m.1 + 1 => m.1 = m.1.max(last),
                _ => merged.push((first, last)),
            }
        }

        self.hidden = merged;
    }

    /// Opens collapsed folds that hide a cursor, as VS Code does when a selection lands inside.
    pub(super) fn reveal_cursors(&mut self) {
        if self.hidden.is_empty() {
            return;
        }

        let text = self.text().clone();

        let heads: Vec<usize> = self
            .selection
            .ranges()
            .iter()
            .map(|r| text.char_to_line(r.head))
            .filter(|l| self.is_hidden(*l))
            .collect();

        if heads.is_empty() {
            return;
        }

        self.folded.retain(|&(s, e)| {
            let (header, last) = (text.char_to_line(s), text.char_to_line(e));

            !heads.iter().any(|l| header < *l && *l <= last)
        });

        self.refresh_folds();
    }

    fn collapse(&mut self, ranges: &[(usize, usize)]) {
        let text = self.buffer.text();

        for &(header, last) in ranges {
            let fold = (text.line_to_char(header), text.line_to_char(last));

            if !self.folded.contains(&fold) {
                self.folded.push(fold);
            }
        }

        self.refresh_folds();

        // Cursors inside a new fold move to its header line, keeping their column.
        let ranges: Vec<Range> = self
            .selection
            .ranges()
            .iter()
            .map(|r| {
                let line = self.line_of(r.head);

                if !self.is_hidden(line) {
                    return *r;
                }

                let header = self.visible_at(line, true);

                let col =
                    (r.head - self.line_start(line)).min(self.content(header).chars().count());

                Range::cursor(self.line_start(header) + col)
            })
            .collect();

        let primary = self.selection.primary_index();

        self.select(Selection::new(ranges, primary));
    }

    fn expand(&mut self, headers: &[usize]) {
        let text = self.text().clone();

        self.folded
            .retain(|&(s, _)| !headers.contains(&text.char_to_line(s)));

        self.refresh_folds();
    }

    /// Lines of every cursor.
    fn cursor_lines(&self) -> Vec<usize> {
        self.selection
            .ranges()
            .iter()
            .map(|r| self.line_of(r.head))
            .collect()
    }

    /// Foldable ranges from the syntax tree, with their nesting level (1 outermost).
    fn fold_levels(&self) -> Vec<((usize, usize), usize)> {
        let mut ends: Vec<usize> = Vec::new();

        self.syntax
            .folds()
            .iter()
            .map(|&(header, last)| {
                while ends.last().is_some_and(|&e| e < header) {
                    ends.pop();
                }

                ends.push(last);

                ((header, last), ends.len())
            })
            .collect()
    }

    /// The innermost foldable range around `line` that is not collapsed.
    fn range_at(&self, line: usize) -> Option<(usize, usize)> {
        let folded: Vec<(usize, usize)> = self.folded_lines().collect();

        self.syntax
            .folds()
            .iter()
            .filter(|&&(h, e)| h <= line && line <= e && !folded.contains(&(h, e)))
            .max_by_key(|(h, _)| *h)
            .copied()
    }

    /// `editor.fold`: the innermost open region at each cursor.
    pub fn fold(&mut self) {
        let ranges: Vec<(usize, usize)> = self
            .cursor_lines()
            .into_iter()
            .filter_map(|l| self.range_at(l))
            .collect();

        self.collapse(&ranges);
    }

    /// `editor.unfold`: the collapsed region headed by each cursor's line.
    pub fn unfold(&mut self) {
        let lines = self.cursor_lines();

        self.expand(&lines);
    }

    /// `editor.toggleFold`.
    pub fn toggle_fold(&mut self) {
        if self.cursor_lines().iter().any(|l| self.is_folded(*l)) {
            self.unfold();
        } else {
            self.fold();
        }
    }

    /// `editor.foldRecursively` and `editor.unfoldRecursively`: the region at each cursor and
    /// every region inside it.
    pub fn fold_recursively(&mut self, fold: bool) {
        let outer: Vec<(usize, usize)> = self
            .cursor_lines()
            .into_iter()
            .filter_map(|l| {
                self.syntax
                    .folds()
                    .iter()
                    .filter(|&&(h, e)| h <= l && l <= e)
                    .max_by_key(|(h, _)| *h)
                    .copied()
            })
            .collect();

        let inside: Vec<(usize, usize)> = self
            .syntax
            .folds()
            .iter()
            .filter(|&&(h, e)| outer.iter().any(|&(oh, oe)| oh <= h && e <= oe))
            .copied()
            .collect();

        if fold {
            self.collapse(&inside);
        } else {
            let headers: Vec<usize> = inside.iter().map(|(h, _)| *h).collect();

            self.expand(&headers);
        }
    }

    /// `editor.foldAll`.
    pub fn fold_all(&mut self) {
        let all = self.syntax.folds().to_vec();

        self.collapse(&all);
    }

    /// `editor.unfoldAll`.
    pub fn unfold_all(&mut self) {
        self.folded.clear();

        self.refresh_folds();
    }

    /// `editor.foldLevelN`: every region at level `n`, except those holding a cursor.
    pub fn fold_level(&mut self, n: usize) {
        let lines = self.cursor_lines();

        let ranges: Vec<(usize, usize)> = self
            .fold_levels()
            .into_iter()
            .filter(|&((h, e), level)| level == n && !lines.iter().any(|l| h <= *l && *l <= e))
            .map(|(r, _)| r)
            .collect();

        self.collapse(&ranges);
    }
}
