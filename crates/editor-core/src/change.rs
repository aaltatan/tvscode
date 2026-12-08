//! A set of text changes applied together, and position mapping through them.

use ropey::Rope;

/// Replace chars `start..end` (in the text before any change) with `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Which side of inserted text a position lands on when the insert is at that position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assoc {
    Before,
    After,
}

/// Changes sorted by position and not overlapping, all in the coordinates of the original text.
#[derive(Clone, Debug, Default)]
pub struct ChangeSet {
    changes: Vec<Change>,
    inserted: Vec<usize>,
    /// `delta_before[i]` is the length change caused by `changes[..i]`.
    delta_before: Vec<isize>,
}

impl ChangeSet {
    /// Sorts the changes. Overlapping changes are clipped to start where the previous one ends.
    pub fn new(mut changes: Vec<Change>) -> Self {
        changes.sort_by_key(|c| c.start);

        let mut kept: Vec<Change> = Vec::with_capacity(changes.len());

        for mut change in changes {
            if let Some(prev) = kept.last()
                && change.start < prev.end
            {
                change.start = prev.end;

                change.end = change.end.max(change.start);
            }

            if change.start < change.end || !change.text.is_empty() {
                kept.push(change);
            }
        }

        let inserted: Vec<usize> = kept.iter().map(|c| c.text.chars().count()).collect();

        let mut delta_before = Vec::with_capacity(kept.len() + 1);

        let mut delta = 0isize;

        delta_before.push(delta);

        for (change, &ins) in kept.iter().zip(&inserted) {
            delta += ins as isize - (change.end - change.start) as isize;

            delta_before.push(delta);
        }

        Self {
            changes: kept,
            inserted,
            delta_before,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    pub fn apply(&self, rope: &mut Rope) {
        // Back to front, so earlier positions stay valid.
        for change in self.changes.iter().rev() {
            if change.start < change.end {
                rope.remove(change.start..change.end);
            }

            if !change.text.is_empty() {
                rope.insert(change.start, &change.text);
            }
        }
    }

    /// The change set that undoes this one. `before` is the text this set applies to.
    pub fn inverse(&self, before: &Rope) -> ChangeSet {
        ChangeSet::new(
            self.changes
                .iter()
                .zip(&self.inserted)
                .zip(&self.delta_before)
                .map(|((change, &ins), &delta)| {
                    let start = (change.start as isize + delta) as usize;

                    Change {
                        start,
                        end: start + ins,
                        text: before.slice(change.start..change.end).to_string(),
                    }
                })
                .collect(),
        )
    }

    /// Maps a position in the original text to the changed text.
    /// A position inside a replaced range moves to the start (`Before`) or the end (`After`) of the replacement.
    pub fn map(&self, pos: usize, assoc: Assoc) -> usize {
        let first = self.changes.partition_point(|c| c.end < pos);

        let mut delta = self.delta_before.get(first).copied().unwrap_or(0);

        for (change, &ins) in self.changes[first..].iter().zip(&self.inserted[first..]) {
            if change.start > pos {
                break;
            }

            let new_start = change.start as isize + delta;

            match assoc {
                Assoc::Before => return new_start as usize,
                Assoc::After if change.end > pos => return (new_start + ins as isize) as usize,
                Assoc::After => delta += ins as isize - (change.end - change.start) as isize,
            }
        }

        (pos as isize + delta) as usize
    }
}

/// The one change that turns `old` into `new`: everything between their common prefix and
/// suffix. `None` when they are equal. Reads both texts, so run it off the UI thread.
pub fn diff(old: &Rope, new: &Rope) -> Option<Change> {
    let prefix = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .count();

    if prefix == old.len_chars() && prefix == new.len_chars() {
        return None;
    }

    let max_suffix = (old.len_chars() - prefix).min(new.len_chars() - prefix);

    let mut a = old.chars_at(old.len_chars());

    let mut b = new.chars_at(new.len_chars());

    let mut suffix = 0;

    while suffix < max_suffix && a.prev().is_some_and(|c| Some(c) == b.prev()) {
        suffix += 1;
    }

    Some(Change {
        start: prefix,
        end: old.len_chars() - suffix,
        text: new.slice(prefix..new.len_chars() - suffix).to_string(),
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn change(start: usize, end: usize, text: &str) -> Change {
        Change {
            start,
            end,
            text: text.to_string(),
        }
    }

    #[test]
    fn map_table() {
        // Text "abcdef"; changes: insert "XY" at 1, delete 3..5 ("de").
        let set = ChangeSet::new(vec![change(3, 5, ""), change(1, 1, "XY")]);

        let mut rope = Rope::from_str("abcdef");

        set.apply(&mut rope);

        assert_eq!(rope.to_string(), "aXYbcf");

        let cases = [
            (0, Assoc::After, 0),
            (1, Assoc::Before, 1),
            (1, Assoc::After, 3),
            (2, Assoc::After, 4),
            (3, Assoc::Before, 5),
            (4, Assoc::Before, 5),
            (4, Assoc::After, 5),
            (5, Assoc::After, 5),
            (6, Assoc::After, 6),
        ];

        for (pos, assoc, expected) in cases {
            assert_eq!(set.map(pos, assoc), expected, "{pos} {assoc:?}");
        }
    }

    #[test]
    fn overlapping_changes_are_clipped() {
        let set = ChangeSet::new(vec![change(0, 3, "x"), change(2, 4, "y")]);

        let mut rope = Rope::from_str("abcdef");

        set.apply(&mut rope);

        assert_eq!(rope.to_string(), "xyef");
    }

    fn text_strategy() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            prop_oneof![
                Just("a"),
                Just("b"),
                Just("\n"),
                Just("\r\n"),
                Just("é"),
                Just("漢"),
                Just("👍")
            ],
            0..40,
        )
        .prop_map(|parts| parts.concat())
    }

    /// Non-overlapping changes as (gap before, deleted length, inserted text).
    fn changes_strategy() -> impl Strategy<Value = Vec<(usize, usize, String)>> {
        proptest::collection::vec((0..6usize, 0..4usize, text_strategy()), 0..6)
    }

    fn build(len: usize, specs: &[(usize, usize, String)]) -> Vec<Change> {
        let mut pos = 0;

        let mut changes = Vec::new();

        for (gap, del, text) in specs {
            let start = (pos + gap).min(len);

            let end = (start + del).min(len);

            changes.push(change(
                start,
                end,
                &text.chars().take(5).collect::<String>(),
            ));

            pos = end;
        }

        changes
    }

    fn apply_to_string(text: &str, changes: &[Change]) -> String {
        let chars: Vec<char> = text.chars().collect();

        let mut out = String::new();

        let mut pos = 0;

        for c in changes {
            out.extend(&chars[pos..c.start]);

            out.push_str(&c.text);

            pos = c.end;
        }

        out.extend(&chars[pos..]);

        out
    }

    proptest! {
        #[test]
        fn apply_matches_string_model(text in text_strategy(), specs in changes_strategy()) {
            let len = text.chars().count();

            let changes = build(len, &specs);

            let expected = apply_to_string(&text, &changes);

            let set = ChangeSet::new(changes);

            let mut rope = Rope::from_str(&text);

            set.apply(&mut rope);

            prop_assert_eq!(rope.to_string(), expected.clone());

            prop_assert_eq!(rope.len_chars(), expected.chars().count());

            // Line breaks are \n, \r\n and a lone \r, as in VS Code.
            let lone_cr = expected.matches('\r').count() - expected.matches("\r\n").count();

            prop_assert_eq!(rope.len_lines(), expected.matches('\n').count() + lone_cr + 1);

            for line in 0..rope.len_lines() {
                prop_assert_eq!(rope.char_to_line(rope.line_to_char(line)), line);
            }

            set.inverse(&Rope::from_str(&text)).apply(&mut rope);

            prop_assert_eq!(rope.to_string(), text.clone());

            // diff finds one change that rebuilds the edited text from the original.
            let edited = Rope::from_str(&expected);

            let mut rebuilt = Rope::from_str(&text);

            if let Some(change) = diff(&rebuilt, &edited) {
                ChangeSet::new(vec![change]).apply(&mut rebuilt);
            }

            prop_assert_eq!(rebuilt.to_string(), expected);
        }

        #[test]
        fn map_preserves_untouched_text_and_order(text in text_strategy(), specs in changes_strategy()) {
            let len = text.chars().count();

            let changes = build(len, &specs);

            let old: Vec<char> = text.chars().collect();

            let new: Vec<char> = apply_to_string(&text, &changes).chars().collect();

            let set = ChangeSet::new(changes.clone());

            let mut prev = 0;

            for pos in 0..=len {
                let mapped = set.map(pos, Assoc::After);

                prop_assert!(mapped <= new.len());

                prop_assert!(mapped >= prev, "mapping is monotonic");

                prop_assert!(set.map(pos, Assoc::Before) <= mapped);

                prev = mapped;

                let touched = changes.iter().any(|c| c.start <= pos && pos <= c.end);

                if !touched && let Some(&c) = old.get(pos) {
                    prop_assert_eq!(new[mapped], c);
                }
            }
        }
    }
}
