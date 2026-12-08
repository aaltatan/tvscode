//! The quick-open picker shared by Go to File, the command palette and Go to Line: a one-line
//! input and a fuzzy-filtered list. File lists are matched by `nucleo` on its own threads, fed
//! from a background thread, so the UI thread only reads the latest snapshot.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use editor_core::{Buffer, Editor, Range, Selection};
use nucleo::pattern::{CaseMatching, Normalization, Pattern};
use nucleo::{Config, Matcher, Nucleo, Utf32Str};

/// What choosing an item does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    File(PathBuf),
    Command(&'static str),
    /// One-based line, and optional one-based column.
    Line(usize, Option<usize>),
    /// A language server's position in a file.
    Position(
        PathBuf,
        editor_core::lsp::Position,
        editor_core::lsp::Encoding,
    ),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub label: String,
    /// Dimmed text after the label: a file's folder.
    pub detail: String,
    /// A command's keybinding, shown on the right.
    pub keys: String,
    pub pick: Pick,
    /// The text the query is matched against; ends with `label`.
    haystack: String,
}

impl Entry {
    pub fn command(id: &'static str, title: &str, keys: String) -> Self {
        Self {
            label: title.to_string(),
            detail: String::new(),
            keys,
            pick: Pick::Command(id),
            haystack: title.to_string(),
        }
    }

    pub fn file(path: &Path, root: Option<&Path>) -> Self {
        let rel = root
            .and_then(|r| path.strip_prefix(r).ok())
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");

        let (detail, label) = match rel.rsplit_once('/') {
            Some((dir, name)) => (dir.to_string(), name.to_string()),
            None => (String::new(), rel.clone()),
        };

        Self {
            label,
            detail,
            keys: String::new(),
            pick: Pick::File(path.to_path_buf()),
            haystack: rel,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Files,
    Commands,
    Line,
    Symbols,
    /// `#`: symbols across the workspace, from a language server.
    WorkspaceSymbols,
}

impl Mode {
    fn of(text: &str) -> Self {
        match text.chars().next() {
            Some('>') => Mode::Commands,
            Some(':') => Mode::Line,
            Some('@') => Mode::Symbols,
            Some('#') => Mode::WorkspaceSymbols,
            _ => Mode::Files,
        }
    }
}

/// A row as drawn.
pub struct Row {
    pub entry: Entry,
    /// Char indices into the label to highlight.
    pub highlights: Vec<usize>,
    /// "recently opened" and the like, on the first row of a section.
    pub tag: Option<&'static str>,
}

/// What the picker lists from, captured when it opens.
pub struct Sources {
    pub files: Arc<Vec<PathBuf>>,
    pub root: Option<PathBuf>,
    /// Most recent first.
    pub recent_files: Vec<PathBuf>,
    /// Commands in the palette, and the IDs of recently used ones, most recent first.
    pub commands: Vec<Entry>,
    pub recent_commands: Vec<&'static str>,
    /// The active editor's cursor (one-based) and line count, for Go to Line.
    pub cursor: Option<(usize, usize, usize)>,
}

pub struct Picker {
    pub input: Editor,
    pub mode: Mode,
    sources: Sources,
    nucleo: Nucleo<Entry>,
    matcher: Matcher,
    /// Set when every file has been handed to the matcher.
    injected: Arc<AtomicBool>,
    query: String,
    /// Matching items shown first (recent ones), with their highlights, then for commands the
    /// rest. Files beyond these come from `nucleo`.
    fixed: Vec<(Entry, Vec<usize>, Option<&'static str>)>,
    pub selected: usize,
    pub top: usize,
    /// The file's symbols for `@`, once loaded; `symbols_requested` while a job lists them.
    symbols: Option<Vec<Entry>>,
    pub symbols_requested: bool,
    /// Workspace symbols for `#`, for the query they answer.
    workspace: Option<Vec<Entry>>,
}

impl Picker {
    /// Opens with `prefix` in the input (`>` for commands, `:` for lines).
    pub fn new(prefix: &str, sources: Sources, notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        let mut input = Editor::new(Buffer::from_text(prefix));

        let end = prefix.chars().count();

        input.set_selection(Selection::new(vec![Range::cursor(end)], 0));

        let nucleo = Nucleo::new(Config::DEFAULT.match_paths(), notify, None, 1);

        // Fill the file list off the UI thread; recent files are listed separately.
        let injector = nucleo.injector();

        let files = Arc::clone(&sources.files);

        let root = sources.root.clone();

        let recent: HashSet<PathBuf> = sources.recent_files.iter().cloned().collect();

        let injected = Arc::new(AtomicBool::new(false));

        let done = Arc::clone(&injected);

        thread::spawn(move || {
            for path in files.iter().filter(|p| !recent.contains(*p)) {
                injector.push(Entry::file(path, root.as_deref()), |e, cols| {
                    cols[0] = e.haystack.as_str().into();
                });
            }

            done.store(true, Ordering::Release);
        });

        let mut picker = Self {
            input,
            mode: Mode::Files,
            sources,
            nucleo,
            matcher: Matcher::new(Config::DEFAULT.match_paths()),
            injected,
            query: "\u{0}".into(),
            fixed: Vec::new(),
            selected: 0,
            top: 0,
            symbols: None,
            symbols_requested: false,
            workspace: None,
        };

        picker.refresh();

        picker
    }

    /// The input's text.
    pub fn text(&self) -> String {
        self.input.text().to_string().replace(['\r', '\n'], "")
    }

    /// Takes in a changed input. Cheap when it did not change.
    pub fn refresh(&mut self) {
        let text = self.text();

        if text == self.query {
            return;
        }

        let previous = std::mem::replace(&mut self.query, text.clone());

        self.mode = Mode::of(&text);

        self.selected = 0;

        self.top = 0;

        let query = match self.mode {
            Mode::Files => text.trim(),
            _ => text[1..].trim(),
        };

        match self.mode {
            Mode::Files => {
                let append = !previous.is_empty()
                    && text.starts_with(&previous)
                    && Mode::of(&previous) == Mode::Files;

                self.nucleo.pattern.reparse(
                    0,
                    query,
                    CaseMatching::Smart,
                    Normalization::Smart,
                    append,
                );

                let recent: Vec<Entry> = self
                    .sources
                    .recent_files
                    .iter()
                    .map(|p| Entry::file(p, self.sources.root.as_deref()))
                    .collect();

                self.fixed = self.filter(recent, query, "recently opened");
            }
            Mode::Commands => {
                let recent = &self.sources.recent_commands;

                let (used, rest): (Vec<Entry>, Vec<Entry>) = self
                    .sources
                    .commands
                    .iter()
                    .cloned()
                    .partition(|e| matches!(e.pick, Pick::Command(id) if recent.contains(&id)));

                let mut used = used;

                used.sort_by_key(|e| match e.pick {
                    Pick::Command(id) => recent.iter().position(|r| *r == id),
                    _ => None,
                });

                let mut rows = self.filter(used, query, "recently used");

                let mut others = self.filter(rest, query, "other commands");

                if rows.is_empty()
                    && let Some(first) = others.first_mut()
                {
                    first.2 = None;
                }

                rows.append(&mut others);

                self.fixed = rows;
            }
            Mode::Symbols => {
                let symbols = self.symbols.clone().unwrap_or_default();

                self.fixed = self.filter(symbols, query, "symbols");
            }
            Mode::WorkspaceSymbols => {
                let symbols = self.workspace.clone().unwrap_or_default();

                self.fixed = self.filter(symbols, query, "symbols");
            }
            Mode::Line => self.fixed.clear(),
        }
    }

    /// Entries matching `query`, best first (in their given order when the query is empty),
    /// the first tagged with `tag`.
    fn filter(
        &mut self,
        entries: Vec<Entry>,
        query: &str,
        tag: &'static str,
    ) -> Vec<(Entry, Vec<usize>, Option<&'static str>)> {
        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);

        let mut buf = Vec::new();

        let mut scored: Vec<(u32, usize, Entry, Vec<usize>)> = entries
            .into_iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let haystack = Utf32Str::new(&e.haystack, &mut buf);

                let mut indices = Vec::new();

                let score = pattern.indices(haystack, &mut self.matcher, &mut indices)?;

                let highlights = label_highlights(&e, &indices);

                Some((score, i, e, highlights))
            })
            .collect();

        if !query.is_empty() {
            scored.sort_by_key(|(score, i, _, _)| (std::cmp::Reverse(*score), *i));
        }

        scored
            .into_iter()
            .enumerate()
            .map(|(n, (_, _, e, h))| (e, h, (n == 0).then_some(tag)))
            .collect()
    }

    /// Lets the matcher publish new results, waiting up to `timeout_ms`. True when they changed.
    pub fn tick(&mut self, timeout_ms: u64) -> bool {
        self.nucleo.tick(timeout_ms).changed
    }

    /// Whether the file matcher is still working or receiving files.
    pub fn busy(&mut self) -> bool {
        // Read first: a tick after injection finished has seen every file.
        let injected = self.injected.load(Ordering::Acquire);

        self.nucleo.tick(0).running || !injected
    }

    fn streamed(&self) -> usize {
        match self.mode {
            Mode::Files if !self.query.trim().is_empty() => {
                self.nucleo.snapshot().matched_item_count() as usize
            }
            _ => 0,
        }
    }

    pub fn len(&self) -> usize {
        self.fixed.len() + self.streamed()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Rows `from..from + count`.
    pub fn rows(&mut self, from: usize, count: usize) -> Vec<Row> {
        let mut rows = Vec::new();

        let fixed = self.fixed.len();

        for (entry, highlights, tag) in self.fixed.iter().skip(from).take(count) {
            rows.push(Row {
                entry: entry.clone(),
                highlights: highlights.clone(),
                tag: *tag,
            });
        }

        let streamed = self.streamed();

        let start = from.max(fixed) - fixed;

        let end = (from + count).saturating_sub(fixed).min(streamed);

        if start < end {
            let pattern =
                Pattern::parse(self.query.trim(), CaseMatching::Smart, Normalization::Smart);

            let mut buf = Vec::new();

            let snapshot = self.nucleo.snapshot();

            for (n, item) in snapshot.matched_items(start as u32..end as u32).enumerate() {
                let mut indices = Vec::new();

                let haystack = Utf32Str::new(&item.data.haystack, &mut buf);

                pattern.indices(haystack, &mut self.matcher, &mut indices);

                rows.push(Row {
                    highlights: label_highlights(item.data, &indices),
                    entry: item.data.clone(),
                    tag: (start + n == 0 && fixed > 0).then_some("file results"),
                });
            }
        }

        rows
    }

    /// The file's symbols arrived: name, kind and zero-based position. Shown when `@` is typed.
    pub fn set_symbols(&mut self, symbols: Vec<(String, String, usize, usize)>) {
        let entries = symbols
            .into_iter()
            .map(|(name, kind, line, col)| Entry {
                haystack: name.clone(),
                label: name,
                detail: kind,
                keys: String::new(),
                pick: Pick::Line(line + 1, Some(col + 1)),
            })
            .collect();

        self.symbols = Some(entries);

        // Filter again with the new list.
        self.query.clear();

        self.refresh();
    }

    /// The `#` query a server should answer.
    pub fn workspace_query(&self) -> Option<String> {
        (self.mode == Mode::WorkspaceSymbols).then(|| self.query[1..].trim().to_string())
    }

    /// A server answered the `#` query: name, detail and where each symbol is.
    pub fn set_workspace_symbols(&mut self, symbols: Vec<(String, String, Pick)>) {
        let entries = symbols
            .into_iter()
            .map(|(name, detail, pick)| Entry {
                haystack: name.clone(),
                label: name,
                detail,
                keys: String::new(),
                pick,
            })
            .collect();

        self.workspace = Some(entries);

        let selected = self.selected;

        self.query.clear();

        self.refresh();

        self.selected = selected.min(self.len().saturating_sub(1));
    }

    pub fn wants_symbols(&self) -> bool {
        self.mode == Mode::Symbols && self.symbols.is_none() && !self.symbols_requested
    }

    /// Moves the selection, wrapping like VS Code's list.
    pub fn move_by(&mut self, by: isize) {
        let n = self.len() as isize;

        if n > 0 {
            self.selected = (self.selected as isize + by).rem_euclid(n) as usize;
        }
    }

    pub fn select_edge(&mut self, last: bool) {
        self.selected = if last {
            self.len().saturating_sub(1)
        } else {
            0
        };
    }

    /// Go to Line's target, one-based, from `:line` or `:line:column` (or `,`).
    pub fn line_target(&self) -> Option<(usize, Option<usize>)> {
        if self.mode != Mode::Line {
            return None;
        }

        let text = self.query[1..].trim();

        let mut parts = text.split([':', ',']);

        let line = parts.next()?.trim().parse().ok()?;

        let column = parts.next().and_then(|c| c.trim().parse().ok());

        Some((line, column))
    }

    /// The one line shown instead of a list, for Go to Line and symbols.
    pub fn message(&self) -> Option<String> {
        match self.mode {
            Mode::Line => {
                let (line, col, count) = self.sources.cursor?;

                Some(match self.line_target() {
                    Some((l, Some(c))) => format!("Go to line {l} and character {c}."),
                    Some((l, None)) => format!("Go to line {l}."),
                    None => format!(
                        "Current Line: {line}, Character: {col}. Type a line number between 1 and {count} to navigate to."
                    ),
                })
            }
            Mode::Symbols => match &self.symbols {
                None => Some("Loading symbols…".into()),
                Some(s) if s.is_empty() => Some("No editor symbols".into()),
                Some(_) if self.is_empty() => Some("No matching results".into()),
                Some(_) => None,
            },
            Mode::Files if self.is_empty() && !self.query.trim().is_empty() => {
                Some("No matching results".into())
            }
            Mode::Commands if self.is_empty() => Some("No matching commands".into()),
            Mode::WorkspaceSymbols => match &self.workspace {
                None => Some("Searching symbols…".into()),
                Some(_) if self.is_empty() => Some("No matching workspace symbols".into()),
                Some(_) => None,
            },
            _ => None,
        }
    }

    /// What accepting chooses: the selected row, or the line to go to.
    pub fn accept(&mut self) -> Option<Pick> {
        if let Some((line, col)) = self.line_target() {
            return Some(Pick::Line(line, col));
        }

        self.rows(self.selected, 1).pop().map(|r| r.entry.pick)
    }
}

/// Matched char indices of the haystack that fall in the label (its end).
fn label_highlights(entry: &Entry, indices: &[u32]) -> Vec<usize> {
    let offset = entry.haystack.chars().count() - entry.label.chars().count();

    indices
        .iter()
        .filter_map(|&i| (i as usize).checked_sub(offset))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources(files: &[&str], recent: &[&str]) -> Sources {
        let root = PathBuf::from("/p");

        Sources {
            files: Arc::new(files.iter().map(|f| root.join(f)).collect()),
            recent_files: recent.iter().map(|f| root.join(f)).collect(),
            root: Some(root),
            commands: vec![
                Entry::command("a.split", "View: Split Editor", "Ctrl+\\".into()),
                Entry::command("a.save", "File: Save", "Ctrl+S".into()),
                Entry::command("a.find", "Find", String::new()),
            ],
            recent_commands: vec!["a.find"],
            cursor: Some((3, 5, 120)),
        }
    }

    fn picker(prefix: &str, s: Sources) -> Picker {
        Picker::new(prefix, s, Arc::new(|| {}))
    }

    fn set(p: &mut Picker, text: &str) {
        p.input = Editor::new(Buffer::from_text(text));

        p.refresh();

        // Wait for the background matcher.
        while p.busy() {
            p.tick(10);
        }
    }

    fn labels(p: &mut Picker) -> Vec<(String, Option<&'static str>)> {
        let n = p.len();

        p.rows(0, n)
            .into_iter()
            .map(|r| (r.entry.label, r.tag))
            .collect()
    }

    #[test]
    fn files_recent_first_then_fuzzy_results() {
        let mut p = picker(
            "",
            sources(&["src/main.rs", "src/lib.rs", "README.md"], &["src/lib.rs"]),
        );

        set(&mut p, "");

        // An empty query lists only recently opened files.
        assert_eq!(
            labels(&mut p),
            [("lib.rs".to_string(), Some("recently opened"))]
        );

        set(&mut p, "rs");

        assert_eq!(
            labels(&mut p),
            [
                ("lib.rs".to_string(), Some("recently opened")),
                ("main.rs".to_string(), Some("file results"))
            ]
        );

        let rows = p.rows(1, 1);

        assert_eq!(rows[0].entry.detail, "src");

        assert_eq!(rows[0].highlights, [5, 6]);

        p.move_by(1);

        assert_eq!(
            p.accept(),
            Some(Pick::File(PathBuf::from("/p/src/main.rs")))
        );
    }

    #[test]
    fn commands_recent_first_with_keys() {
        let mut p = picker(">", sources(&[], &[]));

        set(&mut p, ">");

        assert_eq!(p.mode, Mode::Commands);

        assert_eq!(
            labels(&mut p),
            [
                ("Find".to_string(), Some("recently used")),
                ("View: Split Editor".to_string(), Some("other commands")),
                ("File: Save".to_string(), None)
            ]
        );

        set(&mut p, ">save");

        assert_eq!(labels(&mut p), [("File: Save".to_string(), None)]);

        assert_eq!(p.rows(0, 1)[0].entry.keys, "Ctrl+S");

        assert_eq!(p.accept(), Some(Pick::Command("a.save")));
    }

    #[test]
    fn line_and_symbol_prefixes() {
        let mut p = picker(":", sources(&[], &[]));

        assert_eq!(
            p.message().as_deref(),
            Some(
                "Current Line: 3, Character: 5. Type a line number between 1 and 120 to navigate to."
            )
        );

        set(&mut p, ":12:4");

        assert_eq!(
            p.message().as_deref(),
            Some("Go to line 12 and character 4.")
        );

        assert_eq!(p.accept(), Some(Pick::Line(12, Some(4))));

        set(&mut p, "@");

        assert_eq!(p.message().as_deref(), Some("Loading symbols…"));

        assert!(p.wants_symbols());

        p.set_symbols(Vec::new());

        assert_eq!(p.message().as_deref(), Some("No editor symbols"));

        p.set_symbols(vec![
            ("main".into(), "function".into(), 4, 0),
            ("Point".into(), "class".into(), 0, 7),
        ]);

        set(&mut p, "@ma");

        assert_eq!(p.accept(), Some(Pick::Line(5, Some(1))));
    }
}
