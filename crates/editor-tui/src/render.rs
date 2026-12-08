//! Draws the app into the cell grid. Work is proportional to what is on screen.

use std::io::{self, Write};

use crossterm::style::Color;
use editor_core::text;
use editor_core::theme::{Rgb, Theme};
use editor_core::{Editor, Rope};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::{App, Focus, SideView};
use crate::find::{Field, FindWidget};
use crate::grid::{Grid, Screen};
use crate::layout::Rect;
use crate::picker::Picker;
use crate::quick_input::QuickInput;
use crate::search_view::{self, Row};
use crate::tabs::Group;

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb { r, g, b }
}

fn color(c: Rgb) -> Color {
    rgb(c.0, c.1, c.2)
}

/// The colours a frame is drawn with, from the theme.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Palette {
    fg: Color,
    bg: Color,
    selection: Color,
    line_number: Color,
    line_number_active: Color,
    indent_guide: Color,
    indent_guide_active: Color,
    bracket_match: Color,
    status_fg: Color,
    status_bg: Color,
    status_no_folder: Color,
    tab_bar: Color,
    tab_inactive_bg: Color,
    tab_inactive_fg: Color,
    tab_active_fg: Color,
    divider: Color,
    sidebar_bg: Color,
    sidebar_fg: Color,
    /// Gitignored files, and secondary text.
    dim: Color,
    error: Color,
    list_active_bg: Color,
    list_active_fg: Color,
    list_inactive_bg: Color,
    /// Matched characters in lists.
    list_highlight: Color,
    widget_bg: Color,
    input_bg: Color,
    input_fg: Color,
    /// The find match at the selection, and the others.
    find_match: Color,
    find_highlight: Color,
    /// An option toggle that is on.
    toggle_on: Color,
    toggle_on_fg: Color,
}

impl Palette {
    /// Text on a list row: light on the selected row's background.
    fn row_fg(&self, bg: Color) -> Color {
        if bg == self.list_active_bg {
            self.list_active_fg
        } else {
            self.sidebar_fg
        }
    }

    pub(crate) fn new(theme: &Theme) -> Self {
        let c = |key| color(theme.color(key));

        Self {
            fg: c("editor.foreground"),
            bg: c("editor.background"),
            selection: c("editor.selectionBackground"),
            line_number: c("editorLineNumber.foreground"),
            line_number_active: c("editorLineNumber.activeForeground"),
            indent_guide: c("editorIndentGuide.background1"),
            indent_guide_active: c("editorIndentGuide.activeBackground1"),
            bracket_match: c("editorBracketMatch.background"),
            status_fg: c("statusBar.foreground"),
            status_bg: c("statusBar.background"),
            status_no_folder: c("statusBar.noFolderBackground"),
            tab_bar: c("editorGroupHeader.tabsBackground"),
            tab_inactive_bg: c("tab.inactiveBackground"),
            tab_inactive_fg: c("tab.inactiveForeground"),
            tab_active_fg: c("tab.activeForeground"),
            divider: c("editorGroup.border"),
            sidebar_bg: c("sideBar.background"),
            sidebar_fg: c("sideBar.foreground"),
            dim: c("descriptionForeground"),
            error: c("errorForeground"),
            list_active_bg: c("list.activeSelectionBackground"),
            list_active_fg: c("list.activeSelectionForeground"),
            list_inactive_bg: c("list.inactiveSelectionBackground"),
            list_highlight: c("list.highlightForeground"),
            widget_bg: c("editorWidget.background"),
            input_bg: c("input.background"),
            input_fg: c("input.foreground"),
            find_match: c("editor.findMatchBackground"),
            find_highlight: c("editor.findMatchHighlightBackground"),
            toggle_on: c("inputOption.activeBackground"),
            toggle_on_fg: c("inputOption.activeForeground"),
        }
    }
}

/// Rows the quick-open list shows at most.
const PICKER_ROWS: usize = 15;

/// Renders a frame and writes the changed cells in one buffered write.
pub fn draw(app: &mut App, screen: &mut Screen, out: &mut impl Write) -> io::Result<()> {
    let cursor = paint(app, screen.grid());

    screen.flush(cursor, out)
}

/// Paints the whole app. Returns where the terminal cursor goes.
fn paint(app: &mut App, grid: &mut Grid) -> Option<(u16, u16)> {
    let p = &Palette::new(&app.theme);

    let (width, height) = (grid.width(), grid.height());

    grid.fill(p.fg, p.bg);

    if height == 0 {
        return None;
    }

    let main_height = height - 1;

    let sidebar = if app.sidebar_visible && width >= 30 {
        (width / 4).clamp(20, 40)
    } else {
        0
    };

    let mut search_cursor = None;

    if sidebar > 0 {
        let rect = Rect {
            x: 0,
            y: 0,
            width: sidebar,
            height: main_height,
        };

        if app.side_view == SideView::Search {
            search_cursor = draw_search(p, app, grid, rect);
        } else {
            draw_explorer(p, app, grid, rect);
        }
    }

    let left = if sidebar > 0 { sidebar + 1 } else { 0 };

    let area = Rect {
        x: left,
        y: 0,
        width: width - left,
        height: main_height,
    };

    let mut cursor = draw_groups(p, app, grid, area);

    draw_status(p, app, grid, height - 1);

    if let Some(q) = &mut app.quick_input {
        cursor = draw_quick_input(p, q, grid);
    } else if let Some(picker) = &mut app.picker {
        cursor = draw_picker(p, picker, grid);
    } else if app.search_focused() {
        cursor = search_cursor;
    } else if app.focus != Focus::Editor {
        cursor = None;
    }

    // Leave each document on the view its active tab shows, for the next command.
    app.active_editor_mut();

    cursor
}

fn draw_groups(p: &Palette, app: &mut App, grid: &mut Grid, area: Rect) -> Option<(u16, u16)> {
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
                grid.set(x, y, "│", 1, p.divider, p.bg);
            }
        }
    }

    let mut cursor = None;

    for (id, rect) in rects {
        let Some(group) = app.groups.iter().find(|g| g.id == id) else {
            continue;
        };

        let active = id == app.active_group;

        draw_tabs(p, app, group, grid, rect, active);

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

        let marks = if app.find.visible {
            app.find
                .matches_for(tab.doc, editor.version())
                .unwrap_or(&[])
        } else {
            &[]
        };

        let look = Look {
            fg: p.fg,
            bg: p.bg,
            marks,
            theme: Some(&app.theme),
        };

        let at = draw_text_colored(p, editor, grid, text_area, gutter, &look);

        if !active {
            continue;
        }

        cursor = at;

        if app.find.visible {
            let primary = editor.selection().primary();

            let label =
                app.find
                    .count_label(tab.doc, editor.version(), (primary.start(), primary.end()));

            let at = draw_find(p, &mut app.find, &label, grid, text_area);

            if app.find.field.is_some() {
                cursor = at;
            }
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
fn draw_tabs(
    p: &Palette,
    app: &App,
    group: &Group,
    grid: &mut Grid,
    rect: Rect,
    active_group: bool,
) {
    if rect.height == 0 {
        return;
    }

    clear(
        grid,
        Rect { height: 1, ..rect },
        p.tab_inactive_fg,
        p.tab_bar,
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
            (true, true) => (p.tab_active_fg, p.bg),
            (true, false) => (p.sidebar_fg, p.bg),
            _ => (p.tab_inactive_fg, p.tab_inactive_bg),
        };

        x = put_str_clipped(grid, x, rect.y, label, fg, bg, rect.x + rect.width);

        if x >= rect.x + rect.width {
            break;
        }

        // One column between tabs, like VS Code's tab border.
        x += 1;
    }
}

fn draw_explorer(p: &Palette, app: &mut App, grid: &mut Grid, rect: Rect) {
    clear(grid, rect, p.sidebar_fg, p.sidebar_bg);

    for y in rect.y..rect.y + rect.height {
        grid.set(rect.x + rect.width, y, "│", 1, p.divider, p.bg);
    }

    let right = rect.x + rect.width;

    put_str_clipped(
        grid,
        rect.x,
        rect.y,
        " EXPLORER",
        p.dim,
        p.sidebar_bg,
        right,
    );

    let explorer = &mut app.explorer;

    let Some(root) = &explorer.root else {
        put_str_clipped(
            grid,
            rect.x,
            rect.y + 2,
            "  You have not yet opened a folder.",
            p.sidebar_fg,
            p.sidebar_bg,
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
        p.sidebar_fg,
        p.sidebar_bg,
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

    let focused = app.focus == Focus::Explorer && app.quick_input.is_none() && app.picker.is_none();

    for i in explorer.top..(explorer.top + height).min(explorer.len()) {
        let Some(row) = explorer.row(i) else {
            continue;
        };

        let y = rows_y + (i - explorer.top) as u16;

        let bg = match (i == explorer.cursor, focused) {
            (true, true) => p.list_active_bg,
            (true, false) => p.list_inactive_bg,
            _ => p.sidebar_bg,
        };

        clear(
            grid,
            Rect {
                y,
                height: 1,
                ..rect
            },
            p.sidebar_fg,
            bg,
        );

        let icon = match (row.is_dir, row.expanded) {
            (true, true) => "▾ ",
            (true, false) => "▸ ",
            _ => "  ",
        };

        let fg = if row.ignored { p.dim } else { p.row_fg(bg) };

        let label = format!("{}{icon}{}", "  ".repeat(row.depth + 1), row.name);

        put_str_clipped(grid, rect.x, y, &label, fg, bg, right);
    }
}

/// The question box at the top centre. Returns the cursor for a text field.
fn draw_quick_input(p: &Palette, q: &mut QuickInput, grid: &mut Grid) -> Option<(u16, u16)> {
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
            p.sidebar_fg,
            p.widget_bg,
        );

        put_str_clipped(grid, x + 1, y, &line, p.sidebar_fg, p.widget_bg, right - 1);

        y += 1;
    }

    if let Some(input) = &mut q.input {
        let field = Rect {
            x,
            y,
            width,
            height: 1,
        };

        clear(grid, field, p.fg, p.widget_bg);

        let inner = Rect {
            x: x + 1,
            width: width - 2,
            ..field
        };

        let cursor = draw_input(p, input, grid, inner);

        clear(grid, Rect { y: y + 1, ..field }, p.fg, p.widget_bg);

        return cursor;
    }

    for (i, item) in q.items.iter().enumerate() {
        let bg = if i == q.selected {
            p.list_active_bg
        } else {
            p.widget_bg
        };

        clear(
            grid,
            Rect {
                x,
                y,
                width,
                height: 1,
            },
            p.sidebar_fg,
            bg,
        );

        put_str_clipped(grid, x + 2, y, item, p.row_fg(bg), bg, right);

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
        p.sidebar_fg,
        p.widget_bg,
    );

    None
}

/// Text in runs, with the chars at `highlights` in `p.list_highlight`. Returns the column after it.
#[allow(clippy::too_many_arguments)]
fn put_highlighted(
    p: &Palette,
    grid: &mut Grid,
    x: u16,
    y: u16,
    s: &str,
    highlights: &[usize],
    fg: Color,
    bg: Color,
    right: u16,
) -> u16 {
    let mut x = x;

    let mut run = String::new();

    let mut lit = false;

    for (i, c) in s.chars().enumerate() {
        let on = highlights.contains(&i);

        if on != lit && !run.is_empty() {
            x = put_str_clipped(
                grid,
                x,
                y,
                &run,
                if lit { p.list_highlight } else { fg },
                bg,
                right,
            );

            run.clear();
        }

        lit = on;

        run.push(c);
    }

    put_str_clipped(
        grid,
        x,
        y,
        &run,
        if lit { p.list_highlight } else { fg },
        bg,
        right,
    )
}

/// The find widget at the top right of the editor: the find input with its options, the match
/// count, and the replace input when shown. Returns the focused input's cursor.
fn draw_find(
    p: &Palette,
    find: &mut FindWidget,
    label: &str,
    grid: &mut Grid,
    area: Rect,
) -> Option<(u16, u16)> {
    let width = area.width.min(54);

    let rows = if find.replace_visible { 2 } else { 1 };

    if width < 30 || area.height < rows + 1 {
        return None;
    }

    let x = area.x + area.width - width;

    let right = x + width;

    clear(
        grid,
        Rect {
            x,
            y: area.y,
            width,
            height: rows,
        },
        p.sidebar_fg,
        p.widget_bg,
    );

    let chevron = if find.replace_visible { "⌄" } else { "›" };

    put_str_clipped(grid, x, area.y, chevron, p.sidebar_fg, p.widget_bg, right);

    // " 12 of 345 ↑ ↓ ×" after the input and its three toggles.
    let tail = format!(" {label:<10} ↑ ↓ ×");

    let input_width = width.saturating_sub(2 + 9 + text_width(&tail).min(width / 2));

    let field = |y| Rect {
        x: x + 1,
        y,
        width: input_width,
        height: 1,
    };

    let mut cursor = None;

    let at = draw_input(p, &mut find.find, grid, field(area.y));

    if find.field == Some(Field::Find) {
        cursor = at;
    }

    let toggles = [
        ("Aa", find.match_case),
        ("ab", find.whole_word),
        (".*", find.regex),
    ];

    let after = draw_toggles(p, grid, x + 1 + input_width, area.y, &toggles, right);

    let fg = if find.error.is_some() {
        p.error
    } else {
        p.sidebar_fg
    };

    put_str_clipped(grid, after, area.y, &tail, fg, p.widget_bg, right);

    if find.replace_visible {
        let y = area.y + 1;

        let at = draw_input(p, &mut find.replace, grid, field(y));

        if find.field == Some(Field::Replace) {
            cursor = at;
        }

        draw_toggles(
            p,
            grid,
            x + 1 + input_width,
            y,
            &[("AB", find.preserve_case)],
            right,
        );
    }

    cursor
}

/// Quick open and the command palette: the input, then the matching rows. Returns the cursor.
fn draw_picker(p: &Palette, picker: &mut Picker, grid: &mut Grid) -> Option<(u16, u16)> {
    let width = grid.width().saturating_sub(4).min(80);

    if width < 10 || grid.height() < 5 {
        return None;
    }

    let x = (grid.width() - width) / 2;

    let right = x + width;

    let mut y = 1;

    let row = |y| Rect {
        x,
        y,
        width,
        height: 1,
    };

    clear(grid, row(y), p.fg, p.widget_bg);

    let cursor = draw_input(
        p,
        &mut picker.input,
        grid,
        Rect {
            x: x + 1,
            width: width - 2,
            ..row(y)
        },
    );

    y += 1;

    if let Some(message) = picker.message() {
        clear(grid, row(y), p.sidebar_fg, p.widget_bg);

        put_str_clipped(
            grid,
            x + 2,
            y,
            &message,
            p.sidebar_fg,
            p.widget_bg,
            right - 1,
        );

        y += 1;
    }

    // Leave the status bar and a bottom border.
    let count = PICKER_ROWS.min(grid.height().saturating_sub(y + 2) as usize);

    let len = picker.len();

    if picker.selected < picker.top {
        picker.top = picker.selected;
    } else if count > 0 && picker.selected >= picker.top + count {
        picker.top = picker.selected + 1 - count;
    }

    picker.top = picker.top.min(len.saturating_sub(count));

    let top = picker.top;

    for (i, r) in picker.rows(top, count).into_iter().enumerate() {
        let bg = if top + i == picker.selected {
            p.list_active_bg
        } else {
            p.widget_bg
        };

        clear(grid, row(y), p.sidebar_fg, bg);

        let e = &r.entry;

        let mut cx = put_highlighted(
            p,
            grid,
            x + 2,
            y,
            &e.label,
            &r.highlights,
            p.row_fg(bg),
            bg,
            right - 1,
        );

        if !e.detail.is_empty() {
            cx = put_str_clipped(grid, cx, y, &format!(" {}", e.detail), p.dim, bg, right - 1);
        }

        let side = r.tag.map_or(e.keys.as_str(), |t| t);

        let side_width = text_width(side);

        if !side.is_empty() && cx + side_width + 2 < right {
            put_str_clipped(grid, right - 1 - side_width, y, side, p.dim, bg, right - 1);
        }

        y += 1;
    }

    clear(grid, row(y), p.sidebar_fg, p.widget_bg);

    cursor
}

/// The Search view in the side bar: inputs, summary and the results tree. Returns the cursor of
/// the input that has focus.
fn draw_search(p: &Palette, app: &mut App, grid: &mut Grid, rect: Rect) -> Option<(u16, u16)> {
    use search_view::Field as F;

    clear(grid, rect, p.sidebar_fg, p.sidebar_bg);

    for y in rect.y..rect.y + rect.height {
        grid.set(rect.x + rect.width, y, "│", 1, p.divider, p.bg);
    }

    let right = rect.x + rect.width;

    let bottom = rect.y + rect.height;

    put_str_clipped(grid, rect.x, rect.y, " SEARCH", p.dim, p.sidebar_bg, right);

    let focused = app.search_focused() && app.quick_input.is_none() && app.picker.is_none();

    let root = app.explorer.root.clone();

    let s = &mut app.search;

    let mut cursor = None;

    let mut y = rect.y + 1;

    let toggles_width = 9.min(rect.width / 2);

    let field = |y, toggles: u16| Rect {
        x: rect.x + 1,
        y,
        width: rect.width.saturating_sub(2 + toggles),
        height: 1,
    };

    // Each input row: (field, label above it, toggles after it).
    let mut rows = vec![(F::Query, None)];

    if s.replace_visible {
        rows.push((F::Replace, None));
    }

    rows.push((F::Include, Some("files to include")));

    rows.push((F::Exclude, Some("files to exclude")));

    for (f, label) in rows {
        if let Some(label) = label {
            if y >= bottom {
                break;
            }

            put_str_clipped(grid, rect.x + 1, y, label, p.dim, p.sidebar_bg, right);

            y += 1;
        }

        if y >= bottom {
            break;
        }

        let toggles: Vec<(&str, bool)> = match f {
            F::Query => vec![("Aa", s.match_case), ("ab", s.whole_word), (".*", s.regex)],
            F::Replace => vec![("AB", s.preserve_case)],
            _ => Vec::new(),
        };

        let width = if toggles.is_empty() { 0 } else { toggles_width };

        let editor = match f {
            F::Query => &mut s.query,
            F::Replace => &mut s.replace,
            F::Include => &mut s.include,
            _ => &mut s.exclude,
        };

        let at = draw_input(p, editor, grid, field(y, width));

        if s.field == f {
            cursor = at;
        }

        let x = rect.x + 1 + field(y, width).width;

        draw_toggles(p, grid, x, y, &toggles, right);

        y += 1;
    }

    if y < bottom {
        put_str_clipped(
            grid,
            rect.x + 1,
            y,
            &s.summary(),
            p.dim,
            p.sidebar_bg,
            right,
        );

        y += 1;
    }

    let height = bottom.saturating_sub(y) as usize;

    s.height = height;

    if s.cursor < s.top {
        s.top = s.cursor;
    } else if height > 0 && s.cursor >= s.top + height {
        s.top = s.cursor + 1 - height;
    }

    s.top = s.top.min(s.rows().len().saturating_sub(height.max(1)));

    for (i, row) in s.rows().iter().enumerate().skip(s.top).take(height) {
        let bg = match (i == s.cursor, focused && s.field == F::Results) {
            (true, true) => p.list_active_bg,
            (true, false) => p.list_inactive_bg,
            _ => p.sidebar_bg,
        };

        clear(
            grid,
            Rect {
                y,
                height: 1,
                ..rect
            },
            p.row_fg(bg),
            bg,
        );

        match *row {
            Row::File(f) => {
                let file = &s.results[f];

                let rel = root
                    .as_deref()
                    .and_then(|r| file.path.strip_prefix(r).ok())
                    .unwrap_or(&file.path);

                let name = rel
                    .file_name()
                    .map(|n| n.to_string_lossy())
                    .unwrap_or_default();

                let dir = rel
                    .parent()
                    .map(|d| d.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();

                let x = put_str_clipped(
                    grid,
                    rect.x,
                    y,
                    &format!(" ▾ {name}"),
                    p.row_fg(bg),
                    bg,
                    right,
                );

                let x = put_str_clipped(grid, x, y, &format!(" {dir}"), p.dim, bg, right);

                let count = format!(" {} ", file.count());

                let width = text_width(&count);

                if x + width < right {
                    put_str_clipped(
                        grid,
                        right - width,
                        y,
                        &count,
                        p.row_fg(bg),
                        p.list_inactive_bg,
                        right,
                    );
                }
            }
            Row::Match(f, l, m) => {
                let line = &s.results[f].lines[l];

                let (start, end) = line.ranges[m];

                // Keep the match in view: start a little before it, trimming indentation.
                let skip = line
                    .text
                    .chars()
                    .take_while(|c| c.is_whitespace())
                    .count()
                    .max(start.saturating_sub(12))
                    .min(start);

                let shown: String = line.text.chars().skip(skip).collect();

                let highlights: Vec<usize> = (start - skip..end - skip).collect();

                let x = put_str_clipped(grid, rect.x, y, "     ", p.row_fg(bg), bg, right);

                put_marked(p, grid, x, y, &shown, &highlights, bg, right);
            }
        }

        y += 1;
    }

    cursor
}

/// A search result's text with the match on `p.find_highlight`.
#[allow(clippy::too_many_arguments)]
fn put_marked(
    p: &Palette,
    grid: &mut Grid,
    x: u16,
    y: u16,
    s: &str,
    marked: &[usize],
    bg: Color,
    right: u16,
) {
    let (Some(&first), Some(&last)) = (marked.first(), marked.last()) else {
        put_str_clipped(grid, x, y, s, p.sidebar_fg, bg, right);

        return;
    };

    let before: String = s.chars().take(first).collect();

    let inside: String = s.chars().skip(first).take(last + 1 - first).collect();

    let after: String = s.chars().skip(last + 1).collect();

    let x = put_str_clipped(grid, x, y, &before, p.sidebar_fg, bg, right);

    let x = put_str_clipped(grid, x, y, &inside, p.sidebar_fg, p.find_highlight, right);

    put_str_clipped(grid, x, y, &after, p.sidebar_fg, bg, right);
}

/// Line numbers right-aligned, at least 3 digits wide, with one space on each side.
fn gutter_width(line_count: usize) -> usize {
    line_count.to_string().len().max(3) + 2
}

/// A one-line input in `rect`. Returns its cursor.
fn draw_input(p: &Palette, input: &mut Editor, grid: &mut Grid, rect: Rect) -> Option<(u16, u16)> {
    clear(grid, rect, p.fg, p.input_bg);

    input.view.width = rect.width as usize;

    input.view.height = 1;

    input.scroll_to_cursor();

    let look = Look {
        fg: p.input_fg,
        bg: p.input_bg,
        marks: &[],
        theme: None,
    };

    draw_text_colored(p, input, grid, rect, 0, &look)
}

/// Option toggles like "Aa", lit when on. Returns the column after them.
fn draw_toggles(
    p: &Palette,
    grid: &mut Grid,
    mut x: u16,
    y: u16,
    toggles: &[(&str, bool)],
    right: u16,
) -> u16 {
    for (label, on) in toggles {
        let (fg, bg) = if *on {
            (p.toggle_on_fg, p.toggle_on)
        } else {
            (p.dim, p.input_bg)
        };

        x = put_str_clipped(grid, x, y, " ", fg, p.input_bg, right);

        x = put_str_clipped(grid, x, y, label, fg, bg, right);
    }

    x
}

/// How text is drawn: its background and find matches, and for code editors (`theme` set)
/// syntax colours, the matching bracket and indent guides.
struct Look<'a> {
    fg: Color,
    bg: Color,
    marks: &'a [(usize, usize)],
    theme: Option<&'a Theme>,
}

/// Leading whitespace width in columns, or `None` for a blank line.
fn indent_of(rope: &Rope, line: usize, tab_size: usize) -> Option<usize> {
    let mut col = 0;

    for c in rope.line(line).chars() {
        match c {
            ' ' => col += 1,
            '\t' => col += tab_size - col % tab_size,
            '\n' | '\r' => return None,
            _ => return Some(col),
        }
    }

    None
}

/// Indent guide columns end for each visible row: guides are drawn at tab stops before it.
/// Blank lines take the smaller indent of the nearest non-blank lines around them.
fn guide_limits(rope: &Rope, lines: &[usize], tab_size: usize) -> Vec<usize> {
    // Look this far for a non-blank neighbour.
    const REACH: usize = 100;

    let last = rope.len_lines();

    let near = |line: usize, up: bool| {
        (1..=REACH)
            .map_while(|d| {
                if up {
                    line.checked_sub(d)
                } else {
                    Some(line + d).filter(|l| *l < last)
                }
            })
            .find_map(|l| indent_of(rope, l, tab_size))
            .unwrap_or(0)
    };

    lines
        .iter()
        .map(|&l| indent_of(rope, l, tab_size).unwrap_or_else(|| near(l, true).min(near(l, false))))
        .collect()
}

/// Draws the visible lines of `editor` into `area`, with a line-number gutter `gutter` wide
/// (none when 0). Returns the primary cursor's cell when it is in view.
fn draw_text_colored(
    p: &Palette,
    editor: &Editor,
    grid: &mut Grid,
    area: Rect,
    gutter: u16,
    look: &Look,
) -> Option<(u16, u16)> {
    let rope = editor.text();

    let view = editor.view;

    let ranges = editor.selection().ranges();

    let primary = editor.selection().primary();

    let cursor_line = rope.char_to_line(primary.head);

    let gutter = gutter as usize;

    let x0 = area.x as usize;

    let tab = editor.tab_size.max(1);

    let rows = view.height.min(area.height as usize);

    // Folded lines are skipped: rows are visible lines.
    let shown = editor.visible_lines(view.top, rows);

    let code = look.theme.is_some();

    let spans = if code { editor.syntax().spans() } else { &[] };

    let bracket = editor
        .syntax()
        .tree()
        .filter(|_| code)
        .and_then(|t| editor_core::syntax::matching_bracket(t, rope, primary.head));

    let limits = if code {
        guide_limits(rope, &shown, tab)
    } else {
        Vec::new()
    };

    // The guide of the block holding the cursor, and the visible lines that block spans.
    let active = indent_of(rope, cursor_line, tab)
        .filter(|i| *i > 0)
        .map(|i| (i - 1) / tab * tab);

    let cursor_row = shown.iter().position(|l| *l == cursor_line);

    let active_rows = active.zip(cursor_row).map(|(col, row)| {
        let inside = |r: usize| limits.get(r).is_some_and(|&g| g > col);

        let mut start = row;

        while start > 0 && inside(start - 1) {
            start -= 1;
        }

        let mut end = row;

        while inside(end + 1) {
            end += 1;
        }

        (col, start..=end)
    });

    for (row, &line) in shown.iter().enumerate() {
        let folded = code && editor.is_folded(line);

        let y = area.y + row as u16;

        if gutter > 0 {
            let number_fg = if line == cursor_line {
                p.line_number_active
            } else {
                p.line_number
            };

            put_str_clipped(
                grid,
                area.x,
                y,
                &format!(
                    "{:>w$}{}",
                    line + 1,
                    if folded { "›" } else { " " },
                    w = gutter.saturating_sub(1)
                ),
                number_fg,
                look.bg,
                area.x + gutter as u16,
            );
        }

        let line_start = rope.line_to_char(line);

        let next_line_start = line_start + rope.line(line).len_chars();

        // Ranges are sorted and disjoint, so their ends are sorted too.
        let first = ranges.partition_point(|r| r.end() < line_start);

        let last = ranges.partition_point(|r| r.start() <= next_line_start);

        let on_line = &ranges[first..last.max(first)];

        let marks = look.marks;

        let first_mark = marks.partition_point(|m| m.1 < line_start);

        let last_mark = marks.partition_point(|m| m.0 <= next_line_start);

        let marks_on_line = &marks[first_mark..last_mark.max(first_mark)];

        let first_span = spans.partition_point(|s| s.end <= line_start);

        let last_span = spans.partition_point(|s| s.start < next_line_start);

        let spans_on_line = &spans[first_span..last_span.max(first_span)];

        let plain = (look.fg, look.bg);

        let style = |pos: usize| {
            let selected = on_line.iter().any(|r| r.start() <= pos && pos < r.end());

            let secondary_cursor = on_line.iter().any(|r| r.head == pos && *r != primary);

            let mark = marks_on_line.iter().find(|m| m.0 <= pos && pos < m.1);

            let matched = bracket.is_some_and(|(a, b)| pos == a || pos == b);

            let bg = match mark {
                Some(m) if *m == (primary.start(), primary.end()) => p.find_match,
                _ if selected => p.selection,
                Some(_) => p.find_highlight,
                None if matched => p.bracket_match,
                None => look.bg,
            };

            let fg = spans_on_line
                .iter()
                .find(|s| s.start <= pos && pos < s.end)
                .and_then(|s| look.theme.and_then(|t| t.token(s.scope)))
                .map_or(look.fg, color);

            if secondary_cursor { (bg, fg) } else { (fg, bg) }
        };

        let guide_end = limits.get(row).copied().unwrap_or(0);

        let guide = |c: usize, bg: Color| {
            let lit = active_rows
                .as_ref()
                .is_some_and(|(col, rows)| *col == c && rows.contains(&row));

            let fg = if lit {
                p.indent_guide_active
            } else {
                p.indent_guide
            };

            (c < guide_end && c.is_multiple_of(tab) && bg == look.bg).then_some(fg)
        };

        let right = view.left + view.width;

        let mut col = 0;

        let mut pos = line_start;

        let mut leading = true;

        for g in text::line_string(rope, line).graphemes(true) {
            if col >= right {
                break;
            }

            let width = text::grapheme_width(g, col, editor.tab_size);

            leading &= g == " " || g == "\t";

            if col + width > view.left {
                let (fg, bg) = style(pos);

                if g == "\t" || g == " " || col < view.left || col + width > right {
                    // Whitespace, and wide graphemes cut by the view edge, are spaces, or guides
                    // in the indentation.
                    for c in col.max(view.left)..(col + width).min(right) {
                        let x = (x0 + gutter + c - view.left) as u16;

                        match guide(c, bg).filter(|_| leading) {
                            Some(guide_fg) => grid.set(x, y, "│", 1, guide_fg, bg),
                            None => grid.set(x, y, " ", 1, fg, bg),
                        }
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

            col += 1;
        }

        // A collapsed fold shows `⋯` after its header.
        if folded && col + 2 < right && col >= view.left {
            let x = (x0 + gutter + col + 1 - view.left) as u16;

            put_str_clipped(
                grid,
                x,
                y,
                "⋯",
                p.dim,
                look.bg,
                (x0 + gutter + right - view.left) as u16,
            );
        }

        // Blank lines continue the guides of the block they are in.
        if leading {
            for c in col.max(view.left)..guide_end.min(right) {
                if let Some(guide_fg) = guide(c, look.bg) {
                    grid.set(
                        (x0 + gutter + c - view.left) as u16,
                        y,
                        "│",
                        1,
                        guide_fg,
                        look.bg,
                    );
                }
            }
        }
    }

    let (line, col) = editor.cursor_position();

    let row = cursor_row?;

    let visible = line >= view.top && (view.left..view.left + view.width).contains(&col);

    visible.then(|| ((x0 + gutter + col - view.left) as u16, area.y + row as u16))
}

fn draw_status(p: &Palette, app: &App, grid: &mut Grid, y: u16) {
    let bg = if app.explorer.root.is_some() {
        p.status_bg
    } else {
        p.status_no_folder
    };

    for x in 0..grid.width() {
        grid.set(x, y, " ", 1, p.status_fg, bg);
    }

    let message = match (&app.notice, app.status.is_empty()) {
        (Some(notice), true) => notice.as_str(),
        _ => app.status.as_str(),
    };

    let left = format!(" {message}");

    let right = app.active_editor().map(status_items).unwrap_or_default();

    let left_end = put_str_clipped(grid, 0, y, &left, p.status_fg, bg, grid.width());

    let right_width = text_width(&right);

    if left_end + right_width < grid.width() {
        put_str_clipped(
            grid,
            grid.width() - right_width,
            y,
            &right,
            p.status_fg,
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

    fn dark() -> Palette {
        Palette::new(&Theme::default())
    }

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

        assert_eq!(rows[2], "   2 │   c␁   ");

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

        draw_text_colored(
            &dark(),
            editor(&mut app),
            &mut grid,
            area,
            5,
            &Look {
                fg: dark().fg,
                bg: dark().bg,
                marks: &[],
                theme: None,
            },
        );

        assert_eq!(grid.cell_mut(7, 0).map(|c| c.bg), Some(dark().fg));

        assert_eq!(grid.cell_mut(5, 0).map(|c| c.bg), Some(dark().bg));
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

    #[test]
    fn find_widget_shows_the_count_and_highlights_matches() {
        let mut app = app_with("ab ab ab");

        app.find_start(false);

        app.after_change();

        // The search runs in the background; apply its result here.
        for effect in app.take_effects() {
            if let crate::app::Effect::Job(job) = effect {
                app.handle(job.run(&|_| {}));
            }
        }

        let (rows, cursor) = screen_text(&mut app, 70, 6);

        assert!(rows[1].contains("1 of 3"), "{rows:?}");

        let mut grid = Grid::new(70, 6);

        paint(&mut app, &mut grid);

        // Gutter is 5 wide: the selected match, then another one.
        assert_eq!(grid.cell_mut(5, 1).map(|c| c.bg), Some(dark().find_match));

        assert_eq!(
            grid.cell_mut(8, 1).map(|c| c.bg),
            Some(dark().find_highlight)
        );

        assert_eq!(grid.cell_mut(7, 1).map(|c| c.bg), Some(dark().bg));

        // The cursor is in the find input, on the widget's row.
        assert_eq!(cursor.map(|c| c.1), Some(1));
    }

    #[test]
    fn command_palette_lists_titles_and_keys() {
        let mut app = app_with("x");

        app.open_picker(">");

        app.palette = vec![crate::picker::Entry::command(
            "editor.action.selectAll",
            "Select All",
            "Ctrl+A".into(),
        )];

        app.open_picker(">");

        let (rows, cursor) = screen_text(&mut app, 60, 8);

        assert!(rows[1].contains('>'), "{rows:?}");

        assert!(rows[2].contains("Select All"), "{rows:?}");

        assert!(rows[2].trim_end().ends_with("Ctrl+A"), "{rows:?}");

        assert_eq!(cursor.map(|c| c.1), Some(1));
    }

    /// Runs the background jobs inline.
    fn settle(app: &mut App) {
        loop {
            let effects = app.take_effects();

            if effects.is_empty() {
                return;
            }

            for effect in effects {
                if let crate::app::Effect::Job(job) = effect {
                    let streamed = std::sync::Mutex::new(Vec::new());

                    let last = job.run(&|m| {
                        if let Ok(mut v) = streamed.lock() {
                            v.push(m);
                        }
                    });

                    for m in streamed.into_inner().unwrap_or_default() {
                        app.handle(m);
                    }

                    app.handle(last);
                }
            }
        }
    }

    #[test]
    fn code_is_coloured_by_the_theme_and_folds_show() {
        let mut app = App::with_buffer(
            PathBuf::from("a.rs"),
            Buffer::from_text("fn main() {\n    let s = 1;\n}\n"),
        );

        settle(&mut app);

        let mut grid = Grid::new(40, 8);

        paint(&mut app, &mut grid);

        let fg = |grid: &mut Grid, x: u16, y: u16| grid.cell_mut(x, y).map(|c| c.fg);

        let bg = |grid: &mut Grid, x: u16, y: u16| grid.cell_mut(x, y).map(|c| c.bg);

        // Row 1 is the first text row; the gutter is 5 wide. Dark+ keyword blue, function
        // yellow, first-level bracket gold.
        assert_eq!(fg(&mut grid, 5, 1), Some(rgb(0x56, 0x9c, 0xd6)));

        assert_eq!(fg(&mut grid, 8, 1), Some(rgb(0xdc, 0xdc, 0xaa)));

        assert_eq!(fg(&mut grid, 15, 1), Some(rgb(0xff, 0xd7, 0x00)));

        // The cursor is before `fn`, not on a bracket: nothing is matched.
        assert_ne!(bg(&mut grid, 15, 1), Some(dark().bracket_match));

        app.active_editor_mut().unwrap().fold();

        let (rows, _) = screen_text(&mut app, 40, 8);

        assert!(rows[1].starts_with("   1›fn main() { ⋯"), "{rows:?}");

        assert!(rows[2].starts_with("   3 }"), "{rows:?}");

        app.theme = Theme::builtin("Light+").unwrap();

        paint(&mut app, &mut grid);

        assert_eq!(bg(&mut grid, 30, 3), Some(rgb(0xff, 0xff, 0xff)));

        assert_eq!(fg(&mut grid, 5, 1), Some(rgb(0x00, 0x00, 0xff)));
    }
}
