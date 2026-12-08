//! Draws the app into the cell grid. Work is proportional to what is on screen.

use std::io::{self, Write};

use crossterm::style::Color;
use editor_core::Editor;
use editor_core::text;
use unicode_segmentation::UnicodeSegmentation;

use crate::app::{App, Focus};
use crate::grid::{Grid, Screen};
use crate::layout::Rect;
use crate::quick_input::QuickInput;
use crate::tabs::Group;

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

/// VS Code's `statusBar.noFolderBackground`.
const STATUS_NO_FOLDER_BG: Color = rgb(0x68, 0x21, 0x7a);

const TAB_BAR_BG: Color = rgb(0x25, 0x25, 0x26);

const TAB_INACTIVE_BG: Color = rgb(0x2d, 0x2d, 0x2d);

const TAB_INACTIVE_FG: Color = rgb(0x96, 0x96, 0x96);

const TAB_ACTIVE_FG: Color = rgb(0xff, 0xff, 0xff);

const DIVIDER: Color = rgb(0x44, 0x44, 0x44);

const SIDEBAR_BG: Color = rgb(0x25, 0x25, 0x26);

const SIDEBAR_FG: Color = rgb(0xcc, 0xcc, 0xcc);

/// Gitignored files, and secondary text.
const DIM_FG: Color = rgb(0x8c, 0x8c, 0x8c);

const LIST_ACTIVE_BG: Color = rgb(0x04, 0x39, 0x5e);

const LIST_INACTIVE_BG: Color = rgb(0x37, 0x37, 0x3d);

const INPUT_BG: Color = rgb(0x3c, 0x3c, 0x3c);

/// Renders a frame and writes the changed cells in one buffered write.
pub fn draw(app: &mut App, screen: &mut Screen, out: &mut impl Write) -> io::Result<()> {
    let cursor = paint(app, screen.grid());

    screen.flush(cursor, out)
}

/// Paints the whole app. Returns where the terminal cursor goes.
fn paint(app: &mut App, grid: &mut Grid) -> Option<(u16, u16)> {
    let (width, height) = (grid.width(), grid.height());

    grid.fill(FG, BG);

    if height == 0 {
        return None;
    }

    let main_height = height - 1;

    let sidebar = if app.sidebar_visible && width >= 30 {
        (width / 4).clamp(20, 40)
    } else {
        0
    };

    if sidebar > 0 {
        draw_explorer(
            app,
            grid,
            Rect {
                x: 0,
                y: 0,
                width: sidebar,
                height: main_height,
            },
        );
    }

    let left = if sidebar > 0 { sidebar + 1 } else { 0 };

    let area = Rect {
        x: left,
        y: 0,
        width: width - left,
        height: main_height,
    };

    let mut cursor = draw_groups(app, grid, area);

    draw_status(app, grid, height - 1);

    if let Some(q) = &mut app.quick_input {
        cursor = draw_quick_input(q, grid);
    } else if app.focus != Focus::Editor {
        cursor = None;
    }

    // Leave each document on the view its active tab shows, for the next command.
    app.active_editor_mut();

    cursor
}

fn draw_groups(app: &mut App, grid: &mut Grid, area: Rect) -> Option<(u16, u16)> {
    let rects = if app.maximized {
        vec![(app.active_group, area)]
    } else {
        app.layout.rects(area)
    };

    // The column after a group that does not reach the right edge is a divider.
    for (_, rect) in &rects {
        let x = rect.x + rect.width;

        if x < area.x + area.width {
            for y in rect.y..rect.y + rect.height {
                grid.set(x, y, "│", 1, DIVIDER, BG);
            }
        }
    }

    let mut cursor = None;

    for (id, rect) in rects {
        let Some(group) = app.groups.iter().find(|g| g.id == id) else {
            continue;
        };

        let active = id == app.active_group;

        draw_tabs(app, group, grid, rect, active);

        let Some(tab) = group.active_tab().cloned() else {
            continue;
        };

        let Some(doc) = app.docs.get_mut(&tab.doc) else {
            continue;
        };

        let editor = &mut doc.editor;

        editor.activate_view(tab.view);

        let text_area = Rect {
            y: rect.y + 1,
            height: rect.height.saturating_sub(1),
            ..rect
        };

        let gutter = (gutter_width(editor.text().len_lines()) as u16).min(text_area.width);

        editor.view.width = (text_area.width - gutter) as usize;

        editor.view.height = text_area.height as usize;

        if active {
            editor.scroll_to_cursor();
        }

        let at = draw_text(editor, grid, text_area, gutter);

        if active {
            cursor = at;
        }
    }

    cursor
}

fn clear(grid: &mut Grid, rect: Rect, fg: Color, bg: Color) {
    for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            grid.set(x, y, " ", 1, fg, bg);
        }
    }
}

/// The tab bar: name, a dot when dirty, a flag when pinned. The active tab stays in view.
fn draw_tabs(app: &App, group: &Group, grid: &mut Grid, rect: Rect, active_group: bool) {
    if rect.height == 0 {
        return;
    }

    clear(
        grid,
        Rect { height: 1, ..rect },
        TAB_INACTIVE_FG,
        TAB_BAR_BG,
    );

    let labels: Vec<String> = group
        .tabs
        .iter()
        .map(|t| {
            let Some(doc) = app.docs.get(&t.doc) else {
                return String::new();
            };

            let pin = if t.pinned { "⚑ " } else { "" };

            let mark = if doc.editor.is_dirty() { '●' } else { ' ' };

            // shortcut: preview tabs are italic in VS Code; the grid has no italics, so a tilde.
            let preview = if t.preview { "~" } else { "" };

            format!(" {pin}{preview}{} {mark} ", doc.name())
        })
        .collect();

    let widths: Vec<u16> = labels.iter().map(|l| text_width(l)).collect();

    // Scroll so the active tab fits.
    let mut first = 0;

    while first < group.active && widths[first..=group.active].iter().sum::<u16>() > rect.width {
        first += 1;
    }

    let mut x = rect.x;

    for (i, label) in labels.iter().enumerate().skip(first) {
        let is_active = i == group.active;

        let (fg, bg) = match (is_active, active_group) {
            (true, true) => (TAB_ACTIVE_FG, BG),
            (true, false) => (SIDEBAR_FG, BG),
            _ => (TAB_INACTIVE_FG, TAB_INACTIVE_BG),
        };

        x = put_str_clipped(grid, x, rect.y, label, fg, bg, rect.x + rect.width);

        if x >= rect.x + rect.width {
            break;
        }

        // One column between tabs, like VS Code's tab border.
        x += 1;
    }
}

fn draw_explorer(app: &mut App, grid: &mut Grid, rect: Rect) {
    clear(grid, rect, SIDEBAR_FG, SIDEBAR_BG);

    for y in rect.y..rect.y + rect.height {
        grid.set(rect.x + rect.width, y, "│", 1, DIVIDER, BG);
    }

    let right = rect.x + rect.width;

    put_str_clipped(grid, rect.x, rect.y, " EXPLORER", DIM_FG, SIDEBAR_BG, right);

    let explorer = &mut app.explorer;

    let Some(root) = &explorer.root else {
        put_str_clipped(
            grid,
            rect.x,
            rect.y + 2,
            "  You have not yet opened a folder.",
            SIDEBAR_FG,
            SIDEBAR_BG,
            right,
        );

        return;
    };

    let name = root
        .file_name()
        .map_or_else(|| root.to_string_lossy(), |n| n.to_string_lossy())
        .to_uppercase();

    put_str_clipped(
        grid,
        rect.x,
        rect.y + 1,
        &format!(" ▾ {name}"),
        SIDEBAR_FG,
        SIDEBAR_BG,
        right,
    );

    let rows_y = rect.y + 2;

    let height = rect.height.saturating_sub(2) as usize;

    explorer.height = height;

    if explorer.cursor < explorer.top {
        explorer.top = explorer.cursor;
    } else if height > 0 && explorer.cursor >= explorer.top + height {
        explorer.top = explorer.cursor + 1 - height;
    }

    explorer.top = explorer
        .top
        .min(explorer.len().saturating_sub(height.max(1)));

    let focused = app.focus == Focus::Explorer && app.quick_input.is_none();

    for i in explorer.top..(explorer.top + height).min(explorer.len()) {
        let Some(row) = explorer.row(i) else {
            continue;
        };

        let y = rows_y + (i - explorer.top) as u16;

        let bg = match (i == explorer.cursor, focused) {
            (true, true) => LIST_ACTIVE_BG,
            (true, false) => LIST_INACTIVE_BG,
            _ => SIDEBAR_BG,
        };

        clear(
            grid,
            Rect {
                y,
                height: 1,
                ..rect
            },
            SIDEBAR_FG,
            bg,
        );

        let icon = match (row.is_dir, row.expanded) {
            (true, true) => "▾ ",
            (true, false) => "▸ ",
            _ => "  ",
        };

        let fg = if row.ignored { DIM_FG } else { SIDEBAR_FG };

        let label = format!("{}{icon}{}", "  ".repeat(row.depth + 1), row.name);

        put_str_clipped(grid, rect.x, y, &label, fg, bg, right);
    }
}

/// The question box at the top centre. Returns the cursor for a text field.
fn draw_quick_input(q: &mut QuickInput, grid: &mut Grid) -> Option<(u16, u16)> {
    let width = grid.width().saturating_sub(4).min(80);

    if width < 10 || grid.height() < 4 {
        return None;
    }

    let x = (grid.width() - width) / 2;

    let right = x + width;

    let mut y = 1;

    // The title wraps; long lists of file names still show.
    let title: Vec<char> = q.title.chars().collect();

    for chunk in title.chunks((width - 2) as usize).take(4) {
        let line: String = chunk.iter().collect();

        clear(
            grid,
            Rect {
                x,
                y,
                width,
                height: 1,
            },
            SIDEBAR_FG,
            TAB_BAR_BG,
        );

        put_str_clipped(grid, x + 1, y, &line, SIDEBAR_FG, TAB_BAR_BG, right - 1);

        y += 1;
    }

    if let Some(input) = &mut q.input {
        let field = Rect {
            x,
            y,
            width,
            height: 1,
        };

        clear(grid, field, FG, TAB_BAR_BG);

        let inner = Rect {
            x: x + 1,
            width: width - 2,
            ..field
        };

        clear(grid, inner, FG, INPUT_BG);

        input.view.width = inner.width as usize;

        input.view.height = 1;

        input.scroll_to_cursor();

        let cursor = draw_text_colored(input, grid, inner, 0, INPUT_BG);

        clear(grid, Rect { y: y + 1, ..field }, FG, TAB_BAR_BG);

        return cursor;
    }

    for (i, item) in q.items.iter().enumerate() {
        let bg = if i == q.selected {
            LIST_ACTIVE_BG
        } else {
            TAB_BAR_BG
        };

        clear(
            grid,
            Rect {
                x,
                y,
                width,
                height: 1,
            },
            SIDEBAR_FG,
            bg,
        );

        put_str_clipped(grid, x + 2, y, item, SIDEBAR_FG, bg, right);

        y += 1;
    }

    clear(
        grid,
        Rect {
            x,
            y,
            width,
            height: 1,
        },
        SIDEBAR_FG,
        TAB_BAR_BG,
    );

    None
}

/// Line numbers right-aligned, at least 3 digits wide, with one space on each side.
fn gutter_width(line_count: usize) -> usize {
    line_count.to_string().len().max(3) + 2
}

fn draw_text(editor: &Editor, grid: &mut Grid, area: Rect, gutter: u16) -> Option<(u16, u16)> {
    draw_text_colored(editor, grid, area, gutter, BG)
}

/// Draws the visible lines of `editor` into `area`, with a line-number gutter `gutter` wide
/// (none when 0). Returns the primary cursor's cell when it is in view.
fn draw_text_colored(
    editor: &Editor,
    grid: &mut Grid,
    area: Rect,
    gutter: u16,
    bg_color: Color,
) -> Option<(u16, u16)> {
    let rope = editor.text();

    let view = editor.view;

    let ranges = editor.selection().ranges();

    let primary = editor.selection().primary();

    let cursor_line = rope.char_to_line(primary.head);

    let gutter = gutter as usize;

    let x0 = area.x as usize;

    for row in 0..view.height.min(area.height as usize) {
        let line = view.top + row;

        if line >= rope.len_lines() {
            break;
        }

        let y = area.y + row as u16;

        if gutter > 0 {
            let number_fg = if line == cursor_line {
                LINE_NUMBER_ACTIVE
            } else {
                LINE_NUMBER
            };

            put_str_clipped(
                grid,
                area.x,
                y,
                &format!("{:>w$} ", line + 1, w = gutter.saturating_sub(1)),
                number_fg,
                bg_color,
                area.x + gutter as u16,
            );
        }

        let line_start = rope.line_to_char(line);

        let next_line_start = line_start + rope.line(line).len_chars();

        // Ranges are sorted and disjoint, so their ends are sorted too.
        let first = ranges.partition_point(|r| r.end() < line_start);

        let last = ranges.partition_point(|r| r.start() <= next_line_start);

        let on_line = &ranges[first..last.max(first)];

        let plain = (FG, bg_color);

        let style = |pos: usize| {
            let selected = on_line.iter().any(|r| r.start() <= pos && pos < r.end());

            let secondary_cursor = on_line.iter().any(|r| r.head == pos && *r != primary);

            let bg = if selected { SELECTION_BG } else { bg_color };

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
                        grid.set((x0 + gutter + c - view.left) as u16, y, " ", 1, fg, bg);
                    }
                } else {
                    let mut buf = [0; 4];

                    grid.set(
                        (x0 + gutter + col - view.left) as u16,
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
        if (view.left..right).contains(&col) && style(pos) != plain {
            let (fg, bg) = style(pos);

            grid.set((x0 + gutter + col - view.left) as u16, y, " ", 1, fg, bg);
        }
    }

    let (line, col) = editor.cursor_position();

    let visible = (view.top..view.top + view.height).contains(&line)
        && (view.left..view.left + view.width).contains(&col);

    visible.then(|| {
        (
            (x0 + gutter + col - view.left) as u16,
            area.y + (line - view.top) as u16,
        )
    })
}

fn draw_status(app: &App, grid: &mut Grid, y: u16) {
    let bg = if app.explorer.root.is_some() {
        STATUS_BG
    } else {
        STATUS_NO_FOLDER_BG
    };

    for x in 0..grid.width() {
        grid.set(x, y, " ", 1, STATUS_FG, bg);
    }

    let message = match (&app.notice, app.status.is_empty()) {
        (Some(notice), true) => notice.as_str(),
        _ => app.status.as_str(),
    };

    let left = format!(" {message}");

    let right = app.active_editor().map(status_items).unwrap_or_default();

    let left_end = put_str_clipped(grid, 0, y, &left, STATUS_FG, bg, grid.width());

    let right_width = text_width(&right);

    if left_end + right_width < grid.width() {
        put_str_clipped(
            grid,
            grid.width() - right_width,
            y,
            &right,
            STATUS_FG,
            bg,
            grid.width(),
        );
    }
}

/// Cursor position, selection, indentation, encoding, line ending and language.
fn status_items(editor: &Editor) -> String {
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

    let indent = if editor.insert_spaces {
        format!("Spaces: {}", editor.tab_size)
    } else {
        format!("Tab Size: {}", editor.tab_size)
    };

    format!(
        "Ln {}, Col {}{selected}   {indent}   {encoding}   {}   {} ",
        line + 1,
        col + 1,
        buffer.line_ending().label(),
        editor.language().name()
    )
}

fn text_width(s: &str) -> u16 {
    s.graphemes(true)
        .map(|g| text::grapheme_width(g, 0, 1) as u16)
        .sum()
}

/// Writes text from `x`, clipped at column `right`. Returns the column after it.
fn put_str_clipped(
    grid: &mut Grid,
    mut x: u16,
    y: u16,
    s: &str,
    fg: Color,
    bg: Color,
    right: u16,
) -> u16 {
    let right = right.min(grid.width());

    for g in s.graphemes(true) {
        let width = text::grapheme_width(g, 0, 1);

        if x as usize + width > right as usize {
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

    use editor_core::{Buffer, Range, Selection};

    use super::*;

    /// Paints the app and returns the grid's rows and the cursor.
    fn screen_text(app: &mut App, width: u16, height: u16) -> (Vec<String>, Option<(u16, u16)>) {
        let mut grid = Grid::new(width, height);

        let cursor = paint(app, &mut grid);

        (grid.rows(), cursor)
    }

    fn app_with(text: &str) -> App {
        App::with_buffer(PathBuf::from("test.txt"), Buffer::from_text(text))
    }

    fn editor(app: &mut App) -> &mut Editor {
        app.active_editor_mut().unwrap()
    }

    #[test]
    fn draws_tab_gutter_text_and_cursor() {
        let mut app = app_with("ab\n\tc\x01");

        editor(&mut app).cursor_down(false);

        let (rows, cursor) = screen_text(&mut app, 14, 4);

        assert_eq!(rows[0], " test.txt     ");

        assert_eq!(rows[1], "   1 ab       ");

        assert_eq!(rows[2], "   2     c␁   ");

        assert_eq!(cursor, Some((5, 2)));
    }

    #[test]
    fn scrolls_horizontally_to_the_cursor_and_clips_wide_chars() {
        let mut app = app_with("漢字漢字漢字");

        editor(&mut app).cursor_end(false);

        let (rows, cursor) = screen_text(&mut app, 10, 3);

        // Text area is 5 cells; the cursor at col 12 puts left at 8.
        assert_eq!(rows[1], "   1 漢字 ");

        assert_eq!(cursor, Some((9, 1)));
    }

    #[test]
    fn secondary_cursors_are_drawn() {
        let mut app = app_with("abc");

        let e = editor(&mut app);

        e.set_selection(Selection::new(vec![Range::cursor(0), Range::cursor(2)], 0));

        e.view.width = 5;

        e.view.height = 1;

        let mut grid = Grid::new(10, 2);

        let area = Rect {
            x: 0,
            y: 0,
            width: 10,
            height: 1,
        };

        draw_text(editor(&mut app), &mut grid, area, 5);

        assert_eq!(grid.cell_mut(7, 0).map(|c| c.bg), Some(FG));

        assert_eq!(grid.cell_mut(5, 0).map(|c| c.bg), Some(BG));
    }

    #[test]
    fn split_groups_show_one_buffer_with_a_divider() {
        let mut app = app_with("hello");

        app.split(crate::layout::Direction::Right);

        editor(&mut app).cursor_end(false);

        editor(&mut app).type_text("!").unwrap();

        let (rows, cursor) = screen_text(&mut app, 25, 3);

        assert_eq!(rows[0], " test.txt ● │ test.txt ● ");

        assert_eq!(rows[1], "   1 hello! │   1 hello! ");

        // The right group is active.
        assert_eq!(cursor, Some((24, 1)));

        assert_eq!(
            app.active_editor().map(Editor::cursor_position),
            Some((0, 6))
        );
    }

    #[test]
    fn status_bar_shows_indentation_and_language() {
        let mut app = App::with_buffer(
            PathBuf::from("main.rs"),
            Buffer::from_text("fn x() {\n\tlet\n}\n"),
        );

        let (rows, _) = screen_text(&mut app, 80, 3);

        assert!(
            rows[2].ends_with("Ln 1, Col 1   Tab Size: 4   UTF-8   LF   Rust "),
            "{}",
            rows[2]
        );
    }

    #[test]
    fn quick_input_draws_over_the_editor_with_its_cursor() {
        let mut app = app_with("x");

        app.quick_input = Some(QuickInput::text(
            "Rename a.txt".into(),
            "a.txt",
            (0, 1),
            crate::quick_input::Accept::Rename(PathBuf::from("a.txt")),
        ));

        let (rows, cursor) = screen_text(&mut app, 30, 6);

        assert!(rows[1].contains("Rename a.txt"), "{rows:?}");

        assert!(rows[2].contains("a.txt"), "{rows:?}");

        // The box starts at column 2; the field one further, and the stem is one char.
        assert_eq!(cursor, Some((4, 2)), "after the selected stem");
    }
}
