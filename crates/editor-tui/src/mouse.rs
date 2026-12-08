//! Mouse input. Drawing records where things are; a click or drag in an editor's text runs VS
//! Code's internal mouse commands (`_moveTo`, `_wordSelect`, `_createCursor`, ...), the wheel
//! scrolls what is under it, and tabs, explorer rows and the dividers between split editors
//! respond like VS Code's own widgets.

use std::time::{Duration, Instant};

use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use serde_json::json;

use crate::app::{App, Dispatcher, Focus};
use crate::layout::{GroupId, Rect};

/// Clicks this close together on one cell count as a double or triple click.
const MULTI_CLICK: Duration = Duration::from_millis(500);

/// Rows or list items one wheel step scrolls.
const WHEEL: isize = 3;

/// Where things were drawn in the last frame.
#[derive(Clone, Debug, Default)]
pub struct HitMap {
    /// The explorer's first row on screen and the list row it shows.
    pub explorer: Option<(Rect, usize)>,
    pub groups: Vec<GroupHit>,
    /// The editor area, for split sizes.
    pub area: Rect,
    /// The active editor's cursor cell and text area, where popups are drawn.
    pub caret: Option<((u16, u16), Rect)>,
}

#[derive(Clone, Debug)]
pub struct GroupHit {
    pub id: GroupId,
    pub rect: Rect,
    /// Tabs on the tab bar: first and last column (exclusive) and the tab's index.
    pub tabs: Vec<(u16, u16, usize)>,
    /// The text, after a line-number gutter `gutter` wide.
    pub text: Rect,
    pub gutter: u16,
    /// The scrollbar's column, when shown.
    pub scrollbar: Option<u16>,
}

/// What a press started, which a drag continues.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    /// Selecting in a group's text: by chars, words or lines.
    Text(GroupId, &'static str),
    /// Moving the divider after a group: (group, horizontal, last position).
    Divider(GroupId, bool, u16),
    /// Dragging a group's scrollbar.
    Scrollbar(GroupId),
}

#[derive(Clone, Debug, Default)]
pub struct MouseState {
    last_click: Option<(Instant, u16, u16, u8)>,
    drag: Option<Drag>,
}

enum Hit {
    /// Text cell `(x, y)` from the text's top left; `gutter` for the line numbers.
    Text {
        group: GroupId,
        x: u16,
        y: u16,
        gutter: bool,
    },
    Tab(GroupId, usize),
    /// A group's scrollbar, at a row of its text.
    Scrollbar(GroupId, u16),
    /// The empty part of a tab bar, or the column after a group: the divider to drag.
    Divider(GroupId, bool),
    Explorer(usize),
    Nothing,
}

impl App {
    fn hit(&self, x: u16, y: u16) -> Hit {
        let inside = |r: &Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;

        if let Some((rows, top)) = self.hits.explorer
            && inside(&rows)
        {
            return Hit::Explorer(top + (y - rows.y) as usize);
        }

        for g in &self.hits.groups {
            // The column after a group that ends before the area's edge is its divider.
            let r = g.rect;

            if x == r.x + r.width && y >= r.y && y < r.y + r.height {
                return Hit::Divider(g.id, true);
            }

            if !inside(&r) {
                continue;
            }

            if y == r.y {
                return match g.tabs.iter().find(|(a, b, _)| (*a..*b).contains(&x)) {
                    Some(&(_, _, index)) => Hit::Tab(g.id, index),
                    // A tab bar below another group moves the border between them.
                    None if r.y > self.hits.area.y => self
                        .hits
                        .groups
                        .iter()
                        .find(|above| {
                            above.rect.y + above.rect.height == r.y
                                && above.rect.x <= x
                                && x < above.rect.x + above.rect.width
                        })
                        .map_or(Hit::Nothing, |above| Hit::Divider(above.id, false)),
                    None => Hit::Nothing,
                };
            }

            if g.scrollbar == Some(x) && y >= g.text.y {
                return Hit::Scrollbar(g.id, y - g.text.y);
            }

            if y >= g.text.y {
                let gutter = x < g.text.x + g.gutter;

                return Hit::Text {
                    group: g.id,
                    x: x.saturating_sub(g.text.x + g.gutter),
                    y: y.saturating_sub(g.text.y),
                    gutter,
                };
            }
        }

        Hit::Nothing
    }

    /// The position a text cell of `group` shows, as VS Code's 1-based `{lineNumber, column}`.
    /// Cells past the text's edges land on its first or last row.
    fn text_position(&mut self, group: GroupId, x: u16, y: i32) -> Option<serde_json::Value> {
        let tab = self
            .groups
            .iter()
            .find(|g| g.id == group)?
            .active_tab()?
            .clone();

        let editor = &mut self.docs.get_mut(&tab.doc)?.editor;

        editor.activate_view(tab.view);

        let rows = editor.view_rows();

        let row = rows.get(y.clamp(0, rows.len() as i32 - 1) as usize)?;

        let pos = if y < 0 {
            row.start
        } else {
            editor.pos_in_row(row, x as usize)
        };

        let line = editor.text().char_to_line(pos);

        let column = pos - editor.text().line_to_char(line);

        Some(json!({ "position": { "lineNumber": line + 1, "column": column + 1 } }))
    }

    /// The wheel over a group scrolls it, focused or not.
    fn scroll_group(&mut self, group: GroupId, rows: isize) {
        let Some(tab) = self
            .groups
            .iter()
            .find(|g| g.id == group)
            .and_then(|g| g.active_tab())
            .cloned()
        else {
            return;
        };

        if let Some(d) = self.docs.get_mut(&tab.doc) {
            d.editor.activate_view(tab.view);

            d.editor.scroll_rows(rows);
        }
    }

    /// Scrolls a group so the part of the file at scrollbar row `y` is in the middle of the view.
    fn scrollbar_jump(&mut self, group: GroupId, y: u16) {
        let Some(g) = self.hits.groups.iter().find(|g| g.id == group) else {
            return;
        };

        let height = usize::from(g.text.height.max(1));

        let Some(tab) = self
            .groups
            .iter()
            .find(|g| g.id == group)
            .and_then(|g| g.active_tab())
            .cloned()
        else {
            return;
        };

        if let Some(d) = self.docs.get_mut(&tab.doc) {
            let editor = &mut d.editor;

            editor.activate_view(tab.view);

            let line = usize::from(y).min(height - 1) * editor.text().len_lines() / height;

            editor.scroll_to_line(line.saturating_sub(height / 2));
        }
    }

    /// Counts clicks on one cell in quick succession: 1, 2, 3, then 1 again.
    fn click_count(&mut self, x: u16, y: u16) -> u8 {
        let now = Instant::now();

        let count = match self.mouse.last_click {
            Some((at, lx, ly, n)) if (lx, ly) == (x, y) && now - at < MULTI_CLICK => n % 3 + 1,
            _ => 1,
        };

        self.mouse.last_click = Some((now, x, y, count));

        count
    }
}

impl Dispatcher {
    pub fn handle_mouse(&mut self, app: &mut App, event: MouseEvent) {
        let (x, y) = (event.column, event.row);

        // Modal inputs own the screen.
        if app.quick_input.is_some() || app.picker.is_some() {
            return;
        }

        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => self.press(app, x, y, event.modifiers),
            MouseEventKind::Drag(MouseButton::Left) => self.drag(app, x, y),
            MouseEventKind::Up(_) => app.mouse.drag = None,
            MouseEventKind::Down(MouseButton::Middle) => {
                if let Hit::Tab(group, index) = app.hit(x, y) {
                    app.focus_group(group);

                    app.activate_tab(index);

                    self.run(app, "workbench.action.closeActiveEditor", None);
                }
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let by = if event.kind == MouseEventKind::ScrollDown {
                    WHEEL
                } else {
                    -WHEEL
                };

                match app.hit(x, y) {
                    Hit::Text { group, .. } => app.scroll_group(group, by),
                    // shortcut: the explorer scrolls by moving its selection, which keeps it in
                    // view. Scroll the list on its own if that is missed.
                    Hit::Explorer(_) => app.explorer.move_by(by),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn press(&mut self, app: &mut App, x: u16, y: u16, mods: KeyModifiers) {
        let count = app.click_count(x, y);

        match app.hit(x, y) {
            Hit::Text {
                group,
                x,
                y,
                gutter,
            } => {
                app.focus_group(group);

                let id = if gutter {
                    "_lineSelect"
                } else if mods.contains(KeyModifiers::ALT) {
                    "_createCursor"
                } else if mods.contains(KeyModifiers::SHIFT) {
                    "_moveToSelect"
                } else {
                    ["_moveTo", "_wordSelect", "_lineSelect"][count as usize - 1]
                };

                let drag = match id {
                    "_wordSelect" => "_wordSelectDrag",
                    "_lineSelect" => "_lineSelectDrag",
                    _ => "_moveToSelect",
                };

                app.mouse.drag = Some(Drag::Text(group, drag));

                if let Some(args) = app.text_position(group, x, i32::from(y)) {
                    self.run(app, id, Some(&args));
                }
            }
            Hit::Tab(group, index) => {
                app.focus_group(group);

                app.activate_tab(index);
            }
            Hit::Divider(group, horizontal) => {
                app.mouse.drag = Some(Drag::Divider(
                    group,
                    horizontal,
                    if horizontal { x } else { y },
                ));
            }
            Hit::Scrollbar(group, y) => {
                app.mouse.drag = Some(Drag::Scrollbar(group));

                app.scrollbar_jump(group, y);
            }
            Hit::Explorer(row) if row < app.explorer.len() => {
                app.focus = Focus::Explorer;

                app.explorer.cursor = row;

                // A click opens a file in a preview tab and leaves the focus in the explorer.
                app.explorer_open(true, false);
            }
            Hit::Explorer(_) | Hit::Nothing => {}
        }
    }

    fn drag(&mut self, app: &mut App, x: u16, y: u16) {
        match app.mouse.drag {
            Some(Drag::Text(group, id)) => {
                let Some(g) = app.hits.groups.iter().find(|g| g.id == group).cloned() else {
                    return;
                };

                // Past the top or bottom edge, the text scrolls and the selection follows.
                let row = i32::from(y) - i32::from(g.text.y);

                if row < 0 {
                    app.scroll_group(group, -1);
                } else if row >= i32::from(g.text.height) {
                    app.scroll_group(group, 1);
                }

                let x = x.saturating_sub(g.text.x + g.gutter);

                if let Some(args) = app.text_position(group, x, row.min(i32::from(g.text.height))) {
                    self.run(app, id, Some(&args));
                }
            }
            Some(Drag::Divider(group, horizontal, last)) => {
                let (now, size) = if horizontal {
                    (x, app.hits.area.width)
                } else {
                    (y, app.hits.area.height)
                };

                let moved = f32::from(now) - f32::from(last);

                // shortcut: the share is of the whole editor area, exact for a top-level split and
                // approximate for nested ones.
                app.layout.resize(group, moved / f32::from(size.max(1)));

                app.mouse.drag = Some(Drag::Divider(group, horizontal, now));
            }
            Some(Drag::Scrollbar(group)) => {
                let top = app
                    .hits
                    .groups
                    .iter()
                    .find(|g| g.id == group)
                    .map(|g| g.text.y);

                if let Some(top) = top {
                    app.scrollbar_jump(group, y.saturating_sub(top));
                }
            }
            None => {}
        }
    }
}
