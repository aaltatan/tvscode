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
    /// The scrollbar: the visible part, find matches and cursors.
    slider: Color,
    ruler_find: Color,
    cursor: Color,
    /// Diagnostics by severity: error, warning, information.
    problem: [Color; 3],
    suggest_bg: Color,
    suggest_selected: Color,
    suggest_highlight: Color,
    hover_bg: Color,
}

impl Palette {
    /// A diagnostic severity's colour; hints have none.
    fn severity(&self, severity: u8) -> Option<Color> {
        self.problem
            .get(usize::from(severity).checked_sub(1)?)
            .copied()
    }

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
            slider: c("scrollbarSlider.background"),
            ruler_find: c("editorOverviewRuler.findMatchForeground"),
            cursor: c("editorCursor.foreground"),
            problem: [
                c("editorError.foreground"),
                c("editorWarning.foreground"),
                c("editorInfo.foreground"),
            ],
            suggest_bg: c("editorSuggestWidget.background"),
            suggest_selected: c("editorSuggestWidget.selectedBackground"),
            suggest_highlight: c("editorSuggestWidget.highlightForeground"),
            hover_bg: c("editorHoverWidget.background"),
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

    app.hits.explorer = None;

    if sidebar > 0 {
        let rect = Rect {
            x: 0,
            y: 0,
            width: sidebar,
            height: main_height,
        };

        if app.side_view == SideView::Search {
            search_cursor = draw_search(p, app, grid, rect);
        } else if matches!(app.side_view, SideView::Problems | SideView::References) {
            draw_list(p, app, grid, rect);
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

    app.hits.area = area;

    app.hits.groups.clear();

    app.hits.caret = None;

    let mut cursor = draw_groups(p, app, grid, area);

    draw_status(p, app, grid, height - 1);

    if app.focus == Focus::Editor {
        draw_assist(p, app, grid);
    }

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

        let tabs = draw_tabs(p, app, group, grid, rect, active);

        let text_area = Rect {
            y: rect.y + 1,
            height: rect.height.saturating_sub(1),
            ..rect
        };

        let tab = group.active_tab().cloned();

        app.hits.groups.push(crate::mouse::GroupHit {
            id,
            rect,
            tabs,
            text: text_area,
            gutter: 0,
            scrollbar: None,
        });

        let Some(tab) = tab else {
            continue;
        };

        let Some(doc) = app.docs.get_mut(&tab.doc) else {
            continue;
        };

        let editor = &mut doc.editor;

        editor.activate_view(tab.view);

        let settings = app.settings.editor(editor.language().id);

        let gutter = if settings.line_numbers {
            (gutter_width(editor.text().len_lines()) as u16).min(text_area.width)
        } else {
            0
        };

        // The scrollbar takes the last column.
        let scrollbar = (settings.scrollbar && text_area.width > gutter + 2)
            .then(|| text_area.x + text_area.width - 1);

        editor.view.width = (text_area.width - gutter - u16::from(scrollbar.is_some())) as usize;

        editor.view.height = text_area.height as usize;

        if let Some(hit) = app.hits.groups.last_mut() {
            hit.gutter = gutter;

            hit.scrollbar = scrollbar;
        }

        editor.set_wrap(crate::config::wrap_column(
            &settings,
            doc.wrap_toggled,
            editor.view.width,
        ));

        // Only after the selection or text changed: scrolling moves the view on its own.
        if active && editor.take_reveal() {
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

        if let Some(x) = scrollbar {
            draw_scrollbar(p, editor, grid, x, text_area, marks);
        }

        if !active {
            continue;
        }

        cursor = at;

        app.hits.caret = at.map(|c| (c, text_area));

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

/// A one-column scrollbar like VS Code's overview ruler: the visible lines as a slider, with marks
/// for find matches and cursors. Each cell stands for a run of lines; marks are found by binary
/// search, so the cost is per cell, not per match.
fn draw_scrollbar(
    p: &Palette,
    editor: &Editor,
    grid: &mut Grid,
    x: u16,
    area: Rect,
    marks: &[(usize, usize)],
) {
    let rope = editor.text();

    let lines = rope.len_lines();

    let height = area.height as usize;

    if height == 0 {
        return;
    }

    let view = editor.view_rows();

    let (first, last) = (
        view.first().map_or(0, |r| r.line),
        view.last().map_or(0, |r| r.line),
    );

    // Cell `i` covers lines `start(i)..start(i + 1)`, at least one.
    let start = |i: usize| i * lines / height;

    let ranges = editor.selection().ranges();

    let problems = editor.markers();

    for i in 0..height {
        let (a, b) = (start(i), start(i + 1).max(start(i) + 1).min(lines));

        let (from, to) = (
            rope.line_to_char(a.min(lines)),
            rope.line_to_char(b.min(lines)),
        );

        let has_cursor = ranges
            .get(ranges.partition_point(|r| r.head < from))
            .is_some_and(|r| r.head < to || (b == lines && r.head == to));

        let has_match = marks
            .get(marks.partition_point(|m| m.0 < from))
            .is_some_and(|m| m.0 < to);

        let in_view = a <= last && first < b.max(a + 1);

        let bg = if in_view { p.slider } else { p.bg };

        // Errors and warnings starting in these lines; markers are sorted by start.
        let problem = problems[problems.partition_point(|m| m.start < from)..]
            .iter()
            .take_while(|m| m.start < to)
            .filter(|m| m.severity <= 2)
            .map(|m| m.severity)
            .min()
            .and_then(|s| p.severity(s));

        let (symbol, fg) = if has_cursor {
            ("━", p.cursor)
        } else if let Some(color) = problem {
            ("━", color)
        } else if has_match {
            ("━", p.ruler_find)
        } else {
            (" ", p.fg)
        };

        grid.set(x, area.y + i as u16, symbol, 1, fg, bg);
    }
}

/// The tab bar: name, a dot when dirty, a flag when pinned. The active tab stays in view.
/// Returns where each tab was drawn: first and last column (exclusive) and its index.
fn draw_tabs(
    p: &Palette,
    app: &App,
    group: &Group,
    grid: &mut Grid,
    rect: Rect,
    active_group: bool,
) -> Vec<(u16, u16, usize)> {
    let mut spans = Vec::new();

    if rect.height == 0 {
        return spans;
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

        let start = x;

        x = put_str_clipped(grid, x, rect.y, label, fg, bg, rect.x + rect.width);

        spans.push((start, x, i));

        if x >= rect.x + rect.width {
            break;
        }

        // One column between tabs, like VS Code's tab border.
        x += 1;
    }

    spans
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

    let rows = Rect {
        y: rows_y,
        height: height as u16,
        ..rect
    };

    app.hits.explorer = Some((rows, app.explorer.top));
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

/// The Problems or References view: locations grouped by file.
fn draw_list(p: &Palette, app: &mut App, grid: &mut Grid, rect: Rect) {
    use crate::locations::Row as L;

    clear(grid, rect, p.sidebar_fg, p.sidebar_bg);

    for y in rect.y..rect.y + rect.height {
        grid.set(rect.x + rect.width, y, "│", 1, p.divider, p.bg);
    }

    let right = rect.x + rect.width;

    let bottom = rect.y + rect.height;

    let problems = app.side_view == SideView::Problems;

    let title = if problems { " PROBLEMS" } else { " REFERENCES" };

    put_str_clipped(grid, rect.x, rect.y, title, p.dim, p.sidebar_bg, right);

    let mut y = rect.y + 1;

    let rows = app.list_rows();

    let summary = if problems {
        let (errors, warnings) = app.problem_counts();

        if rows.is_empty() {
            "No problems have been detected in the workspace.".to_string()
        } else {
            format!("{errors} errors, {warnings} warnings")
        }
    } else if app.references.items.is_empty() {
        "No results.".to_string()
    } else {
        app.references.title.clone()
    };

    if y < bottom {
        put_str_clipped(grid, rect.x + 1, y, &summary, p.dim, p.sidebar_bg, right);

        y += 1;
    }

    let focused = app.list_focused() && app.quick_input.is_none() && app.picker.is_none();

    let root = app.explorer.root.clone();

    let height = bottom.saturating_sub(y) as usize;

    let view = app.list_view_mut();

    view.height = height;

    view.cursor = view.cursor.min(rows.len().saturating_sub(1));

    if view.cursor < view.top {
        view.top = view.cursor;
    } else if height > 0 && view.cursor >= view.top + height {
        view.top = view.cursor + 1 - height;
    }

    let (cursor, top) = (view.cursor, view.top);

    for (i, row) in rows.iter().enumerate().skip(top).take(height) {
        let bg = match (i == cursor, focused) {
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

        match row {
            L::File { path, count } => {
                let (name, dir) = crate::locations::file_label(path, root.as_deref());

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

                let count = format!(" {count} ");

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
            L::Item {
                label,
                highlight,
                detail,
                severity,
                ..
            } => {
                let mut x = put_str_clipped(grid, rect.x, y, "   ", p.row_fg(bg), bg, right);

                if let Some(s) = severity {
                    let (icon, color) = match s {
                        1 => ("⊗", p.problem[0]),
                        2 => ("⚠", p.problem[1]),
                        _ => ("ⓘ", p.problem[2]),
                    };

                    x = put_str_clipped(grid, x, y, icon, color, bg, right);

                    x = put_str_clipped(grid, x, y, " ", p.row_fg(bg), bg, right);
                }

                let marked: Vec<usize> = highlight.map_or(Vec::new(), |(a, b)| (a..b).collect());

                put_marked(p, grid, x, y, label, &marked, bg, right);

                let x = x + text_width(label);

                if !detail.is_empty() {
                    put_str_clipped(grid, x, y, &format!("  {detail}"), p.dim, bg, right);
                }
            }
        }

        y += 1;
    }
}

/// Splits text into lines no wider than `width` cells.
fn wrap_lines(lines: &[String], width: usize) -> Vec<String> {
    let mut out = Vec::new();

    for line in lines {
        let mut current = String::new();

        let mut used = 0;

        for g in line.graphemes(true) {
            let w = text::grapheme_width(g, used, 4);

            if used + w > width && !current.is_empty() {
                out.push(std::mem::take(&mut current));

                used = 0;
            }

            if g == "\t" {
                current.push_str(&" ".repeat(w));
            } else {
                current.push_str(g);
            }

            used += w;
        }

        out.push(current);
    }

    out
}

/// A box of lines next to the caret: above it when it fits there and `above`, else below.
/// Returns its top row.
#[allow(clippy::too_many_arguments)]
fn draw_box(
    grid: &mut Grid,
    lines: &[(String, Color)],
    caret: (u16, u16),
    area: Rect,
    above: bool,
    x: u16,
    bg: Color,
    width: u16,
) -> u16 {
    let h = lines.len() as u16;

    let fits_above = caret.1 >= area.y + h;

    let fits_below = caret.1 + 1 + h <= area.y + area.height;

    let y = if (above && fits_above) || !fits_below && fits_above {
        caret.1 - h
    } else {
        caret.1 + 1
    };

    let x = x
        .min((area.x + area.width).saturating_sub(width))
        .max(area.x);

    for (i, (line, fg)) in lines.iter().enumerate() {
        let row = y + i as u16;

        clear(
            grid,
            Rect {
                x,
                y: row,
                width,
                height: 1,
            },
            *fg,
            bg,
        );

        put_str_clipped(grid, x + 1, row, line, *fg, bg, x + width - 1);
    }

    y
}

/// Signature help and hover above the caret, the suggest widget below it.
fn draw_assist(p: &Palette, app: &App, grid: &mut Grid) {
    let Some((caret, area)) = app.hits.caret else {
        return;
    };

    let Some(doc) = app.active_doc() else {
        return;
    };

    let Some(editor) = app.docs.get(&doc).map(|d| &d.editor) else {
        return;
    };

    let max_width = area.width.min(80);

    if max_width < 10 {
        return;
    }

    if let Some(s) = app.assist.signature.as_ref().filter(|s| s.doc == doc) {
        let (label, active, documentation) = s.shown();

        let count = s.signatures.len();

        let mut lines = vec![label.clone()];

        if !documentation.is_empty() {
            lines.push(documentation);
        }

        let wrapped = wrap_lines(&lines, max_width as usize - 2);

        let width = wrapped.iter().map(|l| text_width(l)).max().unwrap_or(0) + 2;

        let width = width.min(max_width);

        let rows: Vec<(String, Color)> = wrapped
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let l = if i == 0 && count > 1 {
                    format!("{l}  {}/{count}", s.active + 1)
                } else {
                    l.clone()
                };

                (l, p.fg)
            })
            .collect();

        let top = draw_box(grid, &rows, caret, area, true, caret.0, p.hover_bg, width);

        // The active parameter stands out, when it is on the first row.
        if let Some((a, b)) = active {
            let x = caret
                .0
                .min((area.x + area.width).saturating_sub(width))
                .max(area.x)
                + 1;

            let first = &wrapped[0];

            let before: String = first.chars().take(a).collect();

            let inside: String = first.chars().skip(a).take(b.saturating_sub(a)).collect();

            put_str_clipped(
                grid,
                x + text_width(&before),
                top,
                &inside,
                p.suggest_highlight,
                p.hover_bg,
                x + width - 2,
            );
        }
    }

    if let Some(popup) = app.assist.popup.as_ref().filter(|h| h.doc == doc) {
        let wrapped = wrap_lines(&popup.lines, max_width as usize - 2);

        let wrapped = &wrapped[..wrapped.len().min(15)];

        let width = wrapped.iter().map(|l| text_width(l)).max().unwrap_or(0) + 2;

        let first = popup.severity.and_then(|s| p.severity(s)).unwrap_or(p.fg);

        let rows: Vec<(String, Color)> = wrapped
            .iter()
            .enumerate()
            .map(|(i, l)| (l.clone(), if i == 0 { first } else { p.fg }))
            .collect();

        draw_box(
            grid,
            &rows,
            caret,
            area,
            true,
            caret.0,
            p.hover_bg,
            width.min(max_width),
        );
    }

    if let Some(s) = app.assist.suggest.as_ref().filter(|s| s.doc == doc) {
        let n = s.shown.len().min(crate::assist::SUGGEST_ROWS);

        if n == 0 {
            return;
        }

        // Keep the selection in view.
        let top = if s.selected < s.top {
            s.selected
        } else if s.selected >= s.top + n {
            s.selected + 1 - n
        } else {
            s.top
        };

        let items: Vec<&crate::assist::Item> = s.shown[top..(top + n).min(s.shown.len())]
            .iter()
            .filter_map(|&i| s.items.get(i))
            .collect();

        let label_width = items
            .iter()
            .map(|i| text_width(&i.label))
            .max()
            .unwrap_or(0);

        let detail_width = items
            .iter()
            .map(|i| text_width(&i.detail))
            .max()
            .unwrap_or(0);

        let width = (label_width + detail_width.min(30) + 6).clamp(20, max_width.min(60));

        // Lined up with the word being completed.
        let head = editor.selection().primary().head;

        let typed: String = editor
            .text()
            .slice(s.start.min(head)..head)
            .chars()
            .collect();

        let x = caret.0.saturating_sub(text_width(&typed) + 3);

        let rows: Vec<(String, Color)> = items.iter().map(|_| (String::new(), p.fg)).collect();

        let y = draw_box(grid, &rows, caret, area, false, x, p.suggest_bg, width);

        let x = x
            .min((area.x + area.width).saturating_sub(width))
            .max(area.x);

        let right = x + width;

        for (row, item) in items.iter().enumerate() {
            let y = y + row as u16;

            let selected = top + row == s.selected;

            let bg = if selected {
                p.suggest_selected
            } else {
                p.suggest_bg
            };

            let fg = if selected { p.list_active_fg } else { p.fg };

            clear(
                grid,
                Rect {
                    x,
                    y,
                    width,
                    height: 1,
                },
                fg,
                bg,
            );

            let kind = crate::assist::kind_letter(item.kind);

            put_str_clipped(grid, x + 1, y, kind, p.suggest_highlight, bg, right);

            let label_x = x + 4;

            // The typed chars stand out in the label.
            let lower = typed.to_lowercase();

            let mut wanted = lower.chars().peekable();

            let mut cx = label_x;

            for g in item.label.graphemes(true) {
                let hit = wanted
                    .peek()
                    .is_some_and(|w| g.to_lowercase().starts_with(*w));

                if hit {
                    wanted.next();
                }

                cx = put_str_clipped(
                    grid,
                    cx,
                    y,
                    g,
                    if hit { p.suggest_highlight } else { fg },
                    bg,
                    right - 1,
                );
            }

            let detail_room = right.saturating_sub(cx + 3);

            if detail_room > 3 && !item.detail.is_empty() {
                let detail: String = item.detail.chars().take(detail_room as usize).collect();

                let dx = right - 1 - text_width(&detail).min(detail_room);

                put_str_clipped(grid, dx, y, &detail, p.dim, bg, right - 1);
            }
        }
    }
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

    let height = view.height.min(area.height as usize);

    // Folded lines are skipped; with word wrap a line takes several rows.
    let rows = editor.view_rows();

    let rows = &rows[..rows.len().min(height)];

    let wrapped = editor.wrap().is_some();

    let shown: Vec<usize> = rows.iter().map(|r| r.line).collect();

    let code = look.theme.is_some();

    let spans = if code { editor.syntax().spans() } else { &[] };

    // Diagnostics on the visible lines. An empty one marks the char it starts at.
    let view_start = shown.first().map_or(0, |&l| rope.line_to_char(l));

    let view_end = shown
        .last()
        .map_or(0, |&l| rope.line_to_char((l + 1).min(rope.len_lines())));

    // shortcut: scans the diagnostics before the view; index them if files with many thousands
    // of diagnostics show it.
    let problems: Vec<(usize, usize, u8)> = if code {
        editor
            .markers()
            .iter()
            .take_while(|m| m.start < view_end)
            .filter(|m| m.severity <= 3 && m.end.max(m.start + 1) > view_start)
            .map(|m| (m.start, m.end.max(m.start + 1), m.severity))
            .collect()
    } else {
        Vec::new()
    };

    let problem_at = |pos: usize| {
        problems
            .iter()
            .filter(|m| m.0 <= pos && pos < m.1)
            .map(|m| m.2)
            .min()
            .and_then(|s| p.severity(s))
    };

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

    let at_cursor = editor.row_of(primary.head);

    let cursor_row = rows
        .iter()
        .position(|r| (r.line, r.index) == (at_cursor.line, at_cursor.index));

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

    for (row, r) in rows.iter().enumerate() {
        let line = r.line;

        let first_row = r.index == 0;

        let folded = code && first_row && editor.is_folded(line);

        let y = area.y + row as u16;

        // A wrapped line's number is on its first row only.
        if gutter > 0 && first_row {
            let line_start = rope.line_to_char(line);

            let line_end = text::line_end(rope, line);

            // Lines with an error or warning have their number in its colour.
            let worst = problems
                .iter()
                .filter(|m| m.2 <= 2 && m.0 <= line_end && line_start < m.1)
                .map(|m| m.2)
                .min();

            let number_fg = match worst.and_then(|s| p.severity(s)) {
                Some(c) => c,
                None if line == cursor_line => p.line_number_active,
                None => p.line_number,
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

        // Ranges, marks and spans are sorted, so each cell looks them up by binary search: a long
        // line with many of them costs no more per cell.
        let style = |pos: usize| {
            let near = &on_line[on_line.partition_point(|r| r.end() < pos)..];

            let near = &near[..near.partition_point(|r| r.start() <= pos)];

            let selected = near.iter().any(|r| r.start() <= pos && pos < r.end());

            let secondary_cursor = near.iter().any(|r| r.head == pos && *r != primary);

            let mark = marks_on_line
                .get(marks_on_line.partition_point(|m| m.1 <= pos))
                .filter(|m| m.0 <= pos);

            let matched = bracket.is_some_and(|(a, b)| pos == a || pos == b);

            let bg = match mark {
                Some(m) if *m == (primary.start(), primary.end()) => p.find_match,
                _ if selected => p.selection,
                Some(_) => p.find_highlight,
                None if matched => p.bracket_match,
                None => look.bg,
            };

            let fg = spans_on_line
                .get(spans_on_line.partition_point(|s| s.end <= pos))
                .filter(|s| s.start <= pos)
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

        let content = text::line_content(rope, line);

        // A wrapped row shows its own text after its indentation. Otherwise start at the first
        // grapheme that reaches the view, and take only what fits: a long line costs what is shown.
        let (left, indent, skip, mut col, shown_chars) = if wrapped {
            (
                r.start_col,
                r.indent,
                r.start - line_start,
                r.start_col,
                r.end - line_start,
            )
        } else {
            let (skip, col) = editor.grapheme_at_col(line, view.left);

            // shortcut: a grapheme takes at least one cell, so this many chars fill the view
            // unless the text is mostly combining marks; such a line ends early on screen.
            let end = (skip + view.width * 4 + 16).min(content.len_chars());

            (view.left, 0, skip, col, end)
        };

        // Spaces may hang past a wrapped row's edge; they are not drawn.
        let right = left + view.width.saturating_sub(indent);

        // Screen x of visual column `c`.
        let x_of = |c: usize| (x0 + gutter + indent + c - left) as u16;

        let mut pos = line_start + skip;

        let mut leading = first_row && content.chars().take(skip).all(|c| c == ' ' || c == '\t');

        let window: std::borrow::Cow<str> = content.slice(skip..shown_chars).into();

        for g in window.graphemes(true) {
            if col >= right {
                break;
            }

            let width = text::grapheme_width(g, col, editor.tab_size);

            leading &= g == " " || g == "\t";

            if col + width > left {
                let (fg, bg) = style(pos);

                let underline = problem_at(pos);

                if g == "\t" || g == " " || col < left || col + width > right {
                    // Whitespace, and wide graphemes cut by the view edge, are spaces, or guides
                    // in the indentation.
                    for c in col.max(left)..(col + width).min(right) {
                        let x = x_of(c);

                        match guide(c, bg).filter(|_| leading) {
                            Some(guide_fg) => grid.set(x, y, "│", 1, guide_fg, bg),
                            None => grid.set(x, y, " ", 1, fg, bg),
                        }

                        if let Some(color) = underline {
                            grid.underline(x, y, color);
                        }
                    }
                } else {
                    let mut buf = [0; 4];

                    grid.set(x_of(col), y, displayed(g, &mut buf), width, fg, bg);

                    if let Some(color) = underline {
                        grid.underline(x_of(col), y, color);
                    }
                }
            }

            col += width;

            pos += g.chars().count();
        }

        // A selected line break or a secondary cursor at the line end shows as one cell.
        if r.last && (left..right).contains(&col) && style(pos) != plain {
            let (fg, bg) = style(pos);

            grid.set(x_of(col), y, " ", 1, fg, bg);

            col += 1;
        }

        // A collapsed fold shows `⋯` after its header.
        if r.last && code && editor.is_folded(line) && col + 2 < right && col >= left {
            let x = x_of(col + 1);

            put_str_clipped(grid, x, y, "⋯", p.dim, look.bg, x_of(right));
        }

        // Blank lines continue the guides of the block they are in.
        if leading {
            for c in col.max(left)..guide_end.min(right) {
                if let Some(guide_fg) = guide(c, look.bg) {
                    grid.set(x_of(c), y, "│", 1, guide_fg, look.bg);
                }
            }
        }
    }

    let row = cursor_row?;

    let col = editor.visual_col(primary.head);

    let x = if wrapped {
        // A cursor on spaces hanging past the edge stays on the last cell.
        editor
            .cell_in_row(&at_cursor, primary.head)
            .min(view.width.saturating_sub(1))
    } else if (view.left..view.left + view.width).contains(&col) {
        col - view.left
    } else {
        return None;
    };

    Some(((x0 + gutter + x) as u16, area.y + row as u16))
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

    let progress = app.lsp_progress();

    let message = match (&app.notice, app.status.is_empty(), &progress) {
        (_, true, Some(progress)) => progress.as_str(),
        (Some(notice), true, _) => notice.as_str(),
        _ => app.status.as_str(),
    };

    // Problem counts, as VS Code shows them, once a language server runs.
    let counts = if app.lsp.servers.is_empty() && app.lsp.diagnostics.is_empty() {
        String::new()
    } else {
        let (errors, warnings) = app.problem_counts();

        format!(" ⊗ {errors} ⚠ {warnings} ")
    };

    let left = format!("{counts} {message}");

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

    /// An app showing `text`, without the scrollbar unless a test turns it on.
    fn app_with(text: &str) -> App {
        let mut app = App::with_buffer(PathBuf::from("test.txt"), Buffer::from_text(text));

        app.settings = editor_core::settings::Settings::parse(
            r#"{ "editor.scrollbar": { "vertical": "hidden" } }"#,
        )
        .unwrap();

        app
    }

    #[test]
    fn word_wrap_draws_rows_with_one_line_number() {
        let mut app = app_with(
            "  one two three four
x",
        );

        app.settings = editor_core::settings::Settings::parse(
            r#"{ "editor.wordWrap": "on", "editor.scrollbar": { "vertical": "hidden" } }"#,
        )
        .unwrap();

        editor(&mut app).cursor_end(false);

        let (rows, cursor) = screen_text(&mut app, 15, 6);

        assert_eq!(
            &rows[1..5],
            [
                "   1 │ one two ",
                "       three   ",
                "       four    ",
                "   2 x         "
            ]
        );

        assert_eq!(cursor, Some((11, 3)));
    }

    #[test]
    fn scrollbar_shows_the_view_find_matches_and_cursors() {
        let text: String = (0..40)
            .map(|i| {
                if i == 30 {
                    "match
"
                    .to_string()
                } else {
                    format!(
                        "{i}
"
                    )
                }
            })
            .collect();

        let mut app = App::with_buffer(PathBuf::from("test.txt"), Buffer::from_text(&text));

        let (rows, _) = screen_text(&mut app, 12, 12);

        // No find yet: the slider covers the top quarter, the cursor is marked at the top.
        let bar: Vec<String> = rows[1..11]
            .iter()
            .map(|r| r.chars().last().unwrap().to_string())
            .collect();

        assert_eq!(bar[0], "━");

        assert!(bar[1..].iter().all(|c| c == " "), "{bar:?}");

        let grid_bg = |app: &mut App, y: u16| {
            let mut grid = Grid::new(12, 12);

            paint(app, &mut grid);

            grid.cell_mut(11, y).map(|c| c.bg)
        };

        let slider = dark().slider;

        assert_eq!(grid_bg(&mut app, 1), Some(slider));

        assert_ne!(grid_bg(&mut app, 8), Some(slider));

        // A find match on line 31 is marked three quarters down.
        let d = crate::app::Dispatcher::with_defaults();

        d.run(&mut app, "actions.find", None);

        d.run(
            &mut app,
            "type",
            Some(&serde_json::json!({ "text": "match" })),
        );

        for _ in 0..3 {
            for effect in app.take_effects() {
                if let crate::app::Effect::Job(job) = effect {
                    let msg = job.run(&|_| {});

                    app.handle(msg);
                }
            }
        }

        let (rows, _) = screen_text(&mut app, 12, 12);

        let marked: Vec<usize> = (1..11).filter(|&y| rows[y].ends_with('━')).collect();

        // Find selected the match, so the cursor moved there too.
        assert_eq!(marked, [8]);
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
