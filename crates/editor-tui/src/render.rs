//! Draws the app into the cell grid. Work is proportional to the visible lines.

use std::io::{self, Write};

use crossterm::style::Color;
use editor_core::Editor;
use editor_core::text;
use unicode_segmentation::UnicodeSegmentation;

use crate::app::App;
use crate::grid::{Grid, Screen};

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb { r, g, b }
}

const FG: Color = rgb(0xd4, 0xd4, 0xd4);

const BG: Color = rgb(0x1e, 0x1e, 0x1e);

const SELECTION_BG: Color = rgb(0x26, 0x4f, 0x78);

const LINE_NUMBER: Color = rgb(0x85, 0x85, 0x85);

const LINE_NUMBER_ACTIVE: Color = rgb(0xc6, 0xc6, 0xc6);

const STATUS_FG: Color = rgb(0xff, 0xff, 0xff);

const STATUS_BG: Color = rgb(0x00, 0x7a, 0xcc);

/// Renders a frame and writes the changed cells in one buffered write.
pub fn draw(app: &mut App, screen: &mut Screen, out: &mut impl Write) -> io::Result<()> {
    let grid = screen.grid();

    let (width, height) = (grid.width() as usize, grid.height() as usize);

    let gutter = gutter_width(app.editor.text().len_lines()).min(width);

    let editor = &mut app.editor;

    editor.view.width = width - gutter;

    editor.view.height = height.saturating_sub(1);

    editor.scroll_to_cursor();

    grid.fill(FG, BG);

    let cursor = draw_text(&app.editor, grid, gutter);

    if height > 0 {
        draw_status(app, grid, height as u16 - 1);
    }

    screen.flush(cursor, out)
}

/// Line numbers right-aligned, at least 3 digits wide, with one space on each side.
fn gutter_width(line_count: usize) -> usize {
    line_count.to_string().len().max(3) + 2
}

fn draw_text(editor: &Editor, grid: &mut Grid, gutter: usize) -> Option<(u16, u16)> {
    let rope = editor.text();

    let view = editor.view;

    let ranges = editor.selection().ranges();

    let primary = editor.selection().primary();

    let cursor_line = rope.char_to_line(primary.head);

    for row in 0..view.height {
        let line = view.top + row;

        if line >= rope.len_lines() {
            break;
        }

        let y = row as u16;

        let number_fg = if line == cursor_line {
            LINE_NUMBER_ACTIVE
        } else {
            LINE_NUMBER
        };

        put_str(
            grid,
            0,
            y,
            &format!("{:>w$} ", line + 1, w = gutter.saturating_sub(1)),
            number_fg,
            BG,
        );

        let line_start = rope.line_to_char(line);

        let next_line_start = line_start + rope.line(line).len_chars();

        // Ranges are sorted and disjoint, so their ends are sorted too.
        let first = ranges.partition_point(|r| r.end() < line_start);

        let last = ranges.partition_point(|r| r.start() <= next_line_start);

        let on_line = &ranges[first..last.max(first)];

        let style = |pos: usize| {
            let selected = on_line.iter().any(|r| r.start() <= pos && pos < r.end());

            let secondary_cursor = on_line.iter().any(|r| r.head == pos && *r != primary);

            let bg = if selected { SELECTION_BG } else { BG };

            if secondary_cursor { (bg, FG) } else { (FG, bg) }
        };

        let right = view.left + view.width;

        let mut col = 0;

        let mut pos = line_start;

        for g in text::line_string(rope, line).graphemes(true) {
            if col >= right {
                break;
            }

            let width = text::grapheme_width(g, col, editor.tab_size);

            if col + width > view.left {
                let (fg, bg) = style(pos);

                if g == "\t" || col < view.left || col + width > right {
                    // Tabs, and wide graphemes cut by the view edge, become spaces.
                    for c in col.max(view.left)..(col + width).min(right) {
                        grid.set((gutter + c - view.left) as u16, y, " ", 1, fg, bg);
                    }
                } else {
                    let mut buf = [0; 4];

                    grid.set(
                        (gutter + col - view.left) as u16,
                        y,
                        displayed(g, &mut buf),
                        width,
                        fg,
                        bg,
                    );
                }
            }

            col += width;

            pos += g.chars().count();
        }

        // A selected line break or a secondary cursor at the line end shows as one cell.
        if (view.left..right).contains(&col) && style(pos) != (FG, BG) {
            let (fg, bg) = style(pos);

            grid.set((gutter + col - view.left) as u16, y, " ", 1, fg, bg);
        }
    }

    let (line, col) = editor.cursor_position();

    let visible = (view.top..view.top + view.height).contains(&line)
        && (view.left..view.left + view.width).contains(&col);

    visible.then(|| ((gutter + col - view.left) as u16, (line - view.top) as u16))
}

fn draw_status(app: &App, grid: &mut Grid, y: u16) {
    for x in 0..grid.width() {
        grid.set(x, y, " ", 1, STATUS_FG, STATUS_BG);
    }

    let editor = &app.editor;

    let name = app
        .path
        .as_ref()
        .and_then(|p| p.file_name())
        .map_or_else(|| "Untitled".into(), |n| n.to_string_lossy());

    let dirty = if editor.is_dirty() { " ●" } else { "" };

    let message = match (&app.notice, app.status.is_empty()) {
        (Some(notice), true) => notice.as_str(),
        _ => app.status.as_str(),
    };

    let left = format!(" {name}{dirty}  {message}");

    let (line, col) = editor.cursor_position();

    let selection = editor.selection();

    let selected = match selection.ranges().len() {
        1 if selection.primary().is_empty() => String::new(),
        1 => {
            let r = selection.primary();

            format!(" ({} selected)", r.end() - r.start())
        }
        n => format!(" ({n} selections)"),
    };

    let buffer = editor.buffer();

    let encoding = if buffer.has_bom() {
        "UTF-8 with BOM"
    } else {
        "UTF-8"
    };

    let right = format!(
        "Ln {}, Col {}{selected}   {encoding}   {} ",
        line + 1,
        col + 1,
        buffer.line_ending().label()
    );

    let left_end = put_str(grid, 0, y, &left, STATUS_FG, STATUS_BG);

    let right_width = right.chars().count() as u16;

    if left_end + right_width < grid.width() {
        put_str(
            grid,
            grid.width() - right_width,
            y,
            &right,
            STATUS_FG,
            STATUS_BG,
        );
    }
}

/// Writes text from `x`, clipped at the grid edge. Returns the column after it.
fn put_str(grid: &mut Grid, mut x: u16, y: u16, s: &str, fg: Color, bg: Color) -> u16 {
    for g in s.graphemes(true) {
        let width = text::grapheme_width(g, 0, 1);

        if x as usize + width > grid.width() as usize {
            break;
        }

        let mut buf = [0; 4];

        grid.set(x, y, displayed(g, &mut buf), width, fg, bg);

        x += width as u16;
    }

    x
}

/// Control characters never reach the terminal; they show as Unicode control pictures.
fn displayed<'a>(g: &'a str, buf: &'a mut [u8; 4]) -> &'a str {
    let mut chars = g.chars();

    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_control() => {
            let picture = match c as u32 {
                n @ 0..0x20 => char::from_u32(0x2400 + n).unwrap_or('\u{FFFD}'),
                0x7f => '\u{2421}',
                _ => '\u{FFFD}',
            };

            picture.encode_utf8(buf)
        }
        _ => g,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use editor_core::{Buffer, Command, Range, Selection};

    use super::*;

    fn screen_text(app: &mut App, width: u16, height: u16) -> (Vec<String>, Option<(u16, u16)>) {
        let mut screen = Screen::new(width, height);

        let mut sink = Vec::new();

        draw(app, &mut screen, &mut sink).unwrap();

        // Re-render into a grid we can read back.
        let mut grid = Grid::new(width, height);

        grid.fill(FG, BG);

        let gutter = gutter_width(app.editor.text().len_lines()).min(width as usize);

        let cursor = draw_text(&app.editor, &mut grid, gutter);

        (grid.rows(), cursor)
    }

    fn app_with(text: &str) -> App {
        let mut app = App::new(Some(PathBuf::from("test.txt")));

        app.loaded(Ok(Buffer::from_text(text)));

        app
    }

    #[test]
    fn draws_gutter_text_and_cursor() {
        let mut app = app_with("ab\n\tc\x01");

        app.editor
            .execute(&Command::CursorDown { select: false })
            .unwrap();

        let (rows, cursor) = screen_text(&mut app, 12, 3);

        assert_eq!(rows[0], "   1 ab     ");

        assert_eq!(rows[1], "   2     c␁ ");

        assert_eq!(cursor, Some((5, 1)));
    }

    #[test]
    fn scrolls_horizontally_to_the_cursor_and_clips_wide_chars() {
        let mut app = app_with("漢字漢字漢字");

        app.editor
            .execute(&Command::CursorEnd { select: false })
            .unwrap();

        let (rows, cursor) = screen_text(&mut app, 10, 2);

        // Text area is 5 cells; the cursor at col 12 puts left at 8.
        assert_eq!(rows[0], "   1 漢字 ");

        assert_eq!(cursor, Some((9, 0)));
    }

    #[test]
    fn secondary_cursors_are_drawn() {
        let mut app = app_with("abc");

        app.editor
            .set_selection(Selection::new(vec![Range::cursor(0), Range::cursor(2)], 0));

        app.editor.view.width = 5;

        app.editor.view.height = 1;

        let mut grid = Grid::new(10, 2);

        draw_text(&app.editor, &mut grid, 5);

        assert_eq!(grid.cell_mut(7, 0).map(|c| c.bg), Some(FG));

        assert_eq!(grid.cell_mut(5, 0).map(|c| c.bg), Some(BG));
    }
}
