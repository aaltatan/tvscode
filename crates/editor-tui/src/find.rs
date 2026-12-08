//! The find widget's state: its inputs and options, and the matches of the last search, which
//! runs on a background thread so a huge file never blocks typing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use editor_core::search::Query;
use editor_core::{Buffer, Editor, Range, Selection};

use crate::tabs::DocId;

/// Matches counted before showing "N+", as VS Code does.
pub const MATCH_LIMIT: usize = 19_999;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Find,
    Replace,
}

/// A search the matches belong to: the document, its text version and the query.
type Key = (DocId, u64, Query);

pub struct FindWidget {
    pub visible: bool,
    pub find: Editor,
    pub replace: Editor,
    pub replace_visible: bool,
    /// The focused input, or `None` while the editor text has focus.
    pub field: Option<Field>,
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
    pub preserve_case: bool,
    /// Sorted char ranges, at most `MATCH_LIMIT`.
    pub matches: Vec<(usize, usize)>,
    /// False when there are more matches than were kept.
    pub complete: bool,
    pub error: Option<String>,
    results_for: Option<Key>,
    running: Option<Key>,
    cancel: Arc<AtomicBool>,
    /// When the results arrive, select the first match from here (find as you type).
    pub reveal_from: Option<usize>,
}

impl Default for FindWidget {
    fn default() -> Self {
        Self {
            visible: false,
            find: input(""),
            replace: input(""),
            replace_visible: false,
            field: None,
            match_case: false,
            whole_word: false,
            regex: false,
            preserve_case: false,
            matches: Vec::new(),
            complete: true,
            error: None,
            results_for: None,
            running: None,
            cancel: Arc::new(AtomicBool::new(false)),
            reveal_from: None,
        }
    }
}

/// A one-line input holding `text`, all selected.
pub fn input(text: &str) -> Editor {
    let mut editor = Editor::new(Buffer::from_text(text));

    editor.set_selection(Selection::new(vec![Range::new(0, text.chars().count())], 0));

    editor
}

fn one_line(editor: &Editor) -> String {
    editor.text().to_string().replace(['\r', '\n'], "")
}

impl FindWidget {
    pub fn query(&self) -> Query {
        Query {
            text: one_line(&self.find),
            match_case: self.match_case,
            whole_word: self.whole_word,
            regex: self.regex,
        }
    }

    pub fn replace_text(&self) -> String {
        one_line(&self.replace)
    }

    /// Puts `text` in the find input, selected.
    pub fn seed(&mut self, text: &str) {
        self.find = input(text);
    }

    /// The search to start for this document and version, if the matches are not for them
    /// already and no such search is running. Cancels any other running search.
    pub fn needs_search(&mut self, doc: DocId, version: u64) -> Option<(Query, Arc<AtomicBool>)> {
        let query = self.query();

        let key = (doc, version, query.clone());

        if self.results_for.as_ref() == Some(&key) || self.running.as_ref() == Some(&key) {
            return None;
        }

        self.cancel.store(true, Ordering::Relaxed);

        // Only a regex can be invalid; compiling here is wasted work on every keystroke otherwise.
        self.error = (query.regex && !query.text.is_empty())
            .then(|| query.compile().err())
            .flatten();

        if query.text.is_empty() || self.error.is_some() {
            self.matches.clear();

            self.complete = true;

            self.results_for = Some(key);

            self.running = None;

            return None;
        }

        self.cancel = Arc::new(AtomicBool::new(false));

        self.running = Some(key);

        Some((query, Arc::clone(&self.cancel)))
    }

    /// Takes in finished search results, unless a newer search replaced that one.
    pub fn found(
        &mut self,
        doc: DocId,
        version: u64,
        query: Query,
        result: Option<(Vec<(usize, usize)>, bool)>,
    ) -> bool {
        let key = (doc, version, query);

        let Some(result) = result.filter(|_| self.running.as_ref() == Some(&key)) else {
            return false;
        };

        self.running = None;

        (self.matches, self.complete) = result;

        self.results_for = Some(key);

        true
    }

    /// The matches, when they are for this document and version.
    pub fn matches_for(&self, doc: DocId, version: u64) -> Option<&[(usize, usize)]> {
        match &self.results_for {
            Some((d, v, q)) if *d == doc && *v == version && *q == self.query() => {
                Some(&self.matches)
            }
            _ => None,
        }
    }

    pub fn searching(&self) -> bool {
        self.running.is_some()
    }

    /// "3 of 10", "? of 10" when the selection is not a match, or "No results".
    pub fn count_label(&self, doc: DocId, version: u64, selected: (usize, usize)) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }

        if self.find.text().len_chars() == 0 {
            return "No results".into();
        }

        let Some(matches) = self.matches_for(doc, version) else {
            return "…".into();
        };

        if matches.is_empty() {
            return "No results".into();
        }

        let total = if self.complete {
            matches.len().to_string()
        } else {
            format!("{}+", matches.len())
        };

        match matches.binary_search(&selected) {
            Ok(i) => format!("{} of {total}", i + 1),
            Err(_) => format!("? of {total}"),
        }
    }

    /// The next match after `selected` (or the previous one before it), wrapping. `None` when
    /// the list cannot tell: no results yet, or the answer lies beyond the matches kept.
    pub fn step(&self, selected: (usize, usize), forward: bool) -> Option<(usize, usize)> {
        let matches = &self.matches;

        if matches.is_empty() {
            return None;
        }

        if forward {
            let i = matches.partition_point(|m| m.0 < selected.1 || *m == selected);

            match matches.get(i) {
                Some(m) => Some(*m),
                None if self.complete => matches.first().copied(),
                None => None,
            }
        } else {
            let i = matches.partition_point(|m| m.0 < selected.0);

            match i.checked_sub(1) {
                Some(i) => Some(matches[i]),
                None if self.complete => matches.last().copied(),
                None => None,
            }
        }
    }

    /// The first match at or after `pos`, wrapping, for find as you type.
    pub fn first_from(&self, pos: usize) -> Option<(usize, usize)> {
        let i = self.matches.partition_point(|m| m.0 < pos);

        self.matches.get(i).or(self.matches.first()).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget(text: &str, matches: Vec<(usize, usize)>, complete: bool) -> FindWidget {
        let mut w = FindWidget::default();

        w.seed(text);

        let (query, _) = w.needs_search(1, 7).unwrap();

        assert!(w.found(1, 7, query, Some((matches, complete))));

        w
    }

    #[test]
    fn count_and_steps() {
        let w = widget("ab", vec![(0, 2), (5, 7), (9, 11)], true);

        assert_eq!(w.count_label(1, 7, (5, 7)), "2 of 3");

        assert_eq!(w.count_label(1, 7, (3, 3)), "? of 3");

        assert_eq!(w.count_label(1, 8, (5, 7)), "…", "the text changed");

        assert_eq!(w.step((5, 7), true), Some((9, 11)));

        assert_eq!(w.step((9, 11), true), Some((0, 2)), "wraps");

        assert_eq!(w.step((3, 3), false), Some((0, 2)));

        assert_eq!(w.step((0, 2), false), Some((9, 11)), "wraps back");

        assert_eq!(w.first_from(6), Some((9, 11)));

        assert_eq!(w.first_from(10), Some((0, 2)));
    }

    #[test]
    fn incomplete_lists_do_not_guess_past_their_end() {
        let w = widget("ab", vec![(0, 2), (5, 7)], false);

        assert_eq!(w.count_label(1, 7, (0, 2)), "1 of 2+");

        assert_eq!(w.step((5, 7), true), None);

        assert_eq!(w.step((0, 2), true), Some((5, 7)));
    }

    #[test]
    fn stale_and_invalid_searches() {
        let mut w = FindWidget::default();

        w.seed("a");

        let (old, _) = w.needs_search(1, 1).unwrap();

        // Typing more starts a new search; the old result is dropped.
        w.seed("ab");

        let (new, cancel) = w.needs_search(1, 1).unwrap();

        assert!(!w.found(1, 1, old, Some((vec![(0, 1)], true))));

        assert!(!cancel.load(Ordering::Relaxed));

        assert!(w.found(1, 1, new, Some((vec![], true))));

        assert!(w.needs_search(1, 1).is_none(), "already searched");

        w.regex = true;

        w.seed("(");

        assert!(w.needs_search(1, 1).is_none());

        assert!(w.error.is_some());
    }
}
