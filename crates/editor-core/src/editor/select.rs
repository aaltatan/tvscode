//! Multi-cursor and selection commands. Searches run off the UI thread as `SearchRequest`s.

use ropey::Rope;

use super::Editor;
use crate::search::{self, Query};
use crate::selection::{Range, Selection};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchKind {
    /// `Ctrl+D`: add the next match.
    AddNext,
    /// `Ctrl+K Ctrl+D`: replace the last added selection with the next match.
    MoveNext,
    /// `Ctrl+Shift+L`: select every match.
    SelectAll,
    /// The find widget's next or previous match, replacing the selection.
    Next,
    Prev,
}

/// A search for a multi-cursor command, on a snapshot of the text.
#[derive(Clone, Debug)]
pub struct SearchRequest {
    text: Rope,
    query: Query,
    from: usize,
    kind: SearchKind,
    version: u64,
}

#[derive(Clone, Debug)]
pub struct SearchResult {
    query: Query,
    kind: SearchKind,
    version: u64,
    matches: Vec<(usize, usize)>,
}

impl SearchRequest {
    /// Runs the search. Meant for a background thread.
    pub fn run(self) -> SearchResult {
        let matches = match self.kind {
            SearchKind::SelectAll => search::find_all(&self.text, &self.query),
            SearchKind::Prev => search::find_prev(&self.text, &self.query, self.from)
                .into_iter()
                .collect(),
            _ => search::find_next(&self.text, &self.query, self.from)
                .into_iter()
                .collect(),
        };

        SearchResult {
            query: self.query,
            kind: self.kind,
            version: self.version,
            matches,
        }
    }
}

impl Editor {
    /// `editor.action.addSelectionToNextFindMatch`. Empty selections first expand to their words
    /// and start a whole-word, case-sensitive session; later presses search for the next match.
    pub fn add_next_match(&mut self) {
        self.request_next_match(SearchKind::AddNext);
    }

    /// `editor.action.moveSelectionToNextFindMatch`.
    pub fn move_to_next_match(&mut self) {
        self.request_next_match(SearchKind::MoveNext);
    }

    fn request_next_match(&mut self, kind: SearchKind) {
        if self.selection.ranges().iter().any(Range::is_empty) {
            let session = self.session_query();

            self.expand_empty_to_words();

            self.find_session = session;

            return;
        }

        let query = self.find_session.clone().or_else(|| self.session_query());

        if let Some(query) = query {
            self.request = Some(SearchRequest {
                text: self.text().clone(),
                query,
                from: self.selection.primary().end(),
                kind,
                version: self.version(),
            });
        }
    }

    /// Asks for the find widget's next (or previous) match, searched off the UI thread.
    pub fn find_request(&mut self, query: Query, forward: bool) {
        let primary = self.selection.primary();

        self.request = Some(SearchRequest {
            text: self.text().clone(),
            query,
            from: if forward {
                primary.end()
            } else {
                primary.start()
            },
            kind: if forward {
                SearchKind::Next
            } else {
                SearchKind::Prev
            },
            version: self.version(),
        });
    }

    /// What the find widget starts with: the selection when it is on one line, else the word
    /// at the cursor (VS Code's `seedSearchStringFromSelection: always`).
    pub fn search_seed(&self) -> Option<String> {
        let primary = self.selection.primary();

        if primary.is_empty() {
            let (start, end) = self.word_range(primary.head)?;

            return Some(self.text().slice(start..end).to_string());
        }

        let text = self
            .text()
            .slice(primary.start()..primary.end())
            .to_string();

        (!text.contains(['\n', '\r'])).then_some(text)
    }

    /// `editor.action.selectHighlights`.
    pub fn select_all_matches(&mut self) {
        let query = self.find_session.clone().or_else(|| self.session_query());

        if let Some(query) = query {
            self.request = Some(SearchRequest {
                text: self.text().clone(),
                query,
                from: 0,
                kind: SearchKind::SelectAll,
                version: self.version(),
            });
        }
    }

    /// The query from the primary selection: its text, or the word at an empty cursor
    /// (then whole word and case sensitive, as in VS Code).
    fn session_query(&self) -> Option<Query> {
        let primary = self.selection.primary();

        if primary.is_empty() {
            let (start, end) = self.word_range(primary.head)?;

            return Some(Query::literal(
                self.text().slice(start..end).to_string(),
                true,
                true,
            ));
        }

        Some(Query::literal(
            self.text()
                .slice(primary.start()..primary.end())
                .to_string(),
            false,
            false,
        ))
    }

    fn expand_empty_to_words(&mut self) {
        let ranges = self
            .selection
            .ranges()
            .iter()
            .map(|r| match (r.is_empty(), self.word_range(r.head)) {
                (true, Some((start, end))) => Range::new(start, end),
                _ => *r,
            })
            .collect();

        self.select(Selection::new(ranges, self.selection.primary_index()));
    }

    /// Applies a finished search, unless the text changed meanwhile.
    pub fn apply_search(&mut self, result: SearchResult) {
        if result.version != self.version() || result.matches.is_empty() {
            return;
        }

        let mut ranges: Vec<Range> = self.selection.ranges().to_vec();

        let primary = self.selection.primary();

        if matches!(result.kind, SearchKind::Next | SearchKind::Prev) {
            let (start, end) = result.matches[0];

            self.select(Selection::new(vec![Range::new(start, end)], 0));

            return;
        }

        let new_primary = match result.kind {
            SearchKind::AddNext | SearchKind::MoveNext => {
                let (start, end) = result.matches[0];

                if result.kind == SearchKind::MoveNext {
                    ranges.retain(|r| *r != primary);
                }

                ranges.push(Range::new(start, end));

                ranges.len() - 1
            }
            SearchKind::Next | SearchKind::Prev | SearchKind::SelectAll => {
                ranges = result
                    .matches
                    .iter()
                    .map(|&(start, end)| Range::new(start, end))
                    .collect();

                ranges
                    .iter()
                    .position(|r| r.start() <= primary.start() && primary.start() <= r.end())
                    .unwrap_or(0)
            }
        };

        self.select(Selection::new(ranges, new_primary));

        self.find_session = Some(result.query);
    }

    /// `editor.action.insertCursorAbove` and `insertCursorBelow`, at the same visual column.
    pub fn insert_cursor(&mut self, below: bool) {
        let step = if below { 1 } else { -1 };

        let mut ranges: Vec<Range> = self.selection.ranges().to_vec();

        let mut primary = self.selection.primary_index();

        for (i, r) in self.selection.ranges().iter().enumerate() {
            let line = self.line_of(r.head) as isize + step;

            if line < 0 || line as usize > self.last_line() {
                continue;
            }

            let (head, goal) = self.vertical(&Range::cursor(r.head), step, true);

            if i == self.selection.primary_index() {
                primary = ranges.len();
            }

            ranges.push(Range {
                anchor: head,
                head,
                goal,
            });
        }

        self.select(Selection::new(ranges, primary));
    }

    /// `editor.action.insertCursorAtEndOfEachLineSelected`.
    pub fn cursors_at_line_ends(&mut self) {
        let mut ranges = Vec::new();

        for r in self.selection.ranges() {
            if r.is_empty() {
                ranges.push(*r);

                continue;
            }

            let first = self.line_of(r.start());

            let mut last = self.line_of(r.end());

            if last > first && r.end() == self.line_start(last) {
                last -= 1;
            }

            for line in first..=last {
                ranges.push(Range::cursor(self.line_end(line)));
            }
        }

        let primary = ranges.len().saturating_sub(1);

        self.select(Selection::new(ranges, primary));
    }

    /// `expandLineSelection`: selects whole lines; repeating extends by the next line.
    pub fn select_line(&mut self) {
        let len = self.text().len_chars();

        let ranges = self
            .selection
            .ranges()
            .iter()
            .map(|r| {
                let first = self.line_of(r.start());

                // A selection of whole lines ends at the next line's start, so this also extends it.
                let end_line = self.line_of(r.end()) + 1;

                let end = if end_line > self.last_line() {
                    len
                } else {
                    self.line_start(end_line)
                };

                Range::new(self.line_start(first), end)
            })
            .collect();

        self.select(Selection::new(ranges, self.selection.primary_index()));
    }

    /// `editor.action.smartSelect.expand`: the word, then syntax nodes, lines and the document.
    pub fn expand_selection(&mut self) {
        let mut stack = std::mem::take(&mut self.expand_stack);

        stack.push(self.selection.clone());

        let len = self.text().len_chars();

        let ranges = self
            .selection
            .ranges()
            .iter()
            .map(|r| {
                let line = self.line_of(r.start());

                let line_range = (self.line_start(line), self.line_end(line));

                let word = self.word_range(r.head);

                let current = (r.start(), r.end());

                let node = self.syntax.tree().and_then(|t| {
                    crate::syntax::enclosing_node(t, self.text(), current.0, current.1)
                });

                // The smallest of the word, the syntax node, the line and the document.
                let next = [word, node, Some(line_range), Some((0, len))]
                    .into_iter()
                    .flatten()
                    .filter(|&(s, e)| s <= current.0 && current.1 <= e && (s, e) != current)
                    .min_by_key(|&(s, e)| e - s)
                    .unwrap_or((0, len));

                Range::new(next.0, next.1)
            })
            .collect();

        self.select(Selection::new(ranges, self.selection.primary_index()));

        self.expand_stack = stack;
    }

    /// `editor.action.smartSelect.shrink`: back to the selection before the last expand.
    pub fn shrink_selection(&mut self) {
        let mut stack = std::mem::take(&mut self.expand_stack);

        if let Some(previous) = stack.pop() {
            self.select(previous);
        }

        self.expand_stack = stack;
    }

    /// `removeSecondaryCursors`: keeps the primary selection.
    pub fn remove_secondary_cursors(&mut self) {
        let primary = self.selection.primary();

        self.select(Selection::new(vec![primary], 0));
    }

    /// `cancelSelection`: collapses every selection to its cursor.
    pub fn cancel_selection(&mut self) {
        let ranges = self
            .selection
            .ranges()
            .iter()
            .map(|r| Range::cursor(r.head))
            .collect();

        self.select(Selection::new(ranges, self.selection.primary_index()));
    }

    /// Runs a pending search here, for tests and callers without threads.
    #[cfg(test)]
    pub(crate) fn run_search_now(&mut self) {
        if let Some(request) = self.take_search() {
            self.apply_search(request.run());
        }
    }
}
