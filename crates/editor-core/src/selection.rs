//! Selections: a sorted list of ranges. A single cursor is the one-range case.

use crate::change::{Assoc, ChangeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub anchor: usize,
    pub head: usize,
    /// Visual column that vertical movement tries to return to. `usize::MAX` sticks to line ends.
    pub goal: Option<usize>,
}

impl Range {
    pub fn new(anchor: usize, head: usize) -> Self {
        Self {
            anchor,
            head,
            goal: None,
        }
    }

    pub fn cursor(pos: usize) -> Self {
        Self::new(pos, pos)
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    fn is_backward(&self) -> bool {
        self.head < self.anchor
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    ranges: Vec<Range>,
    primary: usize,
}

impl Selection {
    pub fn single(pos: usize) -> Self {
        Self {
            ranges: vec![Range::cursor(pos)],
            primary: 0,
        }
    }

    /// Sorts and merges the ranges. Like VS Code, ranges merge when they overlap,
    /// or when they touch and one of them is empty.
    pub fn new(ranges: Vec<Range>, primary: usize) -> Self {
        if ranges.is_empty() {
            return Self::single(0);
        }

        let primary = primary.min(ranges.len() - 1);

        let mut tagged: Vec<(Range, bool)> = ranges
            .into_iter()
            .enumerate()
            .map(|(i, r)| (r, i == primary))
            .collect();

        tagged.sort_by_key(|(r, _)| (r.start(), r.end()));

        let mut merged: Vec<Range> = Vec::with_capacity(tagged.len());

        let mut new_primary = 0;

        for (range, is_primary) in tagged {
            match merged.last_mut() {
                Some(last) if should_merge(last, &range) => *last = merge(last, &range),
                _ => merged.push(range),
            }

            if is_primary {
                new_primary = merged.len() - 1;
            }
        }

        Self {
            ranges: merged,
            primary: new_primary,
        }
    }

    pub fn ranges(&self) -> &[Range] {
        &self.ranges
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    pub fn primary(&self) -> Range {
        self.ranges[self.primary]
    }

    pub fn map(&self, changes: &ChangeSet, assoc: Assoc) -> Self {
        let ranges = self
            .ranges
            .iter()
            .map(|r| Range::new(changes.map(r.anchor, assoc), changes.map(r.head, assoc)))
            .collect();

        Self::new(ranges, self.primary)
    }
}

/// `a` starts at or before `b`.
fn should_merge(a: &Range, b: &Range) -> bool {
    if a.is_empty() || b.is_empty() {
        b.start() <= a.end()
    } else {
        b.start() < a.end()
    }
}

fn merge(a: &Range, b: &Range) -> Range {
    let start = a.start().min(b.start());

    let end = a.end().max(b.end());

    let backward = if a.is_empty() {
        b.is_backward()
    } else {
        a.is_backward()
    };

    if backward {
        Range::new(end, start)
    } else {
        Range::new(start, end)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::change::Change;

    #[test]
    fn merge_table() {
        let cases = [
            // Same cursor twice.
            (vec![(3, 3), (3, 3)], vec![(3, 3)]),
            // Cursor touching a selection merges.
            (vec![(0, 2), (2, 2)], vec![(0, 2)]),
            // Two selections touching stay apart.
            (vec![(0, 2), (2, 4)], vec![(0, 2), (2, 4)]),
            // Overlapping selections merge; direction comes from the first.
            (vec![(3, 0), (2, 5)], vec![(5, 0)]),
            // Sorted.
            (vec![(5, 5), (1, 1)], vec![(1, 1), (5, 5)]),
        ];

        for (input, expected) in cases {
            let ranges = input.iter().map(|&(a, h)| Range::new(a, h)).collect();

            let got: Vec<(usize, usize)> = Selection::new(ranges, 0)
                .ranges()
                .iter()
                .map(|r| (r.anchor, r.head))
                .collect();

            assert_eq!(got, expected, "{input:?}");
        }
    }

    #[test]
    fn primary_follows_its_range() {
        let ranges = vec![Range::cursor(9), Range::cursor(1), Range::cursor(5)];

        let selection = Selection::new(ranges, 0);

        assert_eq!(selection.primary().head, 9);
    }

    proptest! {
        #[test]
        fn normalized_and_mapped_selections_stay_valid(
            raw in proptest::collection::vec((0..50usize, 0..50usize), 1..20),
            primary in 0..20usize,
            edits in proptest::collection::vec((0..50usize, 0..5usize, 0..4usize), 0..5),
        ) {
            let ranges = raw.iter().map(|&(a, h)| Range::new(a, h)).collect();

            let selection = Selection::new(ranges, primary);

            check_invariants(&selection)?;

            let changes = ChangeSet::new(
                edits
                    .iter()
                    .map(|&(start, del, ins)| Change {
                        start,
                        end: (start + del).min(50),
                        text: "x".repeat(ins),
                    })
                    .filter(|c| c.start <= c.end)
                    .collect(),
            );

            let new_len = changes.map(50, Assoc::After);

            for assoc in [Assoc::Before, Assoc::After] {
                let mapped = selection.map(&changes, assoc);

                check_invariants(&mapped)?;

                for r in mapped.ranges() {
                    prop_assert!(r.end() <= new_len);
                }
            }
        }
    }

    fn check_invariants(selection: &Selection) -> Result<(), TestCaseError> {
        prop_assert!(selection.primary_index() < selection.ranges().len());

        for pair in selection.ranges().windows(2) {
            prop_assert!(pair[0].start() <= pair[1].start());

            prop_assert!(!should_merge(&pair[0], &pair[1]), "{:?}", pair);
        }

        Ok(())
    }
}
