//! What language servers add to an editor: edits recorded for document sync, diagnostics that
//! move with the text, and snippet sessions for completions.

use std::collections::{BTreeMap, BTreeSet};

use super::{EditKind, Editor};
use crate::change::{Assoc, Change, ChangeSet};
use crate::lsp::{self, ContentChange, Encoding, Pending};
use crate::selection::{Range, Selection};
use crate::snippet::{Snippet, Transform, Whitespace};

/// A diagnostic's place in the text: chars `start..end`, its severity, and its index in the list
/// the server sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marker {
    pub start: usize,
    pub end: usize,
    pub severity: lsp::Severity,
    pub index: usize,
}

/// The tabstops of an inserted snippet, which Tab and Shift+Tab move between.
#[derive(Clone, Debug)]
pub(crate) struct Session {
    /// Ranges of each tabstop in visiting order: ascending, with `$0` last.
    stops: Vec<(u32, Vec<(usize, usize)>)>,
    current: usize,
    choices: BTreeMap<u32, Vec<String>>,
    transforms: BTreeMap<u32, Transform>,
    /// Occurrences the transforms apply to: tabstop index and place in its ranges.
    transformed: BTreeSet<(u32, usize)>,
}

impl Session {
    fn map(&mut self, changes: &ChangeSet) {
        for (i, (_, ranges)) in self.stops.iter_mut().enumerate() {
            // The current tabstop grows with typing at its edges; the others do not.
            let (a, b) = if i == self.current {
                (Assoc::Before, Assoc::After)
            } else {
                (Assoc::After, Assoc::Before)
            };

            for r in ranges.iter_mut() {
                let start = changes.map(r.0, a);

                *r = (start, changes.map(r.1, b).max(start));
            }
        }
    }

    fn contains(&self, selection: &Selection) -> bool {
        let Some((_, ranges)) = self.stops.get(self.current) else {
            return false;
        };

        selection
            .ranges()
            .iter()
            .all(|r| ranges.iter().any(|&(a, b)| a <= r.start() && r.end() <= b))
    }
}

impl Editor {
    /// Starts recording edits for a language server that counts positions in `encoding`.
    pub fn start_sync(&mut self, encoding: Encoding) {
        self.sync = Some((encoding, Pending::Nothing));
    }

    pub fn stop_sync(&mut self) {
        self.sync = None;
    }

    /// The edits made since the last call, for `textDocument/didChange`.
    pub fn take_sync(&mut self) -> Pending {
        match &mut self.sync {
            Some((_, pending)) => std::mem::take(pending),
            None => Pending::Nothing,
        }
    }

    /// Records `changes`, about to be applied, as content changes. Each is in the coordinates of
    /// the text before it, so they go back to front: later changes do not move earlier ones.
    pub(super) fn record_sync(&mut self, changes: &ChangeSet) {
        let Some((encoding, pending)) = &mut self.sync else {
            return;
        };

        let list = match pending {
            Pending::Full => return,
            Pending::Nothing => {
                *pending = Pending::Changes(Vec::new());

                match pending {
                    Pending::Changes(list) => list,
                    _ => return,
                }
            }
            Pending::Changes(list) => list,
        };

        let rope = self.buffer.text();

        for c in changes.changes().iter().rev() {
            list.push(ContentChange {
                start: lsp::position(rope, c.start, *encoding),
                end: lsp::position(rope, c.end, *encoding),
                text: c.text.clone(),
            });
        }
    }

    /// The whole text was replaced: the server needs all of it.
    pub(super) fn sync_full(&mut self) {
        if let Some((_, pending)) = &mut self.sync {
            *pending = Pending::Full;
        }
    }

    /// Replaces the diagnostics shown, sorted by position.
    pub fn set_markers(&mut self, mut markers: Vec<Marker>) {
        let len = self.text().len_chars();

        for m in &mut markers {
            m.end = m.end.min(len);

            m.start = m.start.min(m.end);
        }

        markers.sort_by_key(|m| (m.start, m.end));

        self.markers = markers;
    }

    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    pub(super) fn map_markers(&mut self, changes: &ChangeSet) {
        for m in &mut self.markers {
            let start = changes.map(m.start, Assoc::After);

            m.end = changes.map(m.end, Assoc::Before).max(start);

            m.start = start;
        }

        if let Some(s) = &mut self.snippet {
            s.map(changes);
        }
    }

    /// Whether a snippet session is running.
    pub fn in_snippet(&self) -> bool {
        self.snippet.is_some()
    }

    pub fn has_next_tabstop(&self) -> bool {
        self.snippet
            .as_ref()
            .is_some_and(|s| s.current + 1 < s.stops.len())
    }

    pub fn has_prev_tabstop(&self) -> bool {
        self.snippet.as_ref().is_some_and(|s| s.current > 0)
    }

    /// The choices of the current tabstop and its primary range, for the suggest widget.
    pub fn snippet_choices(&self) -> Option<(&[String], (usize, usize))> {
        let s = self.snippet.as_ref()?;

        let (index, ranges) = s.stops.get(s.current)?;

        let choices = s.choices.get(index)?;

        Some((choices.as_slice(), *ranges.first()?))
    }

    /// Ends the snippet session when the cursors left the current tabstop.
    pub(super) fn check_snippet(&mut self) {
        if self
            .snippet
            .as_ref()
            .is_some_and(|s| !s.contains(&self.selection))
        {
            self.snippet = None;
        }
    }

    /// `leaveSnippet`.
    pub fn leave_snippet(&mut self) {
        self.snippet = None;
    }

    /// `jumpToNextSnippetPlaceholder` and `jumpToPrevSnippetPlaceholder`. Reaching `$0` ends the
    /// session. A tabstop's transform applies as the cursor leaves it.
    pub fn jump_snippet(&mut self, forward: bool) -> Result<(), String> {
        let Some(session) = &self.snippet else {
            return Ok(());
        };

        let current = session.current;

        let target = if forward {
            current + 1
        } else {
            current.saturating_sub(1)
        };

        if target == current || target >= session.stops.len() {
            return Ok(());
        }

        self.apply_transform(current)?;

        let Some(session) = &mut self.snippet else {
            return Ok(());
        };

        session.current = target;

        let (index, ranges) = session.stops[target].clone();

        let last = index == 0;

        let selection = Selection::new(ranges.iter().map(|&(a, b)| Range::new(a, b)).collect(), 0);

        self.select(selection);

        if last {
            self.snippet = None;
        }

        Ok(())
    }

    fn apply_transform(&mut self, stop: usize) -> Result<(), String> {
        let Some(session) = &self.snippet else {
            return Ok(());
        };

        let (index, ranges) = &session.stops[stop];

        let Some(transform) = session.transforms.get(index) else {
            return Ok(());
        };

        let changes = ranges
            .iter()
            .enumerate()
            .filter(|(n, _)| session.transformed.contains(&(*index, *n)))
            .map(|(_, &(a, b))| Change {
                start: a,
                end: b,
                text: transform.apply(&self.text().slice(a..b).to_string()),
            })
            .collect();

        self.push_undo_stop();

        let result = self.transact(EditKind::Other, changes, Self::mapped_selection);

        self.push_undo_stop();

        result
    }

    /// `editor.action.insertSnippet`, and accepting a completion: at every cursor, replaces the
    /// selection, plus `before` chars before it and `after` after it on its line, with the
    /// snippet. `extra` edits (a completion's additional edits) go in the same undo step. When the
    /// snippet has placeholders a session starts with the first one selected.
    pub fn insert_snippet(
        &mut self,
        snippet: &Snippet,
        (before, after): (usize, usize),
        variable: &dyn Fn(&str) -> Option<String>,
        extra: Vec<Change>,
    ) -> Result<(), String> {
        let tab = self.indent_unit();

        let eol = self.eol();

        let mut changes = Vec::new();

        let mut expansions = Vec::new();

        for r in self.selection.ranges() {
            let line = self.line_of(r.start());

            let start = r.start().saturating_sub(before).max(self.line_start(line));

            let end_line = self.line_of(r.end());

            let end = (r.end() + after).min(self.line_end(end_line));

            let content = self.content(line);

            let indent: String = content
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();

            let selected = self.text().slice(r.start()..r.end()).to_string();

            let current = self.content(self.line_of(r.head));

            let word = self
                .word_range(r.head)
                .map(|(a, b)| self.text().slice(a..b).to_string())
                .unwrap_or_default();

            let language = self.language;

            let local = |name: &str| -> Option<String> {
                Some(match name {
                    "TM_SELECTED_TEXT" => selected.clone(),
                    "TM_CURRENT_LINE" => current.clone(),
                    "TM_CURRENT_WORD" => word.clone(),
                    "TM_LINE_INDEX" => line.to_string(),
                    "TM_LINE_NUMBER" => (line + 1).to_string(),
                    "LINE_COMMENT" => language.line_comment?.to_string(),
                    "BLOCK_COMMENT_START" => language.block_comment?.0.to_string(),
                    "BLOCK_COMMENT_END" => language.block_comment?.1.to_string(),
                    _ => return variable(name),
                })
            };

            let ws = Whitespace {
                indent: &indent,
                tab: &tab,
                eol,
            };

            let expanded = snippet.expand(&local, &ws);

            changes.push(Change {
                start,
                end,
                text: expanded.text.clone(),
            });

            expansions.push((start, expanded));
        }

        changes.extend(extra);

        let mut stops: BTreeMap<u32, Vec<(usize, usize)>> = BTreeMap::new();

        let mut choices = BTreeMap::new();

        let mut transformed = BTreeSet::new();

        let primary = self.selection.primary_index();

        let placeholders = snippet.has_placeholders();

        self.push_undo_stop();

        let result = self.transact(EditKind::Other, changes, |_, set| {
            for (start, expanded) in &expansions {
                let base = set.map(*start, Assoc::Before);

                for (index, nth) in &expanded.transformed {
                    let earlier = stops.get(index).map_or(0, Vec::len);

                    transformed.insert((*index, earlier + nth));
                }

                for (index, ranges) in &expanded.stops {
                    stops
                        .entry(*index)
                        .or_default()
                        .extend(ranges.iter().map(|&(a, b)| (base + a, base + b)));
                }

                for (index, c) in &expanded.choices {
                    choices.entry(*index).or_insert_with(|| c.clone());
                }
            }

            // Tabstops in visiting order: 1, 2, ... then 0.
            let first = stops
                .iter()
                .find(|(i, _)| **i > 0)
                .or_else(|| stops.iter().next())
                .map(|(_, r)| r.clone())
                .unwrap_or_default();

            if first.is_empty() {
                return Selection::single(0);
            }

            Selection::new(
                first.iter().map(|&(a, b)| Range::new(a, b)).collect(),
                primary.min(first.len() - 1),
            )
        });

        self.push_undo_stop();

        result?;

        // Positions from the edit stay valid: nothing changed the text since.
        let final_stop = stops.remove(&0);

        let mut ordered: Vec<(u32, Vec<(usize, usize)>)> = stops.into_iter().collect();

        ordered.extend(final_stop.map(|r| (0, r)));

        self.snippet = (placeholders && ordered.len() > 1).then(|| Session {
            stops: ordered,
            current: 0,
            choices,
            transforms: snippet.transforms(),
            transformed,
        });

        Ok(())
    }

    /// The word at `pos`, as chars: what rename offers when the server does not say.
    pub fn word_range_at(&self, pos: usize) -> Option<(usize, usize)> {
        self.word_range(pos)
    }

    /// Chars from the word start to the cursor, for filtering completions: the word VS Code
    /// replaces when a completion has no range of its own.
    pub fn word_before_cursor(&self) -> (usize, String) {
        let head = self.selection.primary().head;

        let (from, chars) = self.word_window(head);

        let mut start = head - from;

        while start > 0 && crate::words::class(chars[start - 1]) == crate::words::Class::Regular {
            start -= 1;
        }

        (from + start, chars[start..head - from].iter().collect())
    }

    /// Line content of the primary cursor up to it, e.g. to decide on trigger characters.
    pub fn char_before_cursor(&self) -> Option<char> {
        let head = self.selection.primary().head;

        let line = self.line_of(head);

        (head > self.line_start(line)).then(|| self.text().char(head - 1))
    }
}
