//! Literal text search over a rope, chunk by chunk, without copying the whole text.

use regex::{Regex, RegexBuilder};
use ropey::Rope;

use crate::words::{Class, class};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub match_case: bool,
    pub whole_word: bool,
}

/// The first match at or after char `from`, wrapping around to the start. Char ranges.
pub fn find_next(rope: &Rope, query: &Query, from: usize) -> Option<(usize, usize)> {
    let from_byte = rope.char_to_byte(from.min(rope.len_chars()));

    let mut found = None;

    scan(rope, query, from_byte, |range| {
        found = Some(range);

        false
    });

    if found.is_none() {
        scan(rope, query, 0, |range| {
            if range.0 < from {
                found = Some(range);
            }

            false
        });
    }

    found
}

pub fn find_all(rope: &Rope, query: &Query) -> Vec<(usize, usize)> {
    let mut found = Vec::new();

    scan(rope, query, 0, |range| {
        found.push(range);

        true
    });

    found
}

/// Calls `f` with each match (char range) from byte `start` until it returns false.
fn scan(rope: &Rope, query: &Query, start: usize, mut f: impl FnMut((usize, usize)) -> bool) {
    let Some(re) = regex(query) else {
        return;
    };

    // Matches up to `overlap` bytes long are never cut by a window edge.
    let overlap = query.text.len() * 4 + 16;

    let window = (64 * 1024).max(overlap * 2);

    let mut buf = String::new();

    let mut buf_start = start;

    let mut chunks = rope.byte_slice(start..).chunks();

    loop {
        let chunk = chunks.next();

        if let Some(c) = chunk {
            buf.push_str(c);

            if buf.len() < window {
                continue;
            }
        }

        let last = chunk.is_none();

        // Report matches starting before `limit`; later ones are found again in the next window.
        let limit = if last {
            buf.len()
        } else {
            floor_boundary(&buf, buf.len() - overlap)
        };

        let mut keep_from = limit;

        let mut pos = 0;

        while let Some(m) = re.find_at(&buf, pos) {
            if m.start() >= limit {
                break;
            }

            pos = m.end().max(m.start() + 1);

            let range = (
                rope.byte_to_char(buf_start + m.start()),
                rope.byte_to_char(buf_start + m.end()),
            );

            if query.whole_word && !is_whole_word(rope, range) {
                continue;
            }

            keep_from = keep_from.max(m.end());

            if !f(range) {
                return;
            }
        }

        if last {
            return;
        }

        buf.drain(..keep_from);

        buf_start += keep_from;
    }
}

fn regex(query: &Query) -> Option<Regex> {
    if query.text.is_empty() {
        return None;
    }

    RegexBuilder::new(&regex::escape(&query.text))
        .case_insensitive(!query.match_case)
        .build()
        .ok()
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }

    i
}

fn is_whole_word(rope: &Rope, (start, end): (usize, usize)) -> bool {
    let regular = |i: usize| class(rope.char(i)) == Class::Regular;

    !(start > 0 && regular(start - 1)) && !(end < rope.len_chars() && regular(end))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn query(text: &str, match_case: bool, whole_word: bool) -> Query {
        Query {
            text: text.into(),
            match_case,
            whole_word,
        }
    }

    #[test]
    fn find_table() {
        let rope = Rope::from_str("foo Foo food foo.bar");

        assert_eq!(
            find_all(&rope, &query("foo", true, false)),
            [(0, 3), (8, 11), (13, 16)]
        );

        assert_eq!(
            find_all(&rope, &query("foo", false, true)),
            [(0, 3), (4, 7), (13, 16)]
        );

        assert_eq!(
            find_next(&rope, &query("foo", true, true), 1),
            Some((13, 16))
        );

        // Wraps around.
        assert_eq!(
            find_next(&rope, &query("foo", true, true), 14),
            Some((0, 3))
        );

        assert_eq!(find_next(&rope, &query("zzz", true, true), 0), None);
    }

    #[test]
    fn matches_across_chunk_and_window_edges() {
        let text = format!("{}needle{}needle", "x".repeat(70_000), "漢".repeat(30_000));

        let rope = Rope::from_str(&text);

        let found = find_all(&rope, &query("NEEDLE", false, false));

        assert_eq!(found, [(70_000, 70_006), (100_006, 100_012)]);
    }

    proptest! {
        #[test]
        fn find_all_matches_naive_search(
            parts in proptest::collection::vec(prop_oneof![Just("ab"), Just("a"), Just("é"), Just("\n")], 0..60),
            needle in prop_oneof![Just("ab"), Just("aa"), Just("aé"), Just("b\na")],
        ) {
            let text = parts.concat();

            let rope = Rope::from_str(&text);

            let chars: Vec<char> = text.chars().collect();

            let n: Vec<char> = needle.chars().collect();

            let mut expected = Vec::new();

            let mut i = 0;

            while i + n.len() <= chars.len() {
                if chars[i..i + n.len()] == n[..] {
                    expected.push((i, i + n.len()));

                    i += n.len();
                } else {
                    i += 1;
                }
            }

            prop_assert_eq!(find_all(&rope, &query(needle, true, false)), expected);
        }
    }
}
#[cfg(test)]
mod line_break_tests {
    /// A line break ends a word, so whole-word matches at line edges count.
    #[test]
    fn whole_word_at_line_breaks() {
        let rope = ropey::Rope::from_str("foo\nbar foo\n");
        let q = super::Query {
            text: "foo".into(),
            match_case: true,
            whole_word: true,
        };
        assert_eq!(super::find_next(&rope, &q, 3), Some((8, 11)));
    }
}
