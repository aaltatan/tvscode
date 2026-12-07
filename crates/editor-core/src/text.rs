//! Line, grapheme and visual column helpers.
//!
//! shortcut: functions that take a line copy it into a `String`, so cost is proportional to the
//! line length. Fine for normal files; Phase 7 "very long line handling" replaces this.

use std::borrow::Cow;

use ropey::{Rope, RopeSlice};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Chars in `line` before its line ending.
pub fn content_len(line: RopeSlice) -> usize {
    let n = line.len_chars();

    if n == 0 {
        return 0;
    }

    match line.char(n - 1) {
        '\n' if n >= 2 && line.char(n - 2) == '\r' => n - 2,
        '\n' | '\r' => n - 1,
        _ => n,
    }
}

/// The line without its line ending.
pub fn line_content(rope: &Rope, line: usize) -> RopeSlice<'_> {
    let slice = rope.line(line);

    slice.slice(..content_len(slice))
}

pub fn line_string(rope: &Rope, line: usize) -> Cow<'_, str> {
    line_content(rope, line).into()
}

/// Char offset of the end of the line's content (before the line ending).
pub fn line_end(rope: &Rope, line: usize) -> usize {
    rope.line_to_char(line) + content_len(rope.line(line))
}

/// Cells a grapheme takes when it starts at visual column `col`.
pub fn grapheme_width(g: &str, col: usize, tab_size: usize) -> usize {
    if g == "\t" {
        tab_size - col % tab_size
    } else {
        // Zero-width and control characters still take a cell, so the cursor can sit on them.
        g.width().max(1)
    }
}

/// Visual column of char offset `idx` in a line's content.
pub fn visual_col(line: &str, idx: usize, tab_size: usize) -> usize {
    let mut col = 0;

    let mut chars = 0;

    for g in line.graphemes(true) {
        if chars >= idx {
            break;
        }

        col += grapheme_width(g, col, tab_size);

        chars += g.chars().count();
    }

    col
}

/// Char offset of the grapheme boundary at or before visual column `target`.
pub fn char_at_col(line: &str, target: usize, tab_size: usize) -> usize {
    let mut col = 0;

    let mut chars = 0;

    for g in line.graphemes(true) {
        let width = grapheme_width(g, col, tab_size);

        if col + width > target {
            break;
        }

        col += width;

        chars += g.chars().count();
    }

    chars
}

/// The previous grapheme boundary. From a line start it goes to the end of the previous line's
/// content, so a whole `\r\n` counts as one step.
pub fn prev_boundary(rope: &Rope, pos: usize) -> usize {
    let line = rope.char_to_line(pos);

    let start = rope.line_to_char(line);

    if pos == start {
        return if line == 0 {
            0
        } else {
            line_end(rope, line - 1)
        };
    }

    let content = line_string(rope, line);

    let target = pos - start;

    let mut chars = 0;

    let mut last = 0;

    for g in content.graphemes(true) {
        if chars >= target {
            break;
        }

        last = chars;

        chars += g.chars().count();
    }

    // Inside the line ending: step back to the end of the content.
    if target > chars {
        last = chars;
    }

    start + last
}

/// The next grapheme boundary. From the end of a line's content it goes to the next line start.
pub fn next_boundary(rope: &Rope, pos: usize) -> usize {
    let line = rope.char_to_line(pos);

    let start = rope.line_to_char(line);

    let content = line_string(rope, line);

    let target = pos - start;

    let mut chars = 0;

    for g in content.graphemes(true) {
        chars += g.chars().count();

        if chars > target {
            return start + chars;
        }
    }

    if line + 1 < rope.len_lines() {
        rope.line_to_char(line + 1)
    } else {
        pos
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths() {
        let cases = [
            ("abc", 3, 3),
            ("\tx", 1, 4),
            ("a\tx", 2, 4),
            ("漢字", 1, 2),
            ("e\u{301}x", 1, 1),
            ("👍x", 1, 2),
        ];

        for (line, idx, expected) in cases {
            assert_eq!(visual_col(line, idx, 4), expected, "{line:?} {idx}");
        }
    }

    #[test]
    fn col_to_char() {
        let cases = [
            ("abc", 2, 2),
            ("abc", 9, 3),
            ("漢字", 1, 0),
            ("漢字", 2, 1),
            ("\tx", 3, 0),
            ("\tx", 4, 1),
            ("e\u{301}x", 1, 2),
        ];

        for (line, col, expected) in cases {
            assert_eq!(char_at_col(line, col, 4), expected, "{line:?} {col}");
        }
    }

    #[test]
    fn boundaries() {
        let rope = Rope::from_str("ae\u{301}\r\nb");

        // a=0, e=1, ◌́=2, \r=3, \n=4, b=5
        assert_eq!(next_boundary(&rope, 0), 1);

        assert_eq!(next_boundary(&rope, 1), 3);

        assert_eq!(next_boundary(&rope, 3), 5);

        assert_eq!(next_boundary(&rope, 6), 6);

        assert_eq!(prev_boundary(&rope, 5), 3);

        assert_eq!(prev_boundary(&rope, 3), 1);

        assert_eq!(prev_boundary(&rope, 4), 3);

        assert_eq!(prev_boundary(&rope, 0), 0);
    }
}
