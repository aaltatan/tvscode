//! The Problems and References views in the side bar: locations grouped by file, which open
//! where they point.

use std::path::{Path, PathBuf};

use editor_core::lsp::{self, Encoding, Position};

use crate::app::{App, Focus, SideView};
use crate::tabs::DocId;

/// Where a row leads: a char in an open document, or a server position in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Char(DocId, usize),
    Position(PathBuf, Position, Encoding),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    File {
        path: PathBuf,
        count: usize,
    },
    Item {
        /// The line's text, or a problem's message.
        label: String,
        /// Chars of `label` to highlight: a reference's match.
        highlight: Option<(usize, usize)>,
        /// After the label, dimmed: `[Ln 3, Col 5]` or the source.
        detail: String,
        severity: Option<lsp::Severity>,
        target: Target,
    },
}

/// A list's cursor and scroll position.
#[derive(Clone, Debug, Default)]
pub struct ListView {
    pub cursor: usize,
    pub top: usize,
    pub height: usize,
}

impl ListView {
    pub fn move_by(&mut self, by: isize, len: usize) {
        if len == 0 {
            self.cursor = 0;

            return;
        }

        self.cursor = (self.cursor as isize + by).clamp(0, len as isize - 1) as usize;
    }
}

/// One reference: where it is and the line it is on.
#[derive(Clone, Debug)]
pub struct Reference {
    pub path: PathBuf,
    pub start: Position,
    pub end: Position,
    pub encoding: Encoding,
    /// The line's text, once read; open documents give theirs when the list is drawn.
    pub line: Option<String>,
}

/// The References view: what was asked, and the answers.
#[derive(Clone, Debug, Default)]
pub struct References {
    pub title: String,
    pub items: Vec<Reference>,
    pub view: ListView,
    /// Lines read from files that are not open, by request.
    pub generation: u64,
}

/// The char column of `character` (in `encoding` units) in `line`.
pub fn char_col(line: &str, character: u32, encoding: Encoding) -> usize {
    let mut units = 0;

    for (i, c) in line.chars().enumerate() {
        if units >= character as usize {
            return i;
        }

        units += match encoding {
            Encoding::Utf8 => c.len_utf8(),
            Encoding::Utf16 => c.len_utf16(),
            Encoding::Utf32 => 1,
        };
    }

    line.chars().count()
}

/// The text of each line asked for, read from the file. For references in files that are not
/// open; runs as a job.
pub fn read_lines(wanted: Vec<(PathBuf, Vec<u32>)>) -> Vec<(PathBuf, u32, String)> {
    let mut out = Vec::new();

    for (path, mut lines) in wanted {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };

        lines.sort_unstable();

        lines.dedup();

        let mut wanted = lines.iter().peekable();

        for (n, line) in text.lines().enumerate() {
            let Some(&&want) = wanted.peek() else {
                break;
            };

            if n as u32 == want {
                out.push((path.clone(), want, line.to_string()));

                wanted.next();
            }
        }
    }

    out
}

/// "name  folder" for a file row, relative to the open folder.
pub fn file_label(path: &Path, root: Option<&Path>) -> (String, String) {
    let rel = root.and_then(|r| path.strip_prefix(r).ok()).unwrap_or(path);

    let name = rel
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let dir = rel
        .parent()
        .map(|d| d.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();

    (name, dir)
}

impl App {
    /// Shows the Problems or References view, with focus.
    pub fn show_list(&mut self, view: SideView) {
        self.sidebar_visible = true;

        self.side_view = view;

        self.focus = Focus::List;
    }

    /// `workbench.actions.view.problems`: shows and focuses Problems, or hides it when it has focus.
    pub fn toggle_problems(&mut self) {
        if self.list_focused() && self.side_view == SideView::Problems {
            self.sidebar_visible = false;

            self.focus = Focus::Editor;
        } else {
            self.show_list(SideView::Problems);
        }
    }

    pub(crate) fn list_focused(&self) -> bool {
        self.focus == Focus::List
            && self.sidebar_visible
            && matches!(self.side_view, SideView::Problems | SideView::References)
    }

    /// The rows of the list shown, and its cursor.
    pub fn list_rows(&self) -> Vec<Row> {
        match self.side_view {
            SideView::Problems => self.problem_rows(),
            SideView::References => self.reference_rows(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn list_view_mut(&mut self) -> &mut ListView {
        match self.side_view {
            SideView::References => &mut self.references.view,
            _ => &mut self.problems,
        }
    }

    pub(crate) fn list_move(&mut self, by: isize) {
        let len = self.list_rows().len();

        self.list_view_mut().move_by(by, len);
    }

    /// `list.select` in Problems or References: opens the row's location.
    pub fn open_list_row(&mut self, focus_editor: bool) {
        let rows = self.list_rows();

        let cursor = self.list_view_mut().cursor;

        if let Some(Row::Item { target, .. }) = rows.get(cursor) {
            self.open_target(target.clone(), focus_editor);
        }
    }

    /// The open, loaded document of `path`.
    pub(crate) fn doc_of(&self, path: &Path) -> Option<DocId> {
        self.docs
            .iter()
            .find(|(_, d)| d.path.as_deref() == Some(path) && !d.loading)
            .map(|(id, _)| *id)
    }

    /// The Problems view's rows: files in path order, each with its problems by severity and
    /// position. Open documents show where their problems have moved to since.
    pub fn problem_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();

        for (path, by_server) in &self.lsp.diagnostics {
            let list: Vec<&lsp::Diagnostic> = by_server.values().flatten().collect();

            let shown: Vec<usize> = (0..list.len()).filter(|&i| list[i].severity <= 3).collect();

            if shown.is_empty() {
                continue;
            }

            rows.push(Row::File {
                path: path.clone(),
                count: shown.len(),
            });

            let open = self.doc_of(path).and_then(|doc| {
                let d = self.docs.get(&doc)?;

                let a = self.lsp.attached.get(&doc)?;

                (a.path == *path).then_some((doc, d))
            });

            let encoding = by_server
                .keys()
                .next()
                .and_then(|s| self.lsp.servers.get(*s))
                .map_or(Encoding::Utf16, |s| s.encoding);

            let mut items: Vec<(u8, (u32, usize), Row)> = shown
                .iter()
                .map(|&i| {
                    let diagnostic = list[i];

                    let marker = open.and_then(|(_, d)| {
                        d.editor.markers().iter().find(|m| m.index == i).copied()
                    });

                    let (target, line, col) = match (open, marker) {
                        (Some((doc, d)), Some(m)) => {
                            let text = d.editor.text();

                            let line = text.char_to_line(m.start);

                            (
                                Target::Char(doc, m.start),
                                line as u32,
                                m.start - text.line_to_char(line),
                            )
                        }
                        _ => (
                            Target::Position(path.clone(), diagnostic.start, encoding),
                            diagnostic.start.line,
                            diagnostic.start.character as usize,
                        ),
                    };

                    let source = match (&diagnostic.source, &diagnostic.code) {
                        (Some(s), Some(c)) => format!("{s}({c}) "),
                        (Some(s), None) => format!("{s} "),
                        (None, Some(c)) => format!("({c}) "),
                        (None, None) => String::new(),
                    };

                    let row = Row::Item {
                        label: diagnostic
                            .message
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_string(),
                        highlight: None,
                        detail: format!("{source}[Ln {}, Col {}]", line + 1, col + 1),
                        severity: Some(diagnostic.severity),
                        target,
                    };

                    (diagnostic.severity, (line, col), row)
                })
                .collect();

            items.sort_by_key(|(severity, at, _)| (*severity, *at));

            rows.extend(items.into_iter().map(|(_, _, r)| r));
        }

        rows
    }

    /// The References view's rows, grouped by file in the order the server gave.
    pub fn reference_rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();

        let items = &self.references.items;

        let mut i = 0;

        while i < items.len() {
            let path = &items[i].path;

            let count = items[i..].iter().take_while(|r| r.path == *path).count();

            rows.push(Row::File {
                path: path.clone(),
                count,
            });

            let open = self.doc_of(path);

            for r in &items[i..i + count] {
                let line = match open.and_then(|doc| self.docs.get(&doc)) {
                    Some(d) if (r.start.line as usize) < d.editor.text().len_lines() => {
                        editor_core::text::line_string(d.editor.text(), r.start.line as usize)
                            .into_owned()
                    }
                    _ => r.line.clone().unwrap_or_default(),
                };

                let start = char_col(&line, r.start.character, r.encoding);

                let end = if r.end.line == r.start.line {
                    char_col(&line, r.end.character, r.encoding)
                } else {
                    line.chars().count()
                };

                // Trim the indentation, keeping the match.
                let indent = line
                    .chars()
                    .take_while(|c| c.is_whitespace())
                    .count()
                    .min(start);

                let label: String = line.chars().skip(indent).collect();

                rows.push(Row::Item {
                    label,
                    highlight: Some((start - indent, end.max(start) - indent)),
                    detail: String::new(),
                    severity: None,
                    target: Target::Position(r.path.clone(), r.start, r.encoding),
                });
            }

            i += count;
        }

        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_columns() {
        assert_eq!(char_col("a😀b", 3, Encoding::Utf16), 2);

        assert_eq!(char_col("a😀b", 5, Encoding::Utf8), 2);

        assert_eq!(char_col("ab", 9, Encoding::Utf32), 2);
    }
}
