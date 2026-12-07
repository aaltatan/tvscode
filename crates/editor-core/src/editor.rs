//! A buffer with its selections and viewport, and the commands that act on them.
//! Every command works on the whole selection list.

use ropey::Rope;

use crate::buffer::Buffer;
use crate::change::{Assoc, Change, ChangeSet};
use crate::selection::{Range, Selection};
use crate::text;
use crate::view::Viewport;

/// VS Code's default `editor.tabSize`.
const TAB_SIZE: usize = 4;

// shortcut: a closed enum until the Phase 2 command registry replaces it with VS Code command IDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    CursorLeft {
        select: bool,
    },
    CursorRight {
        select: bool,
    },
    CursorUp {
        select: bool,
    },
    CursorDown {
        select: bool,
    },
    CursorHome {
        select: bool,
    },
    CursorEnd {
        select: bool,
    },
    CursorPageUp {
        select: bool,
    },
    CursorPageDown {
        select: bool,
    },
    /// Like VS Code's `type`: `\n` in the text becomes the buffer's line ending.
    Type(String),
    DeleteLeft,
    DeleteRight,
}

impl Command {
    pub fn is_edit(&self) -> bool {
        matches!(
            self,
            Command::Type(_) | Command::DeleteLeft | Command::DeleteRight
        )
    }
}

#[derive(Clone, Debug)]
pub struct Editor {
    buffer: Buffer,
    selection: Selection,
    pub view: Viewport,
    pub tab_size: usize,
    version: u64,
    saved_version: u64,
}

impl Editor {
    pub fn new(buffer: Buffer) -> Self {
        Self {
            buffer,
            selection: Selection::single(0),
            view: Viewport::default(),
            tab_size: TAB_SIZE,
            version: 0,
            saved_version: 0,
        }
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn text(&self) -> &Rope {
        self.buffer.text()
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn set_selection(&mut self, selection: Selection) {
        self.selection = selection;
    }

    /// Increases with every edit.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn is_dirty(&self) -> bool {
        self.version != self.saved_version
    }

    pub fn mark_saved(&mut self, version: u64) {
        self.saved_version = version;
    }

    /// Line and visual column of the primary cursor.
    pub fn cursor_position(&self) -> (usize, usize) {
        let head = self.selection.primary().head;

        let line = self.text().char_to_line(head);

        let content = text::line_string(self.text(), line);

        let col = text::visual_col(
            &content,
            head - self.text().line_to_char(line),
            self.tab_size,
        );

        (line, col)
    }

    pub fn scroll_to_cursor(&mut self) {
        let (line, col) = self.cursor_position();

        self.view.scroll_to(line, col);
    }

    /// Edits on a read-only buffer are refused with a message for the user.
    pub fn execute(&mut self, command: &Command) -> Result<(), String> {
        if command.is_edit() && self.buffer.read_only() {
            return Err("Read-only: the file is not valid UTF-8".into());
        }

        match command {
            Command::CursorLeft { select } => self.move_each(*select, |e, r| {
                if !select && !r.is_empty() {
                    (r.start(), None)
                } else {
                    (text::prev_boundary(e.text(), r.head), None)
                }
            }),
            Command::CursorRight { select } => self.move_each(*select, |e, r| {
                if !select && !r.is_empty() {
                    (r.end(), None)
                } else {
                    (text::next_boundary(e.text(), r.head), None)
                }
            }),
            Command::CursorUp { select } => {
                self.move_each(*select, |e, r| e.vertical(r, -1, *select))
            }
            Command::CursorDown { select } => {
                self.move_each(*select, |e, r| e.vertical(r, 1, *select))
            }
            Command::CursorPageUp { select } => {
                let lines = self.page_lines();

                self.view.top = self.view.top.saturating_sub(lines);

                self.move_each(*select, |e, r| e.vertical(r, -(lines as isize), *select));
            }
            Command::CursorPageDown { select } => {
                let lines = self.page_lines();

                let last = self.text().len_lines().saturating_sub(1);

                self.view.top = (self.view.top + lines).min(last);

                self.move_each(*select, |e, r| e.vertical(r, lines as isize, *select));
            }
            Command::CursorHome { select } => {
                self.move_each(*select, |e, r| (e.home(r.head), None))
            }
            Command::CursorEnd { select } => self.move_each(*select, |e, r| {
                let line = e.text().char_to_line(r.head);

                (text::line_end(e.text(), line), Some(usize::MAX))
            }),
            Command::Type(typed) => {
                let eol = self.buffer.line_ending().as_str();

                let typed = typed.replace("\r\n", "\n").replace('\r', "\n");

                let typed = if eol == "\n" {
                    typed
                } else {
                    typed.replace('\n', eol)
                };

                self.edit(|_, r| (r.start(), r.end(), typed.clone()));
            }
            Command::DeleteLeft => self.edit(|rope, r| {
                let start = if r.is_empty() {
                    text::prev_boundary(rope, r.head)
                } else {
                    r.start()
                };

                (start, r.end(), String::new())
            }),
            Command::DeleteRight => self.edit(|rope, r| {
                let end = if r.is_empty() {
                    text::next_boundary(rope, r.head)
                } else {
                    r.end()
                };

                (r.start(), end, String::new())
            }),
        }

        Ok(())
    }

    fn page_lines(&self) -> usize {
        self.view.height.saturating_sub(1).max(1)
    }

    /// Moves every head with `f`, which returns the new head and goal column.
    fn move_each(&mut self, select: bool, f: impl Fn(&Self, &Range) -> (usize, Option<usize>)) {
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

        self.selection = Selection::new(ranges, self.selection.primary_index());
    }

    /// VS Code: without shift, a selection moves from its start going up and its end going down.
    fn vertical(&self, r: &Range, lines: isize, select: bool) -> (usize, Option<usize>) {
        let rope = self.text();

        let from = match (select || r.is_empty(), lines < 0) {
            (true, _) => r.head,
            (false, true) => r.start(),
            (false, false) => r.end(),
        };

        let line = rope.char_to_line(from);

        let goal = r.goal.unwrap_or_else(|| {
            let content = text::line_string(rope, line);

            text::visual_col(&content, from - rope.line_to_char(line), self.tab_size)
        });

        let target = line as isize + lines;

        if target < 0 {
            return (0, None);
        }

        if target as usize >= rope.len_lines() {
            return (rope.len_chars(), None);
        }

        let target = target as usize;

        let content = text::line_string(rope, target);

        let col = text::char_at_col(&content, goal, self.tab_size);

        (rope.line_to_char(target) + col, Some(goal))
    }

    /// VS Code's Home: to the first non-whitespace character, or to column 0 when already there.
    fn home(&self, head: usize) -> usize {
        let rope = self.text();

        let line = rope.char_to_line(head);

        let start = rope.line_to_char(line);

        let first_non_ws = text::line_content(rope, line)
            .chars()
            .position(|c| c != ' ' && c != '\t')
            .unwrap_or(0);

        if head - start == first_non_ws {
            start
        } else {
            start + first_non_ws
        }
    }

    /// Replaces `start..end` from `f` at every range; each range becomes a cursor after its replacement.
    fn edit(&mut self, f: impl Fn(&Rope, &Range) -> (usize, usize, String)) {
        if self.buffer.read_only() {
            return;
        }

        let changes = ChangeSet::new(
            self.selection
                .ranges()
                .iter()
                .map(|r| {
                    let (start, end, text) = f(self.text(), r);

                    Change { start, end, text }
                })
                .collect(),
        );

        if changes.is_empty() {
            return;
        }

        self.buffer.apply(&changes);

        let ranges = self
            .selection
            .ranges()
            .iter()
            .map(|r| Range::cursor(changes.map(r.end(), Assoc::After)))
            .collect();

        self.selection = Selection::new(ranges, self.selection.primary_index());

        self.version += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::LineEnding;
    use crate::markers;

    fn run(before: &str, commands: &[Command]) -> String {
        let (text, selection) = markers::parse(before);

        let mut editor = Editor::new(Buffer::from_text(&text));

        editor.set_selection(selection);

        editor.view.height = 3;

        for command in commands {
            editor.execute(command).unwrap();
        }

        markers::render(&editor.text().to_string(), editor.selection())
    }

    fn check(cases: &[(&str, Command, &str)]) {
        for (before, command, after) in cases {
            assert_eq!(
                run(before, std::slice::from_ref(command)),
                *after,
                "{before:?} {command:?}"
            );
        }
    }

    use Command::*;

    #[test]
    fn typing() {
        let eol = LineEnding::platform().as_str();

        check(&[
            ("ab|c", Type("x".into()), "abx|c"),
            ("a[bc|d", Type("x".into()), "ax|d"),
            ("a|bc]d", Type("x".into()), "ax|d"),
            ("a|b|c", Type("xy".into()), "axy|bxy|c"),
            ("|", Type("漢".into()), "漢|"),
            ("a\n|b", Type("\n".into()), "a\n\n|b"),
            ("a\r\n|b", Type("\n".into()), "a\r\n\r\n|b"),
            ("x|", Type("\n".into()), &format!("x{eol}|")),
        ]);
    }

    #[test]
    fn deleting() {
        check(&[
            ("ab|c", DeleteLeft, "a|c"),
            ("|abc", DeleteLeft, "|abc"),
            ("a\r\n|b", DeleteLeft, "a|b"),
            ("e\u{301}|x", DeleteLeft, "|x"),
            ("a[bc|d", DeleteLeft, "a|d"),
            ("a|b|c", DeleteLeft, "|c"),
            ("ab|c", DeleteRight, "ab|"),
            ("abc|", DeleteRight, "abc|"),
            ("a|\r\nb", DeleteRight, "a|b"),
            ("|a|bc", DeleteRight, "|c"),
        ]);
    }

    #[test]
    fn horizontal_movement() {
        check(&[
            ("ab|c", CursorLeft { select: false }, "a|bc"),
            ("|abc", CursorLeft { select: false }, "|abc"),
            ("a\r\n|b", CursorLeft { select: false }, "a|\r\nb"),
            ("a[bc|d", CursorLeft { select: false }, "a|bcd"),
            ("a[bc|d", CursorRight { select: false }, "abc|d"),
            ("ab|c", CursorLeft { select: true }, "a|b]c"),
            ("a[b|c", CursorRight { select: true }, "a[bc|"),
            ("a|\r\nb", CursorRight { select: false }, "a\r\n|b"),
            ("a|漢b", CursorRight { select: false }, "a漢|b"),
            ("|a|", CursorLeft { select: false }, "|a"),
        ]);
    }

    #[test]
    fn home_and_end() {
        check(&[
            ("  ab|c", CursorHome { select: false }, "  |abc"),
            ("  |abc", CursorHome { select: false }, "|  abc"),
            ("|  abc", CursorHome { select: false }, "  |abc"),
            ("  |", CursorHome { select: false }, "|  "),
            ("ab|c\r\nd", CursorEnd { select: false }, "abc|\r\nd"),
            ("a|bc", CursorEnd { select: true }, "a[bc|"),
        ]);
    }

    #[test]
    fn vertical_movement() {
        check(&[
            ("abc\na|bc", CursorUp { select: false }, "a|bc\nabc"),
            ("a|bc", CursorUp { select: false }, "|abc"),
            ("a|bc", CursorDown { select: false }, "abc|"),
            ("abc|\nx", CursorDown { select: false }, "abc\nx|"),
            ("x\n\tab|", CursorUp { select: false }, "x|\n\tab"),
            ("ab|\n漢字", CursorDown { select: false }, "ab\n漢|字"),
            ("a[b\nc|d", CursorUp { select: false }, "|ab\ncd"),
            ("xy\na[b\nc|d", CursorUp { select: false }, "x|y\nab\ncd"),
            ("a[b\nc|d\nef", CursorDown { select: false }, "ab\ncd\ne|f"),
            ("a|b\ncd", CursorDown { select: true }, "a[b\nc|d"),
        ]);
    }

    #[test]
    fn goal_column_is_kept() {
        let down = CursorDown { select: false };

        assert_eq!(
            run("abc|\nx\nabcd", &[down.clone(), down.clone()]),
            "abc\nx\nabc|d"
        );

        assert_eq!(
            run(
                "a|bc\nx\nabcd",
                &[CursorEnd { select: false }, down.clone(), down]
            ),
            "abc\nx\nabcd|"
        );
    }

    #[test]
    fn page_movement() {
        // Height 3 pages by 2 lines.
        check(&[
            (
                "a|\nb\nc\nd",
                CursorPageDown { select: false },
                "a\nb\nc|\nd",
            ),
            ("a\nb\nc\nd|", CursorPageUp { select: false }, "a\nb|\nc\nd"),
            ("a|\nb", CursorPageDown { select: false }, "a\nb|"),
        ]);
    }

    #[test]
    fn read_only_ignores_edits() {
        let path = std::env::temp_dir().join(format!("tvscode-ro-{}.txt", std::process::id()));

        std::fs::write(&path, b"\xFFx").unwrap();

        let mut editor = Editor::new(Buffer::load(&path).unwrap());

        assert!(editor.execute(&Type("a".into())).is_err());

        assert!(editor.execute(&DeleteRight).is_err());

        assert_eq!(editor.text().to_string(), "\u{FFFD}x");

        assert!(!editor.is_dirty());
    }

    #[test]
    fn dirty_tracks_saved_version() {
        let mut editor = Editor::new(Buffer::from_text(""));

        assert!(!editor.is_dirty());

        editor.execute(&Type("a".into())).ok();

        let saved = editor.version();

        editor.execute(&Type("b".into())).unwrap();

        editor.mark_saved(saved);

        assert!(editor.is_dirty());

        editor.mark_saved(editor.version());

        assert!(!editor.is_dirty());
    }
}
