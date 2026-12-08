//! Line, grapheme and visual column helpers.
//!
//! They read lines through rope slices without copying them, step over plain ASCII a chunk at a
//! time, and find grapheme boundaries from the chunks around a position. Work is proportional to
//! the distance walked, so very long lines stay responsive.

use std::borrow::Cow;

use ropey::str_utils::{byte_to_char_idx, char_to_byte_idx};
use ropey::{Rope, RopeSlice};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};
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

/// The grapheme boundary after char `pos` of `slice` (its length at the end).
pub fn next_grapheme(slice: RopeSlice, pos: usize) -> usize {
    let len = slice.len_bytes();

    let byte = slice.char_to_byte(pos);

    if byte >= len {
        return slice.len_chars();
    }

    let (mut chunk, mut chunk_byte, mut chunk_char, _) = slice.chunk_at_byte(byte);

    let mut cursor = GraphemeCursor::new(byte, len, true);

    loop {
        match cursor.next_boundary(chunk, chunk_byte) {
            Ok(None) => return slice.len_chars(),
            Ok(Some(n)) => return chunk_char + byte_to_char_idx(chunk, n - chunk_byte),
            Err(GraphemeIncomplete::NextChunk) => {
                chunk_byte += chunk.len();

                chunk_char += byte_to_char_idx(chunk, chunk.len());

                chunk = slice.chunk_at_byte(chunk_byte).0;
            }
            Err(GraphemeIncomplete::PreContext(n)) => {
                let context = slice.chunk_at_byte(n - 1).0;

                cursor.provide_context(context, n - context.len());
            }
            Err(_) => return pos + 1,
        }
    }
}

/// The grapheme boundary before char `pos` of `slice` (0 at the start).
pub fn prev_grapheme(slice: RopeSlice, pos: usize) -> usize {
    if pos == 0 {
        return 0;
    }

    let byte = slice.char_to_byte(pos);

    let (mut chunk, mut chunk_byte, mut chunk_char, _) = slice.chunk_at_byte(byte - 1);

    let mut cursor = GraphemeCursor::new(byte, slice.len_bytes(), true);

    loop {
        match cursor.prev_boundary(chunk, chunk_byte) {
            Ok(None) => return 0,
            Ok(Some(n)) => return chunk_char + byte_to_char_idx(chunk, n - chunk_byte),
            Err(GraphemeIncomplete::PrevChunk) => {
                (chunk, chunk_byte, chunk_char, _) = slice.chunk_at_byte(chunk_byte - 1);
            }
            Err(GraphemeIncomplete::PreContext(n)) => {
                let context = slice.chunk_at_byte(n - 1).0;

                cursor.provide_context(context, n - context.len());
            }
            Err(_) => return pos - 1,
        }
    }
}

/// Walks a line's content from its start, over each grapheme that starts before char `max_pos`
/// and ends by visual column `max_col`. Returns the char offset and visual column reached.
pub fn advance(line: RopeSlice, max_pos: usize, max_col: usize, tab_size: usize) -> (usize, usize) {
    advance_from(line, (0, 0), max_pos, max_col, tab_size)
}

/// `advance` from a known grapheme boundary and its visual column.
pub fn advance_from(
    line: RopeSlice,
    from: (usize, usize),
    max_pos: usize,
    max_col: usize,
    tab_size: usize,
) -> (usize, usize) {
    let end = max_pos.min(line.len_chars());

    let (mut pos, mut col) = from;

    while pos < end && col < max_col {
        let (chunk, _, chunk_char, _) = line.chunk_at_char(pos);

        let bytes = &chunk.as_bytes()[char_to_byte_idx(chunk, pos - chunk_char)..];

        // An ASCII char is a whole grapheme when an ASCII char follows it; one before a combining
        // mark, or last in the chunk, goes the slow way.
        let len = bytes.len().saturating_sub(1).min(end - pos);

        let run = &bytes[..len];

        if run.is_ascii() && !run.contains(&b'\t') {
            let whole = if bytes[len].is_ascii() {
                len
            } else {
                len.saturating_sub(1)
            };

            let n = whole.min(max_col - col);

            if n > 0 {
                pos += n;

                col += n;

                continue;
            }
        } else {
            let mut moved = false;

            for (i, &b) in run.iter().enumerate() {
                if !b.is_ascii() || !bytes[i + 1].is_ascii() {
                    break;
                }

                let width = if b == b'\t' {
                    tab_size - col % tab_size
                } else {
                    1
                };

                if col + width > max_col {
                    return (pos, col);
                }

                pos += 1;

                col += width;

                moved = true;
            }

            if moved {
                continue;
            }
        }

        let next = next_grapheme(line, pos);

        let g: Cow<str> = line.slice(pos..next).into();

        let width = grapheme_width(&g, col, tab_size);

        if col + width > max_col {
            break;
        }

        pos = next;

        col += width;
    }

    (pos, col)
}

/// Visual column of char offset `idx` in a line's content.
pub fn visual_col(line: RopeSlice, idx: usize, tab_size: usize) -> usize {
    advance(line, idx, usize::MAX, tab_size).1
}

/// Char offset of the grapheme boundary at or before visual column `target`.
pub fn char_at_col(line: RopeSlice, target: usize, tab_size: usize) -> usize {
    advance(line, usize::MAX, target, tab_size).0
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

    let content = line_content(rope, line);

    let target = pos - start;

    // Inside the line ending: step back to the end of the content.
    if target > content.len_chars() {
        return start + content.len_chars();
    }

    start + prev_grapheme(content, target)
}

/// The next grapheme boundary. From the end of a line's content it goes to the next line start.
pub fn next_boundary(rope: &Rope, pos: usize) -> usize {
    let line = rope.char_to_line(pos);

    let start = rope.line_to_char(line);

    let content = line_content(rope, line);

    let target = pos - start;

    if target < content.len_chars() {
        return start + next_grapheme(content, target);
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
            assert_eq!(visual_col(line.into(), idx, 4), expected, "{line:?} {idx}");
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
            assert_eq!(char_at_col(line.into(), col, 4), expected, "{line:?} {col}");
        }
    }

    /// Long lines span many rope chunks; columns must match a plain walk over the graphemes,
    /// including combining marks and tabs that fall on chunk edges.
    #[test]
    fn long_lines_across_chunks() {
        let unit = "ab\tcd e\u{301}f 漢 xyz;";

        let line = unit.repeat(500);

        let rope = Rope::from_str(&line);

        let slice = rope.slice(..);

        assert!(rope.chunks().count() > 5);

        use unicode_segmentation::UnicodeSegmentation;

        let (mut pos, mut col) = (0, 0);

        for (i, g) in line.graphemes(true).enumerate() {
            if i % 7 == 0 {
                assert_eq!(visual_col(slice, pos, 4), col, "at char {pos}");

                assert_eq!(char_at_col(slice, col, 4), pos, "at col {col}");

                assert_eq!(next_grapheme(slice, pos), pos + g.chars().count());
            }

            pos += g.chars().count();

            col += grapheme_width(g, col, 4);

            if i % 7 == 0 {
                assert_eq!(prev_grapheme(slice, pos), pos - g.chars().count());
            }
        }

        assert_eq!(visual_col(slice, usize::MAX, 4), col);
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
