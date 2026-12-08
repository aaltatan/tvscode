//! Line operations: indent, comments, move, copy, delete, insert, join, trim and sort.

use super::{EditKind, Editor};
use crate::change::{Assoc, Change};
use crate::selection::{Range, Selection};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CommentMode {
    Toggle,
    Add,
    Remove,
}

impl Editor {
    /// `editor.action.indentLines`. In a multi-line block, empty lines stay empty.
    pub fn indent_lines(&mut self) -> Result<(), String> {
        let unit = self.indent_unit();

        let mut changes = Vec::new();

        for (first, last) in self.line_blocks() {
            for line in first..=last {
                if first != last && self.content(line).is_empty() {
                    continue;
                }

                let at = self.line_start(line);

                changes.push(insert(at, &unit));
            }
        }

        self.transact(EditKind::Other, changes, |e, c| e.mapped_selection(c))
    }

    /// `outdent` and `editor.action.outdentLines`: removes one tab, or spaces back to the
    /// previous tab stop.
    pub fn outdent_lines(&mut self) -> Result<(), String> {
        let mut changes = Vec::new();

        for (first, last) in self.line_blocks() {
            for line in first..=last {
                let content = self.content(line);

                let remove = if content.starts_with('\t') {
                    1
                } else {
                    let spaces = content.chars().take_while(|c| *c == ' ').count();

                    if spaces == 0 {
                        0
                    } else {
                        spaces - (spaces - 1) / self.tab_size * self.tab_size
                    }
                };

                let at = self.line_start(line);

                changes.push(span(at, at + remove, ""));
            }
        }

        self.transact(EditKind::Other, changes, |e, c| e.mapped_selection(c))
    }

    /// `editor.action.commentLine` and its add and remove variants. Lines are commented at the
    /// block's smallest indentation; blank lines are skipped unless all lines are blank.
    pub fn line_comment(&mut self, mode: CommentMode) -> Result<(), String> {
        let Some(token) = self.language.line_comment else {
            return match (mode, self.language.block_comment) {
                (CommentMode::Toggle, Some(_)) => self.block_comment(),
                _ => Ok(()),
            };
        };

        let mut changes = Vec::new();

        for (first, last) in self.line_blocks() {
            let lines: Vec<(usize, String)> =
                (first..=last).map(|l| (l, self.content(l))).collect();

            let mut targets: Vec<&(usize, String)> =
                lines.iter().filter(|(_, c)| !c.trim().is_empty()).collect();

            if targets.is_empty() {
                targets = lines.iter().collect();
            }

            let commented = |c: &str| c.trim_start().starts_with(token);

            let remove = match mode {
                CommentMode::Toggle => targets.iter().all(|(_, c)| commented(c)),
                CommentMode::Add => false,
                CommentMode::Remove => true,
            };

            let indent = |c: &str| c.chars().take_while(|ch| ch.is_whitespace()).count();

            if remove {
                for (line, content) in targets.iter().filter(|(_, c)| commented(c)) {
                    let at = self.line_start(*line) + indent(content);

                    let rest = &content.trim_start()[token.len()..];

                    let len = token.chars().count() + usize::from(rest.starts_with(' '));

                    changes.push(span(at, at + len, ""));
                }
            } else {
                let min = targets.iter().map(|(_, c)| indent(c)).min().unwrap_or(0);

                for (line, _) in &targets {
                    changes.push(insert(self.line_start(*line) + min, &format!("{token} ")));
                }
            }
        }

        self.transact(EditKind::Other, changes, |e, c| e.mapped_selection(c))
    }

    /// `editor.action.blockComment`: wraps each selection, or unwraps an already wrapped one.
    pub fn block_comment(&mut self) -> Result<(), String> {
        let Some((open, close)) = self.language.block_comment else {
            return Ok(());
        };

        self.replace_each(EditKind::Other, |e, r| {
            let text = e.text().slice(r.start()..r.end()).to_string();

            let trimmed = text.trim();

            if !r.is_empty()
                && trimmed.len() >= open.len() + close.len()
                && trimmed.starts_with(open)
                && trimmed.ends_with(close)
            {
                let inner = &trimmed[open.len()..trimmed.len() - close.len()];

                let inner = inner.strip_prefix(' ').unwrap_or(inner);

                let inner = inner.strip_suffix(' ').unwrap_or(inner);

                let len = inner.chars().count();

                return (span(r.start(), r.end(), inner), Some((0, len)));
            }

            let start = open.chars().count() + 1;

            let len = text.chars().count();

            let rel = if r.head < r.anchor {
                (start + len, start)
            } else {
                (start, start + len)
            };

            (
                span(r.start(), r.end(), &format!("{open} {text} {close}")),
                Some(rel),
            )
        })
    }

    pub fn move_lines(&mut self, down: bool) -> Result<(), String> {
        let eol = self.eol();

        let mut changes = Vec::new();

        let mut shifts = Vec::new();

        for (first, last) in self.touching_line_blocks() {
            if (!down && first == 0) || (down && last == self.last_line()) {
                shifts.push((first, last, 0isize));

                continue;
            }

            let block = self.block_text(first, last);

            if down {
                let below = self.content(last + 1);

                changes.push(span(
                    self.line_start(first),
                    self.line_end(last + 1),
                    &format!("{below}{eol}{block}"),
                ));

                shifts.push((first, last, (below.chars().count() + eol.len()) as isize));
            } else {
                let above = self.content(first - 1);

                changes.push(span(
                    self.line_start(first - 1),
                    self.line_end(last),
                    &format!("{block}{eol}{above}"),
                ));

                shifts.push((first, last, -((above.chars().count() + eol.len()) as isize)));
            }
        }

        let selection = self.shifted_selection(&shifts);

        self.transact(EditKind::Other, changes, |_, _| selection)
    }

    /// Duplicates each block above or below. The selection moves to the lower copy when copying down.
    pub fn copy_lines(&mut self, down: bool) -> Result<(), String> {
        let eol = self.eol();

        let mut changes = Vec::new();

        let mut shifts = Vec::new();

        // Each copy pushes the later blocks down by its size.
        let mut pushed = 0isize;

        for (first, last) in self.line_blocks() {
            let block = self.block_text(first, last);

            let size = (block.chars().count() + eol.len()) as isize;

            if down {
                changes.push(insert(self.line_end(last), &format!("{eol}{block}")));

                shifts.push((first, last, pushed + size));
            } else {
                changes.push(insert(self.line_start(first), &format!("{block}{eol}")));

                shifts.push((first, last, pushed));
            }

            pushed += size;
        }

        let selection = self.shifted_selection(&shifts);

        self.transact(EditKind::Other, changes, |_, _| selection)
    }

    /// `editor.action.deleteLines`: each cursor ends on the line that takes the deleted lines'
    /// place, at the same column or the line end.
    pub fn delete_lines(&mut self) -> Result<(), String> {
        let blocks = self.line_blocks();

        let mut changes = Vec::new();

        for &(first, last) in &blocks {
            changes.push(if last < self.last_line() {
                span(self.line_start(first), self.line_start(last + 1), "")
            } else if first > 0 {
                span(self.line_end(first - 1), self.text().len_chars(), "")
            } else {
                span(0, self.text().len_chars(), "")
            });
        }

        let cols: Vec<usize> = self
            .selection
            .ranges()
            .iter()
            .map(|r| r.head - self.line_start(self.line_of(r.head)))
            .collect();

        let block_starts: Vec<usize> = blocks.iter().map(|&(f, _)| self.line_start(f)).collect();

        let heads: Vec<usize> = self.selection.ranges().iter().map(|r| r.head).collect();

        self.transact(EditKind::Other, changes, |e, c| {
            let ranges = heads
                .iter()
                .zip(&cols)
                .map(|(&head, &col)| {
                    let block = block_starts
                        .partition_point(|&s| s <= head)
                        .saturating_sub(1);

                    let at = c.map(block_starts[block], Assoc::Before);

                    let line = e.line_of(at.min(e.text().len_chars()));

                    let start = e.line_start(line);

                    Range::cursor(start + col.min(e.line_end(line) - start))
                })
                .collect();

            Selection::new(ranges, e.selection.primary_index())
        })
    }

    /// `editor.action.insertLineAfter` and `insertLineBefore`, keeping the line's indentation.
    pub fn insert_line(&mut self, after: bool) -> Result<(), String> {
        let eol = self.eol();

        let mut lines: Vec<usize> = self
            .selection
            .ranges()
            .iter()
            .map(|r| self.line_of(r.head))
            .collect();

        lines.dedup();

        let mut changes = Vec::new();

        let mut cursors = Vec::new();

        let mut delta = 0isize;

        for line in lines {
            let content = self.content(line);

            let indent: String = content
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();

            let indent_len = indent.chars().count();

            let (at, text, cursor) = if after {
                let at = self.line_end(line);

                (at, format!("{eol}{indent}"), at + eol.len() + indent_len)
            } else {
                let at = self.line_start(line);

                (at, format!("{indent}{eol}"), at + indent_len)
            };

            cursors.push(Range::cursor((cursor as isize + delta) as usize));

            delta += text.chars().count() as isize;

            changes.push(insert(at, &text));
        }

        let selection = Selection::new(cursors, 0);

        self.transact(EditKind::Other, changes, |_, _| selection)
    }

    /// `editor.action.joinLines`: joins each selection's lines, or a cursor's line with the next,
    /// with one space and the next line's indentation removed.
    pub fn join_lines(&mut self) -> Result<(), String> {
        let mut changes = Vec::new();

        for (first, last) in self.line_blocks() {
            let last = if first == last { last + 1 } else { last };

            for line in first..last.min(self.last_line()) {
                let content = self.content(line);

                let next = self.content(line + 1);

                let trailing = content.len() - content.trim_end().len();

                let leading = next.chars().take_while(|c| c.is_whitespace()).count();

                let join = if content.trim().is_empty() || next.trim().is_empty() {
                    ""
                } else {
                    " "
                };

                let end = self.line_end(line);

                changes.push(span(
                    end - content[content.len() - trailing..].chars().count(),
                    self.line_start(line + 1) + leading,
                    join,
                ));
            }
        }

        let ranges: Vec<Range> = self.selection.ranges().to_vec();

        self.transact(EditKind::Other, changes, |e, c| {
            let ranges = ranges
                .iter()
                .map(|r| {
                    if r.is_empty() {
                        Range::cursor(c.map(r.head, Assoc::Before))
                    } else {
                        Range::new(
                            c.map(r.start(), Assoc::Before),
                            c.map(r.end(), Assoc::After),
                        )
                    }
                })
                .collect();

            Selection::new(ranges, e.selection.primary_index())
        })
    }

    /// `editor.action.trimTrailingWhitespace` over the whole document.
    pub fn trim_trailing_whitespace(&mut self) -> Result<(), String> {
        let mut changes = Vec::new();

        for line in 0..=self.last_line() {
            let content = self.content(line);

            let trimmed = content.trim_end_matches([' ', '\t']);

            if trimmed.len() < content.len() {
                let end = self.line_end(line);

                let start = end - content[trimmed.len()..].chars().count();

                changes.push(span(start, end, ""));
            }
        }

        self.transact(EditKind::Other, changes, |e, c| e.mapped_selection(c))
    }

    /// `files.insertFinalNewline`: ends a non-empty document with a line break.
    pub fn insert_final_newline(&mut self) -> Result<(), String> {
        let len = self.text().len_chars();

        if len == 0 || matches!(self.text().char(len - 1), '\n' | '\r') {
            return Ok(());
        }

        let eol = self.eol();

        self.transact(EditKind::Other, vec![span(len, len, eol)], |e, c| {
            e.mapped_selection(c)
        })
    }

    /// Sorts the lines of each selection. A single cursor or one-line selection sorts the document.
    pub fn sort_lines(&mut self, descending: bool) -> Result<(), String> {
        let mut blocks = self.line_blocks();

        if blocks.len() == 1 && blocks[0].0 == blocks[0].1 {
            blocks = vec![(0, self.last_line())];
        }

        let eol = self.eol();

        let mut changes = Vec::new();

        for (first, last) in blocks {
            let mut lines: Vec<String> = (first..=last).map(|l| self.content(l)).collect();

            // shortcut: approximates VS Code's locale collation by case-insensitive order.
            lines.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b)));

            if descending {
                lines.reverse();
            }

            changes.push(span(
                self.line_start(first),
                self.line_end(last),
                &lines.join(eol),
            ));
        }

        self.transact(EditKind::Other, changes, |e, c| e.mapped_selection(c))
    }

    /// The lines' content joined with the buffer's line ending, without a final line ending.
    fn block_text(&self, first: usize, last: usize) -> String {
        (first..=last)
            .map(|l| self.content(l))
            .collect::<Vec<_>>()
            .join(self.eol())
    }

    /// Moves each range whose line lies in a block by that block's shift (in chars).
    fn shifted_selection(&self, shifts: &[(usize, usize, isize)]) -> Selection {
        let shift_of = |pos: usize| {
            let line = self.line_of(pos);

            shifts
                .iter()
                .find(|(f, l, _)| (*f..=*l).contains(&line))
                .map_or(0, |s| s.2)
        };

        let ranges = self
            .selection
            .ranges()
            .iter()
            .map(|r| {
                let shift = shift_of(r.start());

                let at = |p: usize| (p as isize + shift).max(0) as usize;

                Range {
                    anchor: at(r.anchor),
                    head: at(r.head),
                    goal: r.goal,
                }
            })
            .collect();

        Selection::new(ranges, self.selection.primary_index())
    }
}

fn insert(at: usize, text: &str) -> Change {
    span(at, at, text)
}

fn span(start: usize, end: usize, text: &str) -> Change {
    Change {
        start,
        end,
        text: text.to_string(),
    }
}
