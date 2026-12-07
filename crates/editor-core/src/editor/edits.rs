//! Typing (with Enter, auto-closing pairs and surround), deleting, case changes and clipboard.

use super::{EditKind, Editor, normalize_eol};
use crate::change::Change;
use crate::selection::{Range, Selection};
use crate::text;
use crate::words::{self, Class};

const BRACKETS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// VS Code's default `autoCloseBefore`: auto-close only when the next character is one of these.
const AUTO_CLOSE_BEFORE: &str = ";:.,=}])> \t";

/// What the clipboard holds after a copy, so paste can follow VS Code's multi-cursor rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardData {
    pub text: String,
    /// The text of each selection, when copied from several.
    pub parts: Option<Vec<String>>,
    /// Copied whole lines from empty selections; pasting at a cursor inserts above its line.
    pub whole_line: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Typed {
    Overtype,
    Surround(char),
    AutoClose(char),
    Plain,
}

impl Editor {
    /// VS Code's `type` command.
    pub fn type_text(&mut self, typed: &str) -> Result<(), String> {
        if matches!(typed, "\n" | "\r\n" | "\r") {
            return self.enter();
        }

        let mut chars = typed.chars();

        let (Some(c), None) = (chars.next(), chars.next()) else {
            let text = normalize_eol(typed, self.eol());

            return self.replace_each(EditKind::TypingOther, |_, r| (change(r, &text), None));
        };

        let kind = if c != ' ' {
            EditKind::TypingOther
        } else if matches!(
            self.last_kind,
            EditKind::TypingFirstSpace | EditKind::TypingConsecutiveSpace
        ) {
            EditKind::TypingConsecutiveSpace
        } else {
            EditKind::TypingFirstSpace
        };

        // Like VS Code, special handling applies only when every cursor qualifies.
        let ranges = self.selection.ranges();

        let all = |t: &dyn Fn(&Range) -> Typed| ranges.iter().map(t).collect::<Vec<_>>();

        let decisions = all(&|r| self.typed_decision(r, c));

        let first = decisions[0];

        let uniform = decisions.iter().all(|d| *d == first);

        match if uniform { first } else { Typed::Plain } {
            Typed::Overtype => {
                let ranges = self
                    .selection
                    .ranges()
                    .iter()
                    .map(|r| Range::cursor(r.head + 1))
                    .collect();

                let primary = self.selection.primary_index();

                self.set_selection(Selection::new(ranges, primary));

                self.last_kind = kind;

                Ok(())
            }
            Typed::Surround(close) => self.replace_each(EditKind::Other, |e, r| {
                let inner = e.text().slice(r.start()..r.end()).to_string();

                let len = inner.chars().count();

                let rel = if r.head < r.anchor {
                    (1 + len, 1)
                } else {
                    (1, 1 + len)
                };

                (change(r, &format!("{c}{inner}{close}")), Some(rel))
            }),
            Typed::AutoClose(close) => {
                self.replace_each(kind, |_, r| {
                    (change(r, &format!("{c}{close}")), Some((1, 1)))
                })?;

                let closers: Vec<usize> = self.selection.ranges().iter().map(|r| r.head).collect();

                self.auto_closed.extend(closers);

                Ok(())
            }
            Typed::Plain => self.replace_each(kind, |_, r| (change(r, &c.to_string()), None)),
        }
    }

    fn typed_decision(&self, r: &Range, c: char) -> Typed {
        let lang = self.language;

        let rope = self.text();

        let next = (r.end() < rope.len_chars()).then(|| rope.char(r.end()));

        let prev = (r.start() > 0).then(|| rope.char(r.start() - 1));

        let is_quote = lang.quotes.contains(c);

        let closer = if is_quote {
            Some(c)
        } else if lang.brackets {
            BRACKETS
                .iter()
                .find(|(o, _)| *o == c)
                .map(|(_, close)| *close)
        } else {
            None
        };

        let closes_bracket = lang.brackets && BRACKETS.iter().any(|(_, close)| *close == c);

        if r.is_empty()
            && (is_quote || closes_bracket)
            && next == Some(c)
            && self.auto_closed.contains(&r.head)
        {
            return Typed::Overtype;
        }

        let Some(close) = closer else {
            return Typed::Plain;
        };

        if !r.is_empty() {
            return Typed::Surround(close);
        }

        let before_ok =
            next.is_none_or(|n| n == '\r' || n == '\n' || AUTO_CLOSE_BEFORE.contains(n));

        // A quote right after a word character is an apostrophe, not an opening quote.
        let after_word = is_quote && prev.is_some_and(|p| words::class(p) == Class::Regular);

        if before_ok && !after_word {
            Typed::AutoClose(close)
        } else {
            Typed::Plain
        }
    }

    /// Enter keeps the line's indentation, and indents after an opening bracket.
    /// Between a bracket pair, the closing bracket moves to its own line.
    fn enter(&mut self) -> Result<(), String> {
        let eol = self.eol();

        let unit = self.indent_unit();

        self.replace_each(EditKind::Enter, |e, r| {
            let line = e.line_of(r.start());

            let content: Vec<char> = e.content(line).chars().collect();

            let col = r.start() - e.line_start(line);

            let indent: String = content[..col.min(content.len())]
                .iter()
                .take_while(|c| **c == ' ' || **c == '\t')
                .collect();

            let before = content[..col.min(content.len())]
                .iter()
                .rev()
                .find(|c| !c.is_whitespace());

            let rope = e.text();

            let after = (r.end() < rope.len_chars()).then(|| rope.char(r.end()));

            let pair = e.language.brackets.then(|| {
                BRACKETS
                    .iter()
                    .find(|(open, _)| Some(open) == before)
                    .map(|(_, close)| *close)
            });

            match pair.flatten() {
                Some(close) if after == Some(close) => {
                    let inner = format!("{eol}{indent}{unit}");

                    let len = inner.chars().count();

                    (
                        change(r, &format!("{inner}{eol}{indent}")),
                        Some((len, len)),
                    )
                }
                Some(_) => (change(r, &format!("{eol}{indent}{unit}")), None),
                None => (change(r, &format!("{eol}{indent}")), None),
            }
        })
    }

    pub fn delete_left(&mut self) -> Result<(), String> {
        self.replace_each(EditKind::DeletingLeft, |e, r| {
            if !r.is_empty() {
                return (change(r, ""), None);
            }

            let rope = e.text();

            let pos = r.head;

            // Between an auto-inserted pair, both characters go.
            if pos > 0 && pos < rope.len_chars() && e.auto_closed.contains(&pos) {
                let (open, close) = (rope.char(pos - 1), rope.char(pos));

                let pair = BRACKETS.contains(&(open, close))
                    || (open == close && e.language.quotes.contains(open));

                if pair {
                    return (span(pos - 1, pos + 1, ""), None);
                }
            }

            (span(text::prev_boundary(rope, pos), pos, ""), None)
        })
    }

    pub fn delete_right(&mut self) -> Result<(), String> {
        self.replace_each(EditKind::DeletingRight, |e, r| {
            if r.is_empty() {
                (
                    span(r.head, text::next_boundary(e.text(), r.head), ""),
                    None,
                )
            } else {
                (change(r, ""), None)
            }
        })
    }

    /// Deletes to the previous word start. A run of more than one whitespace character before
    /// the cursor is deleted on its own, as in VS Code.
    pub fn delete_word_left(&mut self) -> Result<(), String> {
        self.replace_each(EditKind::Other, |e, r| {
            if !r.is_empty() {
                return (change(r, ""), None);
            }

            let line = e.line_of(r.head);

            let start = e.line_start(line);

            let chars: Vec<char> = e.content(line).chars().collect();

            let col = r.head - start;

            let mut ws = col;

            while ws > 0 && words::class(chars[ws - 1]) == Class::Whitespace {
                ws -= 1;
            }

            let from = if col - ws > 1 {
                start + ws
            } else {
                e.word_start_left(r.head, false)
            };

            (span(from, r.head, ""), None)
        })
    }

    /// Deletes to the next word end, or a run of more than one whitespace character on its own.
    pub fn delete_word_right(&mut self) -> Result<(), String> {
        self.replace_each(EditKind::Other, |e, r| {
            if !r.is_empty() {
                return (change(r, ""), None);
            }

            let line = e.line_of(r.head);

            let start = e.line_start(line);

            let chars: Vec<char> = e.content(line).chars().collect();

            let col = r.head - start;

            let mut ws = col;

            while ws < chars.len() && words::class(chars[ws]) == Class::Whitespace {
                ws += 1;
            }

            let to = if ws - col > 1 {
                start + ws
            } else {
                e.word_end_right(r.head)
            };

            (span(r.head, to, ""), None)
        })
    }

    /// Tab: indents the lines of a multi-line selection, otherwise inserts indentation.
    pub fn tab(&mut self) -> Result<(), String> {
        let multi_line = self
            .selection
            .ranges()
            .iter()
            .any(|r| self.line_of(r.start()) != self.line_of(r.end()));

        if multi_line {
            return self.indent_lines();
        }

        self.replace_each(EditKind::TypingOther, |e, r| {
            let text = if e.insert_spaces {
                let col = e.visual_col(r.start());

                " ".repeat(e.tab_size - col % e.tab_size)
            } else {
                "\t".into()
            };

            (change(r, &text), None)
        })
    }

    /// Uppercase, lowercase or title case. An empty selection changes the word at the cursor.
    pub fn transform_case(&mut self, transform: fn(&str) -> String) -> Result<(), String> {
        self.replace_each(EditKind::Other, |e, r| {
            let (start, end) = if r.is_empty() {
                e.word_range(r.head).unwrap_or((r.head, r.head))
            } else {
                (r.start(), r.end())
            };

            let new = transform(&e.text().slice(start..end).to_string());

            let len = new.chars().count();

            let rel = if r.is_empty() {
                (r.head - start, r.head - start)
            } else if r.head < r.anchor {
                (len, 0)
            } else {
                (0, len)
            };

            (span(start, end, &new), Some(rel))
        })
    }

    /// Char range of the word at or ending at `pos`.
    pub(super) fn word_range(&self, pos: usize) -> Option<(usize, usize)> {
        let line = self.line_of(pos);

        let start = self.line_start(line);

        let chars: Vec<char> = self.content(line).chars().collect();

        words::word_at(&chars, pos - start).map(|(a, b)| (start + a, start + b))
    }

    /// With every selection empty, copies whole lines (`editor.emptySelectionClipboard`).
    pub fn copy(&self) -> ClipboardData {
        let ranges = self.selection.ranges();

        if ranges.iter().all(Range::is_empty) {
            let mut lines: Vec<usize> = ranges.iter().map(|r| self.line_of(r.head)).collect();

            lines.dedup();

            let parts: Vec<String> = lines
                .iter()
                .map(|&l| format!("{}{}", self.content(l), self.eol()))
                .collect();

            return ClipboardData {
                text: parts.concat(),
                parts: (parts.len() > 1).then_some(parts),
                whole_line: true,
            };
        }

        let parts: Vec<String> = ranges
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| self.text().slice(r.start()..r.end()).to_string())
            .collect();

        ClipboardData {
            text: parts.join(self.eol()),
            parts: (parts.len() > 1).then_some(parts),
            whole_line: false,
        }
    }

    /// Copies, then deletes the selections, or the whole lines when every selection is empty.
    pub fn cut(&mut self) -> Result<ClipboardData, String> {
        let data = self.copy();

        if data.whole_line {
            self.delete_lines()?;
        } else {
            self.replace_each(EditKind::Other, |_, r| (change(r, ""), None))?;
        }

        Ok(data)
    }

    /// VS Code's paste: text copied from as many selections as there are now (or with that
    /// many lines) is spread one part per selection; whole lines paste above each cursor's line.
    pub fn paste(&mut self, text: &str, data: Option<&ClipboardData>) -> Result<(), String> {
        let eol = self.eol();

        let count = self.selection.ranges().len();

        let data = data.filter(|d| d.text == text);

        let spread: Option<Vec<String>> = (count > 1)
            .then(|| {
                data.and_then(|d| d.parts.clone())
                    .filter(|p| p.len() == count)
                    .or_else(|| {
                        let lines: Vec<String> = text.lines().map(str::to_string).collect();

                        (lines.len() == count && !text.ends_with('\n')).then_some(lines)
                    })
            })
            .flatten();

        if let Some(parts) = spread {
            let parts: Vec<String> = parts.iter().map(|p| normalize_eol(p, eol)).collect();

            let ranges: Vec<Range> = self.selection.ranges().to_vec();

            return self.replace_each(EditKind::Other, |_, r| {
                let i = ranges.iter().position(|x| x == r).unwrap_or(0);

                (change(r, &parts[i]), None)
            });
        }

        let text = normalize_eol(text, eol);

        if data.is_some_and(|d| d.whole_line) {
            return self.replace_each(EditKind::Other, |e, r| {
                if r.is_empty() {
                    let line_start = e.line_start(e.line_of(r.head));

                    let offset = text.chars().count() + r.head - line_start;

                    (span(line_start, line_start, &text), Some((offset, offset)))
                } else {
                    (change(r, &text), None)
                }
            });
        }

        self.replace_each(EditKind::Other, |_, r| (change(r, &text), None))
    }
}

fn change(r: &Range, text: &str) -> Change {
    span(r.start(), r.end(), text)
}

fn span(start: usize, end: usize, text: &str) -> Change {
    Change {
        start,
        end,
        text: text.to_string(),
    }
}

/// VS Code's title case: a letter after a non-letter, non-digit, non-apostrophe is uppercased.
pub fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());

    let mut prev: Option<char> = None;

    for c in s.chars() {
        let starts_word = prev.is_none_or(|p| !p.is_alphanumeric() && p != '\'');

        if c.is_alphabetic() && starts_word {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }

        prev = Some(c);
    }

    out
}
