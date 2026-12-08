//! The Search view: search across the open folder with ripgrep's crates on background threads,
//! results streamed per file, and replace across files.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use editor_core::search::{self, Query};
use editor_core::{Buffer, ChangeSet, Editor, Rope};
use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::UTF8;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use ignore::overrides::OverrideBuilder;
use ignore::{WalkBuilder, WalkState};

use crate::find::input;

/// VS Code's `search.maxResults`.
pub const MAX_RESULTS: usize = 20_000;

/// Longest stretch of a matching line kept for display.
const LINE_PREVIEW: usize = 250;

/// VS Code's default `search.exclude`, on top of `files.exclude` and `.gitignore`.
const DEFAULT_EXCLUDES: &[&str] = &["node_modules", "bower_components", "*.code-search"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineMatch {
    /// Zero-based line.
    pub line: usize,
    /// Char columns of each match in `text`.
    pub ranges: Vec<(usize, usize)>,
    /// The line, or the part of a long line around its first match.
    pub text: String,
    /// Chars of the line before `text`.
    pub offset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMatches {
    pub path: PathBuf,
    pub lines: Vec<LineMatch>,
}

impl FileMatches {
    pub fn count(&self) -> usize {
        self.lines.iter().map(|l| l.ranges.len()).sum()
    }
}

/// A search across files: the query and the include and exclude globs (comma separated).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Params {
    pub query: Query,
    pub include: String,
    pub exclude: String,
}

fn globs(list: &str) -> impl Iterator<Item = &str> {
    list.split(',').map(str::trim).filter(|g| !g.is_empty())
}

/// Searches every file under `root` that `.gitignore` and the globs allow, sending each file's
/// matches as soon as it is done. Stops at `MAX_RESULTS` matches or when cancelled. Returns
/// whether the limit was hit.
pub fn search_files(
    root: &Path,
    params: &Params,
    files_exclude: &[String],
    cancel: &AtomicBool,
    send: &(dyn Fn(FileMatches) + Sync),
) -> Result<bool, String> {
    let q = &params.query;

    // The fast line filter; columns and whole-word checks then use the editor's own search,
    // so results agree with find in a file.
    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(!q.match_case)
        .fixed_strings(!q.regex)
        .multi_line(false)
        .build(&q.text)
        .map_err(|e| e.to_string())?;

    q.compile()?;

    let mut overrides = OverrideBuilder::new(root);

    for glob in globs(&params.include) {
        overrides.add(glob).map_err(|e| e.to_string())?;
    }

    for glob in globs(&params.exclude)
        .chain(DEFAULT_EXCLUDES.iter().copied())
        .chain(files_exclude.iter().map(String::as_str))
    {
        overrides
            .add(&format!("!{glob}"))
            .map_err(|e| e.to_string())?;
    }

    let overrides = overrides.build().map_err(|e| e.to_string())?;

    let mut walker = WalkBuilder::new(root);

    walker.hidden(false).overrides(overrides);

    let total = AtomicUsize::new(0);

    let limited = AtomicBool::new(false);

    walker.build_parallel().run(|| {
        let matcher = matcher.clone();

        let mut searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(0))
            .line_number(true)
            .build();

        let (total, limited) = (&total, &limited);

        Box::new(move |entry| {
            if cancel.load(Ordering::Relaxed) || limited.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }

            let Ok(entry) = entry else {
                return WalkState::Continue;
            };

            if !entry.file_type().is_some_and(|t| t.is_file()) {
                return WalkState::Continue;
            }

            let mut lines = Vec::new();

            // Unreadable and binary files are skipped, as in VS Code.
            let _ = searcher.search_path(
                &matcher,
                entry.path(),
                UTF8(|number, line| {
                    if let Some(found) = line_match(number as usize - 1, line, q) {
                        let n = total.fetch_add(found.ranges.len(), Ordering::Relaxed);

                        lines.push(found);

                        if n >= MAX_RESULTS {
                            limited.store(true, Ordering::Relaxed);

                            return Ok(false);
                        }
                    }

                    Ok(!cancel.load(Ordering::Relaxed))
                }),
            );

            if !lines.is_empty() && !cancel.load(Ordering::Relaxed) {
                send(FileMatches {
                    path: entry.into_path(),
                    lines,
                });
            }

            WalkState::Continue
        })
    });

    Ok(limited.load(Ordering::Relaxed))
}

/// The matches in one line, found with the editor's rules. `None` when whole-word or other
/// checks leave none.
fn line_match(line: usize, text: &str, query: &Query) -> Option<LineMatch> {
    let text = text.trim_end_matches(['\n', '\r']);

    let ranges = search::find_all(&Rope::from_str(text), query);

    let first = ranges.first()?.0;

    let len = text.chars().count();

    // Long lines keep a window around the first match.
    let offset = if len > LINE_PREVIEW {
        first.saturating_sub(40)
    } else {
        0
    };

    let shown: String = text.chars().skip(offset).take(LINE_PREVIEW).collect();

    let end = offset + shown.chars().count();

    Some(LineMatch {
        line,
        ranges: ranges
            .into_iter()
            .filter(|r| r.0 < end)
            .map(|(s, e)| (s - offset, e.min(end) - offset))
            .collect(),
        text: shown,
        offset,
    })
}

/// Replaces every match in a file on disk, keeping its line endings and BOM.
/// Returns how many were replaced.
pub fn replace_in_file(
    path: &Path,
    query: &Query,
    replace: &str,
    preserve_case: bool,
) -> io::Result<usize> {
    let mut buffer = Buffer::load(path)?;

    let changes = search::replace_all(
        buffer.text(),
        query,
        replace,
        preserve_case,
        &AtomicBool::new(false),
    )
    .unwrap_or_default();

    if changes.is_empty() {
        return Ok(0);
    }

    let count = changes.len();

    buffer.apply(&ChangeSet::new(changes));

    buffer.save(path)?;

    Ok(count)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Query,
    Replace,
    Include,
    Exclude,
    Results,
}

impl Field {
    /// Tab order; Replace only while it is shown.
    pub fn next(self, replace_visible: bool, forward: bool) -> Self {
        let order = [
            Field::Query,
            Field::Replace,
            Field::Include,
            Field::Exclude,
            Field::Results,
        ];

        let shown: Vec<Field> = order
            .into_iter()
            .filter(|f| replace_visible || *f != Field::Replace)
            .collect();

        let i = shown.iter().position(|f| *f == self).unwrap_or(0) as isize;

        let n = shown.len() as isize;

        shown[(i + if forward { 1 } else { -1 }).rem_euclid(n) as usize]
    }
}

/// A row of the results tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    File(usize),
    /// File, line and match indices.
    Match(usize, usize, usize),
}

pub struct SearchView {
    pub query: Editor,
    pub replace: Editor,
    pub include: Editor,
    pub exclude: Editor,
    pub replace_visible: bool,
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
    pub preserve_case: bool,
    pub field: Field,
    /// Sorted by path.
    pub results: Vec<FileMatches>,
    rows: Vec<Row>,
    pub cursor: usize,
    pub top: usize,
    /// Rows on screen, set when drawn, for paging.
    pub height: usize,
    pub running: bool,
    pub limit_hit: bool,
    pub error: Option<String>,
    /// The search the results are for.
    pub generation: u64,
    searched: Option<Params>,
    cancel: Arc<AtomicBool>,
}

impl Default for SearchView {
    fn default() -> Self {
        Self {
            query: input(""),
            replace: input(""),
            include: input(""),
            exclude: input(""),
            replace_visible: false,
            match_case: false,
            whole_word: false,
            regex: false,
            preserve_case: false,
            field: Field::Query,
            results: Vec::new(),
            rows: Vec::new(),
            cursor: 0,
            top: 0,
            height: 0,
            running: false,
            limit_hit: false,
            error: None,
            generation: 0,
            searched: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

fn one_line(editor: &Editor) -> String {
    editor.text().to_string().replace(['\r', '\n'], "")
}

impl SearchView {
    pub fn params(&self) -> Params {
        Params {
            query: Query {
                text: one_line(&self.query),
                match_case: self.match_case,
                whole_word: self.whole_word,
                regex: self.regex,
            },
            include: one_line(&self.include),
            exclude: one_line(&self.exclude),
        }
    }

    pub fn replace_text(&self) -> String {
        one_line(&self.replace)
    }

    /// The input with focus, if an input has it.
    pub fn input_mut(&mut self) -> Option<&mut Editor> {
        match self.field {
            Field::Query => Some(&mut self.query),
            Field::Replace => Some(&mut self.replace),
            Field::Include => Some(&mut self.include),
            Field::Exclude => Some(&mut self.exclude),
            Field::Results => None,
        }
    }

    /// A new search when the inputs changed: clears the results and returns what to run.
    pub fn needs_search(&mut self) -> Option<(u64, Params, Arc<AtomicBool>)> {
        let params = self.params();

        if self.searched.as_ref() == Some(&params) {
            return None;
        }

        self.cancel.store(true, Ordering::Relaxed);

        self.searched = Some(params.clone());

        self.generation += 1;

        self.results.clear();

        self.rows.clear();

        self.cursor = 0;

        self.top = 0;

        self.limit_hit = false;

        self.error = None;

        self.running = false;

        if params.query.text.is_empty() {
            return None;
        }

        self.running = true;

        self.cancel = Arc::new(AtomicBool::new(false));

        Some((self.generation, params, Arc::clone(&self.cancel)))
    }

    /// Runs the same search again, e.g. after replacing.
    pub fn research(&mut self) {
        self.searched = None;
    }

    /// Adds one file's matches, in path order.
    pub fn add(&mut self, generation: u64, file: FileMatches) {
        if generation != self.generation {
            return;
        }

        let at = self.results.partition_point(|f| f.path < file.path);

        self.results.insert(at, file);

        self.rebuild_rows();
    }

    pub fn done(&mut self, generation: u64, result: Result<bool, String>) {
        if generation != self.generation {
            return;
        }

        self.running = false;

        match result {
            Ok(limit_hit) => self.limit_hit = limit_hit,
            Err(e) => self.error = Some(e),
        }
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();

        for (f, file) in self.results.iter().enumerate() {
            self.rows.push(Row::File(f));

            for (l, line) in file.lines.iter().enumerate() {
                for m in 0..line.ranges.len() {
                    self.rows.push(Row::Match(f, l, m));
                }
            }
        }

        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn match_count(&self) -> usize {
        self.results.iter().map(FileMatches::count).sum()
    }

    /// "N results in M files", as VS Code's summary.
    pub fn summary(&self) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }

        let count = self.match_count();

        if count == 0 {
            return if self.running {
                "Searching…".into()
            } else if self
                .searched
                .as_ref()
                .is_some_and(|p| !p.query.text.is_empty())
            {
                "No results found.".into()
            } else {
                String::new()
            };
        }

        let s = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });

        let mut text = format!(
            "{} in {}",
            s(count, "result"),
            s(self.results.len(), "file")
        );

        if self.limit_hit {
            text.push_str(" (limit reached)");
        }

        text
    }

    pub fn move_by(&mut self, by: isize) {
        let last = self.rows.len().saturating_sub(1) as isize;

        self.cursor = (self.cursor as isize + by).clamp(0, last) as usize;
    }

    /// The next (or previous) match row from the cursor, wrapping; moves the cursor there.
    pub fn step_match(&mut self, forward: bool) -> Option<Row> {
        let n = self.rows.len();

        if n == 0 {
            return None;
        }

        for k in 1..=n {
            let i = if forward {
                (self.cursor + k) % n
            } else {
                (self.cursor + n * 2 - k) % n
            };

            if matches!(self.rows[i], Row::Match(..)) {
                self.cursor = i;

                return Some(self.rows[i]);
            }
        }

        None
    }

    /// Where a match row points: the file, its zero-based line and the char columns.
    pub fn location(&self, row: Row) -> Option<(PathBuf, usize, (usize, usize))> {
        let Row::Match(f, l, m) = row else {
            return None;
        };

        let file = self.results.get(f)?;

        let line = file.lines.get(l)?;

        let (s, e) = *line.ranges.get(m)?;

        Some((
            file.path.clone(),
            line.line,
            (line.offset + s, line.offset + e),
        ))
    }

    pub fn selected(&self) -> Option<Row> {
        self.rows.get(self.cursor).copied()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Mutex;

    use super::*;

    fn project() -> PathBuf {
        let root = std::env::temp_dir().join("tvscode-search-files");

        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(root.join(".git")).unwrap();

        fs::create_dir_all(root.join("src")).unwrap();

        fs::create_dir_all(root.join("node_modules/x")).unwrap();

        fs::write(root.join(".gitignore"), "build/\n").unwrap();

        fs::create_dir_all(root.join("build")).unwrap();

        fs::write(root.join("src/a.rs"), "let foo = 1;\nfoo(foo);\nfoobar\n").unwrap();

        fs::write(root.join("src/b.txt"), "Foo\n").unwrap();

        fs::write(root.join("build/out.rs"), "foo\n").unwrap();

        fs::write(root.join("node_modules/x/i.js"), "foo\n").unwrap();

        fs::write(root.join("bin.dat"), b"foo\0\0").unwrap();

        root
    }

    fn run(root: &Path, query: Query, include: &str, exclude: &str) -> Vec<FileMatches> {
        let found = Mutex::new(Vec::new());

        let params = Params {
            query,
            include: include.into(),
            exclude: exclude.into(),
        };

        let limited = search_files(
            root,
            &params,
            &editor_core::settings::Settings::default().files_exclude(),
            &AtomicBool::new(false),
            &|f| {
                found.lock().unwrap().push(f);
            },
        )
        .unwrap();

        assert!(!limited);

        let mut found = found.into_inner().unwrap();

        found.sort_by(|a, b| a.path.cmp(&b.path));

        found
    }

    #[test]
    fn searches_files_with_ignores_and_globs() {
        let root = project();

        let found = run(&root, Query::literal("foo", false, true), "", "");

        let names: Vec<String> = found
            .iter()
            .map(|f| {
                f.path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();

        // Not gitignored, default-excluded or binary files; whole word skips `foobar`.
        assert_eq!(names, ["src/a.rs", "src/b.txt"]);

        assert_eq!(found[0].count(), 3);

        assert_eq!(found[0].lines[1].ranges, [(0, 3), (4, 7)]);

        let rs_only = run(&root, Query::literal("foo", false, false), "*.rs", "");

        assert_eq!(rs_only.len(), 1);

        let no_src = run(&root, Query::literal("foo", false, false), "", "src");

        assert!(no_src.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn long_lines_keep_a_window_around_the_match() {
        let line = format!("{}needle{}", "x".repeat(1000), "y".repeat(1000));

        let m = line_match(0, &line, &Query::literal("needle", true, false)).unwrap();

        assert_eq!(m.offset, 960);

        assert_eq!(m.ranges, [(40, 46)]);

        assert_eq!(m.text.chars().count(), LINE_PREVIEW);
    }

    #[test]
    fn replace_in_file_keeps_crlf() {
        let path = std::env::temp_dir().join("tvscode-replace-in-file.txt");

        fs::write(&path, "a foo\r\nfoo b\r\n").unwrap();

        let n = replace_in_file(&path, &Query::literal("foo", true, false), "bar", false).unwrap();

        assert_eq!(n, 2);

        assert_eq!(fs::read_to_string(&path).unwrap(), "a bar\r\nbar b\r\n");

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn rows_and_steps() {
        let mut view = SearchView {
            query: input("x"),
            ..SearchView::default()
        };

        let (generation, _, _) = view.needs_search().unwrap();

        let file = |name: &str, lines: usize| FileMatches {
            path: PathBuf::from(name),
            lines: (0..lines)
                .map(|l| LineMatch {
                    line: l,
                    ranges: vec![(0, 1)],
                    text: "x".into(),
                    offset: 0,
                })
                .collect(),
        };

        view.add(generation, file("b", 1));

        view.add(generation, file("a", 2));

        view.add(generation + 1, file("stale", 1));

        assert_eq!(
            view.rows(),
            [
                Row::File(0),
                Row::Match(0, 0, 0),
                Row::Match(0, 1, 0),
                Row::File(1),
                Row::Match(1, 0, 0)
            ]
        );

        view.done(generation, Ok(false));

        assert_eq!(view.summary(), "3 results in 2 files");

        assert_eq!(view.step_match(true), Some(Row::Match(0, 0, 0)));

        view.cursor = 4;

        assert_eq!(view.step_match(true), Some(Row::Match(0, 0, 0)), "wraps");

        assert_eq!(view.step_match(false), Some(Row::Match(1, 0, 0)));

        assert_eq!(
            view.location(Row::Match(0, 1, 0)),
            Some((PathBuf::from("a"), 1, (0, 1)))
        );
    }
}
