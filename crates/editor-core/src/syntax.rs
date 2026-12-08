//! Syntax trees with tree-sitter.
//!
//! Grammars and their queries load on first use, on the thread that parses. The UI thread only
//! records edits (`Syntax::edit`); parsing, highlighting, bracket colours and fold ranges are
//! computed by a `SyntaxRequest` on a background thread. Highlights cover the lines around the
//! view, so the work is proportional to the screen, not the file.

use std::ops::Range;
use std::sync::OnceLock;

use ropey::Rope;
pub use tree_sitter::Tree;
use tree_sitter::{
    InputEdit, Language, Node, Parser, Point, Query, QueryCursor, StreamingIterator, TextProvider,
};

use crate::change::{Assoc, ChangeSet};

/// Files larger than this are never parsed whole, only the lines around the view. VS Code turns
/// highlighting off at 20 MB.
pub const LARGE_FILE: usize = 20 * 1024 * 1024;

/// Files larger than this get the lines in view highlighted before the first full parse.
const VIEWPORT_FIRST: usize = 1024 * 1024;

/// Lines highlighted above and below the view.
const MARGIN: usize = 100;

/// Bytes highlighted on each side of the focus (the cursor, or the view when the cursor is off
/// it): a very long line is highlighted near it only, so each edit maps a bounded number of
/// spans.
const REACH: usize = 256 * 1024;

/// Scope names for bracket pair colours, by nesting level modulo 6.
pub const BRACKET_SCOPES: [&str; 6] = [
    "bracket.1",
    "bracket.2",
    "bracket.3",
    "bracket.4",
    "bracket.5",
    "bracket.6",
];

const OPEN: [&str; 3] = ["(", "[", "{"];

const CLOSE: [&str; 3] = [")", "]", "}"];

/// Multi-line nodes that fold, beyond bracket pairs.
const FOLD_KINDS: [&str; 10] = [
    "block",
    "element",
    "section",
    "block_mapping_pair",
    "block_sequence_item",
    "table",
    "table_array_element",
    "fenced_code_block",
    "do_group",
    "comment",
];

/// Language IDs with a grammar.
const IDS: [&str; 17] = [
    "rust",
    "python",
    "javascript",
    "javascriptreact",
    "typescript",
    "typescriptreact",
    "json",
    "jsonc",
    "toml",
    "yaml",
    "markdown",
    "html",
    "css",
    "c",
    "cpp",
    "go",
    "shellscript",
];

/// Symbol queries for grammars without a tags query.
const BASH_SYMBOLS: &str = "(function_definition name: (word) @name) @definition.function";

const CSS_SYMBOLS: &str = "(rule_set (selectors) @name) @definition.rule";

const JSON_SYMBOLS: &str = "(pair key: (string) @name) @definition.key";

const TOML_SYMBOLS: &str = "(table (bare_key) @name) @definition.table
(table (dotted_key) @name) @definition.table
(table_array_element (bare_key) @name) @definition.table";

const YAML_SYMBOLS: &str = "(block_mapping_pair key: (_) @name) @definition.key";

const MARKDOWN_SYMBOLS: &str = "(atx_heading heading_content: (_) @name) @definition.heading
(setext_heading heading_content: (_) @name) @definition.heading";

const HTML_SYMBOLS: &str = "(element (start_tag (tag_name) @name)) @definition.element";

pub struct Grammar {
    language: Language,
    highlights: Query,
    symbols: Option<Query>,
}

/// Whether `id` has a grammar. Loads nothing.
pub fn has_grammar(id: &str) -> bool {
    IDS.contains(&id)
}

/// The grammar for a language ID, loaded and its queries compiled on first use. `None` when
/// there is none or its highlight query does not compile.
pub fn grammar(id: &str) -> Option<&'static Grammar> {
    static GRAMMARS: [OnceLock<Option<Grammar>>; IDS.len()] =
        [const { OnceLock::new() }; IDS.len()];

    let i = IDS.iter().position(|x| *x == id)?;

    GRAMMARS[i].get_or_init(|| load(id)).as_ref()
}

fn load(id: &str) -> Option<Grammar> {
    let (language, highlights, symbols): (Language, String, Option<&str>) = match id {
        "rust" => (
            tree_sitter_rust::LANGUAGE.into(),
            tree_sitter_rust::HIGHLIGHTS_QUERY.into(),
            Some(tree_sitter_rust::TAGS_QUERY),
        ),
        "python" => (
            tree_sitter_python::LANGUAGE.into(),
            tree_sitter_python::HIGHLIGHTS_QUERY.into(),
            Some(tree_sitter_python::TAGS_QUERY),
        ),
        "javascript" | "javascriptreact" => (
            tree_sitter_javascript::LANGUAGE.into(),
            format!(
                "{}\n{}",
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY
            ),
            Some(tree_sitter_javascript::TAGS_QUERY),
        ),
        "typescript" | "typescriptreact" => (
            if id == "typescript" {
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
            } else {
                tree_sitter_typescript::LANGUAGE_TSX.into()
            },
            format!(
                "{}\n{}",
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY
            ),
            Some(tree_sitter_typescript::TAGS_QUERY),
        ),
        "json" | "jsonc" => (
            tree_sitter_json::LANGUAGE.into(),
            tree_sitter_json::HIGHLIGHTS_QUERY.into(),
            Some(JSON_SYMBOLS),
        ),
        "toml" => (
            tree_sitter_toml_ng::LANGUAGE.into(),
            tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into(),
            Some(TOML_SYMBOLS),
        ),
        "yaml" => (
            tree_sitter_yaml::LANGUAGE.into(),
            tree_sitter_yaml::HIGHLIGHTS_QUERY.into(),
            Some(YAML_SYMBOLS),
        ),
        // shortcut: the block grammar only; inline markup (emphasis, code spans, links) needs
        // the inline grammar injected into each paragraph. Add with language injection.
        "markdown" => (
            tree_sitter_md::LANGUAGE.into(),
            tree_sitter_md::HIGHLIGHT_QUERY_BLOCK.into(),
            Some(MARKDOWN_SYMBOLS),
        ),
        "html" => (
            tree_sitter_html::LANGUAGE.into(),
            tree_sitter_html::HIGHLIGHTS_QUERY.into(),
            Some(HTML_SYMBOLS),
        ),
        "css" => (
            tree_sitter_css::LANGUAGE.into(),
            tree_sitter_css::HIGHLIGHTS_QUERY.into(),
            Some(CSS_SYMBOLS),
        ),
        "c" => (
            tree_sitter_c::LANGUAGE.into(),
            tree_sitter_c::HIGHLIGHT_QUERY.into(),
            Some(tree_sitter_c::TAGS_QUERY),
        ),
        "cpp" => (
            tree_sitter_cpp::LANGUAGE.into(),
            format!(
                "{}\n{}",
                tree_sitter_cpp::HIGHLIGHT_QUERY,
                tree_sitter_c::HIGHLIGHT_QUERY
            ),
            Some(tree_sitter_cpp::TAGS_QUERY),
        ),
        "go" => (
            tree_sitter_go::LANGUAGE.into(),
            tree_sitter_go::HIGHLIGHTS_QUERY.into(),
            Some(tree_sitter_go::TAGS_QUERY),
        ),
        "shellscript" => (
            tree_sitter_bash::LANGUAGE.into(),
            tree_sitter_bash::HIGHLIGHT_QUERY.into(),
            Some(BASH_SYMBOLS),
        ),
        _ => return None,
    };

    let highlights = Query::new(&language, &highlights).ok()?;

    let symbols = symbols.and_then(|q| Query::new(&language, q).ok());

    Some(Grammar {
        language,
        highlights,
        symbols,
    })
}

/// A highlighted run of chars, by the capture name of the query (or a bracket scope).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub scope: &'static str,
}

/// A definition for Go to Symbol: its name, kind ("function", "class", ...) and position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    pub line: usize,
    pub col: usize,
}

/// A document's syntax state on the UI thread.
#[derive(Clone, Debug, Default)]
pub struct Syntax {
    language: Option<&'static str>,
    /// The whole file's tree, edited to match the current text. `None` before the first parse
    /// and for large files.
    tree: Option<Tree>,
    /// Edits since the running request took its snapshot, to bring its tree up to date.
    pending: Vec<InputEdit>,
    pending_changes: Vec<ChangeSet>,
    running: bool,
    /// The text changed since the last result.
    dirty: bool,
    /// Changes the request and result belong to; bumped when the text is replaced.
    generation: u64,
    lines: Range<usize>,
    /// Bytes the spans cover, and whether that is less than the lines (see [`REACH`]).
    window: Range<usize>,
    clipped: bool,
    spans: Vec<Span>,
    /// Foldable line ranges `(header, last hidden line)`, from the last full parse.
    folds: Vec<(usize, usize)>,
}

/// A parse and highlight of a snapshot, for a background thread.
pub struct SyntaxRequest {
    text: Rope,
    tree: Option<Tree>,
    language: &'static str,
    lines: Range<usize>,
    /// The bytes to highlight: the lines, within [`REACH`] of the focus.
    bytes: Range<usize>,
    clipped: bool,
    full: bool,
    generation: u64,
}

pub struct SyntaxResult {
    tree: Option<Tree>,
    lines: Range<usize>,
    bytes: Range<usize>,
    clipped: bool,
    spans: Vec<Span>,
    folds: Option<Vec<(usize, usize)>>,
    generation: u64,
    /// A viewport-first result: the full parse follows.
    partial: bool,
}

impl Syntax {
    pub fn new(language: &str) -> Self {
        Self {
            language: IDS.iter().find(|id| **id == language).copied(),
            dirty: true,
            ..Self::default()
        }
    }

    /// Forgets everything, as after the whole text was replaced.
    pub fn reset(&mut self) {
        let language = self.language;

        let generation = self.generation + 1;

        *self = Self {
            language,
            generation,
            dirty: true,
            ..Self::default()
        };
    }

    pub fn set_language(&mut self, id: &str) {
        let language = IDS.iter().find(|x| **x == id).copied();

        if language != self.language {
            self.language = language;

            self.reset();
        }
    }

    pub fn tree(&self) -> Option<&Tree> {
        self.tree.as_ref()
    }

    /// Highlighted runs, sorted and disjoint, in char positions of the current text.
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    pub fn folds(&self) -> &[(usize, usize)] {
        &self.folds
    }

    /// Records `changes` about to be applied to `old`. Cheap: it moves the tree's positions and
    /// the spans, and parsing waits for the next request.
    pub fn edit(&mut self, old: &Rope, changes: &ChangeSet) {
        if self.language.is_none() {
            return;
        }

        // From the last change back, each edit is in the coordinates of the text before.
        for c in changes.changes().iter().rev() {
            let start_byte = old.char_to_byte(c.start);

            let old_end_byte = old.char_to_byte(c.end);

            let start_position = point(old, start_byte);

            let edit = InputEdit {
                start_byte,
                old_end_byte,
                new_end_byte: start_byte + c.text.len(),
                start_position,
                old_end_position: point(old, old_end_byte),
                new_end_position: advance(start_position, &c.text),
            };

            if let Some(tree) = &mut self.tree {
                tree.edit(&edit);
            }

            if self.running {
                self.pending.push(edit);
            }
        }

        if self.running {
            self.pending_changes.push(changes.clone());
        }

        map_spans(&mut self.spans, changes);

        self.dirty = true;
    }

    /// A request when the text changed or the view left the highlighted lines, and none is
    /// running.
    pub fn request(
        &mut self,
        text: &Rope,
        view: Range<usize>,
        focus: usize,
    ) -> Option<SyntaxRequest> {
        let language = self.language?;

        let at = text.char_to_byte(focus.min(text.len_chars()));

        let line_byte = |l: usize| text.line_to_byte(l.min(text.len_lines()));

        // Highlights near the cursor are still in the window, or the window reaches the lines' ends.
        let near = || {
            let (first, last) = (line_byte(self.lines.start), line_byte(self.lines.end));

            self.window.start <= at.saturating_sub(REACH / 2).max(first)
                && at.saturating_add(REACH / 2).min(last) <= self.window.end
        };

        let covered = self.lines.start <= view.start
            && view.end <= self.lines.end
            && (!self.clipped || near());

        if self.running || !self.dirty && covered {
            return None;
        }

        self.running = true;

        self.pending.clear();

        self.pending_changes.clear();

        self.dirty = false;

        let lines = view.start.saturating_sub(MARGIN)..view.end + MARGIN;

        let (first, last) = (line_byte(lines.start), line_byte(lines.end));

        let start = first.max(at.saturating_sub(REACH)).min(last);

        let end = last.min(at.saturating_add(REACH)).max(start);

        Some(SyntaxRequest {
            text: text.clone(),
            tree: self.tree.clone(),
            language,
            lines,
            bytes: start..end,
            clipped: start > first || end < last,
            full: text.len_bytes() <= LARGE_FILE,
            generation: self.generation,
        })
    }

    /// Takes a finished request's result, bringing it up to date with the edits made since.
    pub fn apply(&mut self, result: SyntaxResult) {
        if result.generation != self.generation {
            return;
        }

        let mut spans = result.spans;

        for changes in &self.pending_changes {
            map_spans(&mut spans, changes);
        }

        self.spans = spans;

        self.lines = result.lines;

        self.window = result.bytes;

        self.clipped = result.clipped;

        if let Some(mut tree) = result.tree {
            for edit in &self.pending {
                tree.edit(edit);
            }

            self.tree = Some(tree);
        }

        if let Some(folds) = result.folds {
            self.folds = folds;
        }

        if result.partial {
            return;
        }

        self.running = false;

        self.dirty |= !self.pending.is_empty();

        self.pending.clear();

        self.pending_changes.clear();
    }
}

impl SyntaxRequest {
    /// Parses (incrementally when there is a tree) and highlights the lines around the view.
    /// A viewport-first result goes to `partial` before a long first parse.
    pub fn run(self, partial: &dyn Fn(SyntaxResult)) -> SyntaxResult {
        let lines =
            self.lines.start.min(self.text.len_lines())..self.lines.end.min(self.text.len_lines());

        let generation = self.generation;

        let (bytes, clipped) = (self.bytes.clone(), self.clipped);

        let empty = |lines: Range<usize>| SyntaxResult {
            tree: None,
            lines,
            bytes: bytes.clone(),
            clipped,
            spans: Vec::new(),
            folds: None,
            generation,
            partial: false,
        };

        let Some(grammar) = grammar(self.language) else {
            return empty(lines);
        };

        let text = &self.text;

        if !self.full || self.tree.is_none() && text.len_bytes() > VIEWPORT_FIRST {
            let window = parse_window(grammar, text, bytes.clone())
                .map(|tree| highlight(grammar, &tree, text, bytes.clone()))
                .unwrap_or_default();

            let result = SyntaxResult {
                spans: window,
                partial: self.full,
                ..empty(lines.clone())
            };

            if !self.full {
                return result;
            }

            partial(result);
        }

        let Some(tree) = parse(grammar, text, self.tree.as_ref(), None) else {
            return empty(0..0);
        };

        SyntaxResult {
            spans: highlight(grammar, &tree, text, bytes.clone()),
            folds: Some(folds(&tree)),
            tree: Some(tree),
            ..empty(lines)
        }
    }
}

/// Bytes of the rope from `byte`, for the parser.
fn parse(
    grammar: &Grammar,
    text: &Rope,
    old: Option<&Tree>,
    range: Option<tree_sitter::Range>,
) -> Option<Tree> {
    let mut parser = Parser::new();

    parser.set_language(&grammar.language).ok()?;

    if let Some(range) = range {
        parser.set_included_ranges(&[range]).ok()?;
    }

    let len = text.len_bytes();

    let mut read = |byte: usize, _: Point| -> &[u8] {
        if byte >= len {
            return &[];
        }

        let (chunk, chunk_start, _, _) = text.chunk_at_byte(byte);

        &chunk.as_bytes()[byte - chunk_start..]
    };

    parser.parse_with_options(&mut read, old, None)
}

/// Parses only `bytes`, for a quick look at a large file.
fn parse_window(grammar: &Grammar, text: &Rope, bytes: Range<usize>) -> Option<Tree> {
    let (start_byte, end_byte) = (bytes.start, bytes.end);

    let range = tree_sitter::Range {
        start_byte,
        end_byte,
        start_point: point(text, start_byte),
        end_point: point(text, end_byte),
    };

    parse(grammar, text, None, Some(range))
}

fn point(text: &Rope, byte: usize) -> Point {
    let row = text.byte_to_line(byte);

    Point::new(row, byte - text.line_to_byte(row))
}

/// Where `start` ends up after inserting `s` there.
fn advance(start: Point, s: &str) -> Point {
    match s.rfind('\n') {
        Some(last) => Point::new(start.row + s.matches('\n').count(), s.len() - last - 1),
        None => Point::new(start.row, start.column + s.len()),
    }
}

fn map_spans(spans: &mut Vec<Span>, changes: &ChangeSet) {
    for s in spans.iter_mut() {
        s.start = changes.map(s.start, Assoc::After);

        s.end = changes.map(s.end, Assoc::Before);
    }

    spans.retain(|s| s.start < s.end);
}

/// Node text from the rope, for query predicates.
struct RopeText<'a>(&'a Rope);

impl<'a> TextProvider<&'a [u8]> for RopeText<'a> {
    type I = std::iter::Map<ropey::iter::Chunks<'a>, fn(&'a str) -> &'a [u8]>;

    fn text(&mut self, node: Node) -> Self::I {
        let end = node.end_byte().min(self.0.len_bytes());

        let start = node.start_byte().min(end);

        self.0
            .byte_slice(start..end)
            .chunks()
            .map(str::as_bytes as fn(&'a str) -> &'a [u8])
    }
}

/// Highlight spans for `bytes`: query captures painted outer to inner (and, for one node, the
/// first pattern last so it wins), then bracket pair colours.
fn highlight(
    grammar: &'static Grammar,
    tree: &Tree,
    text: &Rope,
    bytes: Range<usize>,
) -> Vec<Span> {
    let (start, end) = (bytes.start, bytes.end.min(text.len_bytes()));

    if start >= end {
        return Vec::new();
    }

    let names = grammar.highlights.capture_names();

    let mut found = Vec::new();

    let mut cursor = QueryCursor::new();

    cursor.set_byte_range(start..end);

    let mut captures = cursor.captures(&grammar.highlights, tree.root_node(), RopeText(text));

    while let Some((m, i)) = captures.next() {
        let c = m.captures()[*i];

        let name = names[c.index as usize];

        if name.starts_with('_') || name == "spell" || name == "none" {
            continue;
        }

        found.push((
            c.node.start_byte().max(start),
            c.node.end_byte().min(end),
            m.pattern_index,
            name,
        ));
    }

    found.sort_by_key(|&(s, e, p, _)| (s, std::cmp::Reverse(e), std::cmp::Reverse(p)));

    let mut paint: Vec<Option<&'static str>> = vec![None; end - start];

    for (s, e, _, name) in found {
        if s < e {
            paint[s - start..e - start].fill(Some(name));
        }
    }

    for (byte, level) in brackets(tree, start..end) {
        if (start..end).contains(&byte) {
            paint[byte - start] = Some(BRACKET_SCOPES[level % BRACKET_SCOPES.len()]);
        }
    }

    // Runs of equal scope become spans, in chars.
    let mut spans = Vec::new();

    let mut i = 0;

    while i < paint.len() {
        let scope = paint[i];

        let mut j = i + 1;

        while j < paint.len() && paint[j] == scope {
            j += 1;
        }

        if let Some(scope) = scope {
            spans.push(Span {
                start: text.byte_to_char(start + i),
                end: text.byte_to_char(start + j),
                scope,
            });
        }

        i = j;
    }

    spans
}

/// A node whose first and last children are a matching bracket pair.
fn is_pair(node: Node) -> bool {
    let n = node.child_count();

    if n < 2 {
        return false;
    }

    let (Some(first), Some(last)) = (node.child(0), node.child(n - 1)) else {
        return false;
    };

    OPEN.iter()
        .position(|o| *o == first.kind())
        .is_some_and(|i| CLOSE[i] == last.kind())
}

/// Bracket tokens among `node`'s direct children, matched with a stack: for each child index,
/// the nesting depth inside `node` and the partner's index. Unmatched brackets are left out.
fn child_brackets(node: Node) -> Vec<(u32, usize, u32)> {
    let mut out = Vec::new();

    let mut open: Vec<(u32, usize)> = Vec::new();

    for i in 0..node.child_count() {
        let Some(child) = node.child(i) else {
            continue;
        };

        if child.child_count() != 0 {
            continue;
        }

        let kind = child.kind();

        if let Some(k) = OPEN.iter().position(|o| *o == kind) {
            open.push((i, k));
        } else if let Some(k) = CLOSE.iter().position(|c| *c == kind)
            && open.last().is_some_and(|&(_, ok)| ok == k)
            && let Some((o, _)) = open.pop()
        {
            out.push((o, open.len(), i));

            out.push((i, open.len(), o));
        }
    }

    out
}

/// Bracket tokens in `range` with their nesting level (0 outermost).
fn brackets(tree: &Tree, range: Range<usize>) -> Vec<(usize, usize)> {
    let mut out = Vec::new();

    let mut stack = vec![(tree.root_node(), 0usize)];

    while let Some((node, above)) = stack.pop() {
        let pairs = child_brackets(node);

        // Depth inside `node` for every child: brackets open before it and not yet closed.
        let mut depth = 0;

        for i in 0..node.child_count() {
            let Some(child) = node.child(i) else {
                continue;
            };

            let bracket = pairs.iter().find(|p| p.0 == i);

            let is_close = bracket.is_some_and(|&(_, _, partner)| partner < i);

            if is_close {
                depth -= 1;
            }

            let visible = child.end_byte() > range.start && child.start_byte() < range.end;

            if let Some(&(_, d, _)) = bracket {
                if visible {
                    out.push((child.start_byte(), above + d));
                }
            } else if visible && child.child_count() != 0 {
                stack.push((child, above + depth));
            }

            if bracket.is_some() && !is_close {
                depth += 1;
            }
        }
    }

    out
}

/// Foldable line ranges `(header, last hidden line)`, one per header line (the largest).
fn folds(tree: &Tree) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();

    let mut cursor = tree.walk();

    loop {
        let node = cursor.node();

        if let Some(range) = fold_range(node) {
            out.push(range);
        }

        if cursor.goto_first_child() {
            continue;
        }

        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                out.sort_by_key(|&(h, e)| (h, std::cmp::Reverse(e)));

                out.dedup_by_key(|r| r.0);

                return out;
            }
        }
    }
}

fn fold_range(node: Node) -> Option<(usize, usize)> {
    let start = node.start_position();

    let end = node.end_position();

    if end.row <= start.row {
        return None;
    }

    let kind = node.kind();

    let pair = is_pair(node);

    let foldable =
        pair || FOLD_KINDS.contains(&kind) || kind.ends_with("comment") && node.child_count() == 0;

    if !foldable {
        return None;
    }

    // A Python block starts on the line after its header.
    let header = match (kind, node.parent()) {
        ("block", Some(parent)) => parent.start_position().row,
        _ => start.row,
    };

    // The closing bracket's (or tag's) line stays visible; so does a line the node only reaches.
    let last_line = if pair || kind == "element" {
        node.child(node.child_count() - 1)?
            .start_position()
            .row
            .checked_sub(1)?
    } else if end.column == 0 {
        end.row - 1
    } else {
        end.row
    };

    (last_line > header).then_some((header, last_line))
}

/// The bracket matching the one at or just before `pos` (chars), VS Code's
/// `editor.action.jumpToBracket` target: `(bracket, partner)` char positions.
pub fn matching_bracket(tree: &Tree, text: &Rope, pos: usize) -> Option<(usize, usize)> {
    let len = text.len_chars();

    for at in [pos, pos.wrapping_sub(1)] {
        if at >= len {
            continue;
        }

        let byte = text.char_to_byte(at);

        let node = tree.root_node().descendant_for_byte_range(byte, byte + 1)?;

        let kind = node.kind();

        if node.child_count() != 0 || !(OPEN.contains(&kind) || CLOSE.contains(&kind)) {
            continue;
        }

        let parent = node.parent()?;

        let index = (0..parent.child_count())
            .find(|&i| parent.child(i).is_some_and(|c| c.id() == node.id()))?;

        let Some(partner) = child_brackets(parent)
            .into_iter()
            .find(|p| p.0 == index)
            .and_then(|p| parent.child(p.2))
        else {
            continue;
        };

        return Some((at, text.byte_to_char(partner.start_byte())));
    }

    None
}

/// The innermost bracket pair around `pos` (chars): `(open, close)` char positions.
pub fn enclosing_bracket(tree: &Tree, text: &Rope, pos: usize) -> Option<(usize, usize)> {
    let byte = text.char_to_byte(pos.min(text.len_chars()));

    let mut node = tree.root_node().descendant_for_byte_range(byte, byte)?;

    loop {
        for (open, _, close) in child_brackets(node) {
            let (Some(o), Some(c)) = (node.child(open), node.child(close)) else {
                continue;
            };

            if open < close && o.end_byte() <= byte && byte <= c.start_byte() {
                return Some((
                    text.byte_to_char(o.start_byte()),
                    text.byte_to_char(c.start_byte()),
                ));
            }
        }

        node = node.parent()?;
    }
}

/// The smallest node strictly containing `start..end` (chars), for syntax-aware expand
/// selection. Returns its char range.
pub fn enclosing_node(
    tree: &Tree,
    text: &Rope,
    start: usize,
    end: usize,
) -> Option<(usize, usize)> {
    let (s, e) = (text.char_to_byte(start), text.char_to_byte(end));

    let mut node = tree.root_node().descendant_for_byte_range(s, e)?;

    while node.start_byte() == s && node.end_byte() == e
        || node.start_byte() > s
        || node.end_byte() < e
    {
        node = node.parent()?;
    }

    Some((
        text.byte_to_char(node.start_byte()),
        text.byte_to_char(node.end_byte().min(text.len_bytes())),
    ))
}

/// Definitions in the file, in order, for Go to Symbol. Meant for a background thread.
pub fn symbols(language: &str, tree: &Tree, text: &Rope) -> Vec<Symbol> {
    let Some(query) = grammar(language).and_then(|g| g.symbols.as_ref()) else {
        return Vec::new();
    };

    let names = query.capture_names();

    let mut out = Vec::new();

    let mut cursor = QueryCursor::new();

    let mut matches = cursor.matches(query, tree.root_node(), RopeText(text));

    while let Some(m) = matches.next() {
        let mut name = None;

        let mut kind = None;

        for c in m.captures() {
            let capture = names[c.index as usize];

            if capture == "name" {
                name = Some(c.node);
            } else if let Some(k) = capture.strip_prefix("definition.") {
                kind = Some(k);
            }
        }

        let (Some(node), Some(kind)) = (name, kind) else {
            continue;
        };

        let start = text.byte_to_char(node.start_byte());

        let end = text.byte_to_char(node.end_byte().min(text.len_bytes()));

        let line = text.char_to_line(start);

        let name: String = text.slice(start..end).chars().take(200).collect();

        out.push(Symbol {
            name: name.split_whitespace().collect::<Vec<_>>().join(" "),
            kind: kind.to_string(),
            line,
            col: start - text.line_to_char(line),
        });
    }

    out.sort_by_key(|s| (s.line, s.col));

    out.dedup_by(|a, b| a.line == b.line && a.col == b.col);

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::Change;

    fn parsed(language: &str, text: &str) -> (Rope, Tree) {
        let rope = Rope::from_str(text);

        let tree = parse(grammar(language).unwrap(), &rope, None, None).unwrap();

        (rope, tree)
    }

    #[test]
    fn every_grammar_and_query_loads() {
        for id in IDS {
            let g = grammar(id).unwrap_or_else(|| panic!("{id} highlight query"));

            assert!(g.symbols.is_some(), "{id} symbol query");
        }
    }

    #[test]
    fn highlights_rust() {
        let text = "fn main() {\n    let x = \"s\"; // c\n}\n";

        let (rope, tree) = parsed("rust", text);

        let spans = highlight(grammar("rust").unwrap(), &tree, &rope, 0..rope.len_bytes());

        let scope_of = |s: &str| {
            let at = text.find(s).unwrap();

            spans
                .iter()
                .find(|sp| sp.start <= at && at < sp.end)
                .map(|sp| sp.scope)
        };

        assert_eq!(scope_of("fn"), Some("keyword"));

        assert_eq!(scope_of("main"), Some("function"));

        assert_eq!(scope_of("\"s\""), Some("string"));

        assert_eq!(scope_of("// c"), Some("comment"));

        assert_eq!(scope_of("{"), Some("bracket.1"));

        assert_eq!(scope_of("("), Some("bracket.1"));
    }

    #[test]
    fn bracket_levels_nest() {
        let text = "f(a[b{c}])";

        let (rope, tree) = parsed("javascript", text);

        let levels: Vec<(char, usize)> = brackets(&tree, 0..text.len())
            .into_iter()
            .map(|(b, l)| (rope.char(b), l))
            .collect();

        let mut sorted = levels.clone();

        sorted.sort_by_key(|&(c, _)| text.find(c));

        assert_eq!(
            sorted,
            [('(', 0), ('[', 1), ('{', 2), ('}', 2), (']', 1), (')', 0)]
        );
    }

    #[test]
    fn incremental_edits_keep_the_tree_in_step() {
        let mut syntax = Syntax::new("rust");

        let mut rope = Rope::from_str("fn a() {}\n");

        let request = syntax.request(&rope, 0..1, 0).unwrap();

        syntax.apply(request.run(&|_| {}));

        // Typed while no request runs: the tree moves with the text.
        let changes = ChangeSet::new(vec![Change {
            start: 0,
            end: 0,
            text: "\n\n".into(),
        }]);

        syntax.edit(&rope, &changes);

        changes.apply(&mut rope);

        let request = syntax.request(&rope, 0..3, 0).unwrap();

        // Typed while the request runs: its result is brought up to date.
        let changes = ChangeSet::new(vec![Change {
            start: 0,
            end: 0,
            text: "//x\n".into(),
        }]);

        syntax.edit(&rope, &changes);

        changes.apply(&mut rope);

        syntax.apply(request.run(&|_| {}));

        assert!(syntax.dirty, "the late edit asks for another parse");

        let request = syntax.request(&rope, 0..5, 0).unwrap();

        syntax.apply(request.run(&|_| {}));

        let fresh = parse(grammar("rust").unwrap(), &rope, None, None).unwrap();

        assert_eq!(
            syntax.tree().unwrap().root_node().to_sexp(),
            fresh.root_node().to_sexp()
        );

        let fn_at = rope.to_string().find("fn").unwrap();

        assert!(
            syntax
                .spans()
                .iter()
                .any(|s| s.start == fn_at && s.scope == "keyword"),
            "{:?}",
            syntax.spans()
        );
    }

    #[test]
    fn large_files_highlight_only_the_window() {
        let line = "let x = 1;\n";

        let text = line.repeat(LARGE_FILE / line.len() + 10);

        let mut syntax = Syntax::new("javascript");

        let rope = Rope::from_str(&text);

        let request = syntax.request(&rope, 5000..5010, 0).unwrap();

        syntax.apply(request.run(&|_| {}));

        assert!(syntax.tree().is_none());

        let at = rope.line_to_char(5005);

        assert!(
            syntax
                .spans()
                .iter()
                .any(|s| s.start == at && s.scope == "keyword")
        );

        assert!(
            syntax
                .spans()
                .iter()
                .all(|s| s.start >= rope.line_to_char(4900))
        );
    }

    #[test]
    fn folds_jump_to_bracket_and_enclosing_nodes() {
        let text = "fn a() {\n    if x {\n        y();\n    }\n}\n";

        let (rope, tree) = parsed("rust", text);

        assert_eq!(folds(&tree), [(0, 3), (1, 2)]);

        let open = text.find('{').unwrap();

        let close = text.rfind('}').unwrap();

        assert_eq!(matching_bracket(&tree, &rope, open), Some((open, close)));

        assert_eq!(
            matching_bracket(&tree, &rope, close + 1),
            Some((close, open))
        );

        let y = text.find('y').unwrap();

        let inner = text.find("    }").unwrap() + 4;

        assert_eq!(
            enclosing_bracket(&tree, &rope, y),
            Some((text.find("x {").unwrap() + 2, inner))
        );

        // `y` grows to the call, then to the statement, ...
        assert_eq!(enclosing_node(&tree, &rope, y, y + 1), Some((y, y + 3)));

        let py = "def f():\n    a = 1\n    b = 2\n";

        let (_, tree) = parsed("python", py);

        assert_eq!(folds(&tree), [(0, 2)]);
    }

    #[test]
    fn symbols_from_tags_queries() {
        let text = "struct S;\nfn main() {}\nimpl S { fn m(&self) {} }\n";

        let (rope, tree) = parsed("rust", text);

        let names: Vec<(String, String, usize)> = symbols("rust", &tree, &rope)
            .into_iter()
            .map(|s| (s.name, s.kind, s.line))
            .collect();

        assert!(
            names.contains(&("S".into(), "class".into(), 0)),
            "{names:?}"
        );

        assert!(
            names.contains(&("main".into(), "function".into(), 1)),
            "{names:?}"
        );

        assert!(
            names.iter().any(|(n, _, l)| n == "m" && *l == 2),
            "{names:?}"
        );

        let md = "# Title\n\ntext\n\n## Part\n";

        let (rope, tree) = parsed("markdown", md);

        let names: Vec<String> = symbols("markdown", &tree, &rope)
            .into_iter()
            .map(|s| s.name)
            .collect();

        assert_eq!(names, ["Title", "Part"]);
    }
}
