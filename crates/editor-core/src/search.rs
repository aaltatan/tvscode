//! Text search over a rope, window by window, without copying the whole text: literal or
//! regex, with VS Code's case, whole-word and replace rules.

use std::sync::atomic::{AtomicBool, Ordering};

use regex::{Captures, Regex, RegexBuilder};
use ropey::Rope;

use crate::change::Change;
use crate::words::{Class, class};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
}

impl Query {
    pub fn literal(text: impl Into<String>, match_case: bool, whole_word: bool) -> Self {
        Self {
            text: text.into(),
            match_case,
            whole_word,
            regex: false,
        }
    }

    /// The compiled pattern. `^` and `$` match at line breaks, as in VS Code.
    pub fn compile(&self) -> Result<Regex, String> {
        if self.text.is_empty() {
            return Err("empty query".into());
        }

        let pattern = if self.regex {
            self.text.clone()
        } else {
            regex::escape(&self.text)
        };

        RegexBuilder::new(&pattern)
            .case_insensitive(!self.match_case)
            .multi_line(true)
            .crlf(true)
            .build()
            .map_err(|e| match e {
                regex::Error::Syntax(s) => s.lines().last().unwrap_or("invalid regex").to_string(),
                e => e.to_string(),
            })
    }
}

/// The first match at or after char `from`, wrapping around to the start. Char ranges.
pub fn find_next(rope: &Rope, query: &Query, from: usize) -> Option<(usize, usize)> {
    let re = query.compile().ok()?;

    let from_byte = rope.char_to_byte(from.min(rope.len_chars()));

    let mut found = None;

    scan(rope, &re, query.whole_word, from_byte, None, |range, _| {
        found = Some(range);

        false
    });

    if found.is_none() {
        scan(rope, &re, query.whole_word, 0, None, |range, _| {
            if range.0 < from {
                found = Some(range);
            }

            false
        });
    }

    found
}

/// The last match starting before char `from`, wrapping around to the end.
pub fn find_prev(rope: &Rope, query: &Query, from: usize) -> Option<(usize, usize)> {
    let re = query.compile().ok()?;

    let mut before = None;

    let mut last = None;

    scan(rope, &re, query.whole_word, 0, None, |range, _| {
        if range.0 < from {
            before = Some(range);

            return true;
        }

        last = Some(range);

        // Past `from` with a match before it: done. Otherwise keep going for the wrap.
        before.is_none()
    });

    before.or(last)
}

pub fn find_all(rope: &Rope, query: &Query) -> Vec<(usize, usize)> {
    find_limited(rope, query, usize::MAX, &AtomicBool::new(false))
        .map(|(found, _)| found)
        .unwrap_or_default()
}

/// Up to `limit` matches, and whether that is all of them. `None` when cancelled.
pub fn find_limited(
    rope: &Rope,
    query: &Query,
    limit: usize,
    cancel: &AtomicBool,
) -> Option<(Vec<(usize, usize)>, bool)> {
    let Ok(re) = query.compile() else {
        return Some((Vec::new(), true));
    };

    let mut found = Vec::new();

    let mut complete = true;

    let finished = scan(rope, &re, query.whole_word, 0, Some(cancel), |range, _| {
        if found.len() == limit {
            complete = false;

            return false;
        }

        found.push(range);

        true
    });

    finished.then_some((found, complete))
}

/// The change that replaces the match starting at char `at`, if one starts there.
pub fn replacement_at(
    rope: &Rope,
    query: &Query,
    at: usize,
    replace: &str,
    preserve_case: bool,
) -> Option<Change> {
    let re = query.compile().ok()?;

    let mut change = None;

    scan(
        rope,
        &re,
        query.whole_word,
        rope.char_to_byte(at.min(rope.len_chars())),
        None,
        |range, caps| {
            if range.0 == at {
                change = Some(make_change(
                    rope,
                    range,
                    caps,
                    query,
                    replace,
                    preserve_case,
                ));
            }

            false
        },
    );

    change
}

/// Changes that replace every match. `None` when cancelled.
pub fn replace_all(
    rope: &Rope,
    query: &Query,
    replace: &str,
    preserve_case: bool,
    cancel: &AtomicBool,
) -> Option<Vec<Change>> {
    let re = query.compile().ok()?;

    let mut changes = Vec::new();

    let finished = scan(
        rope,
        &re,
        query.whole_word,
        0,
        Some(cancel),
        |range, caps| {
            changes.push(make_change(
                rope,
                range,
                caps,
                query,
                replace,
                preserve_case,
            ));

            true
        },
    );

    finished.then_some(changes)
}

/// Replaces every match in a string, for files that are not open. `None` when nothing matched.
pub fn replace_in_str(
    text: &str,
    query: &Query,
    replace: &str,
    preserve_case: bool,
) -> Option<String> {
    let rope = Rope::from_str(text);

    let changes = replace_all(
        &rope,
        query,
        replace,
        preserve_case,
        &AtomicBool::new(false),
    )?;

    if changes.is_empty() {
        return None;
    }

    let mut rope = rope;

    crate::change::ChangeSet::new(changes).apply(&mut rope);

    Some(rope.to_string())
}

fn make_change(
    rope: &Rope,
    (start, end): (usize, usize),
    caps: Option<&Captures>,
    query: &Query,
    replace: &str,
    preserve_case: bool,
) -> Change {
    let matched = rope.slice(start..end).to_string();

    let text = if query.regex {
        expand(replace, caps)
    } else {
        replace.to_string()
    };

    let text = if preserve_case {
        with_case_of(&matched, &text)
    } else {
        text
    };

    Change { start, end, text }
}

/// VS Code's regex replace string: `$1`..`$99` and `$&` (or `$0`) for groups, `$$` for `$`, and
/// `\n`, `\t`, `\\` escapes.
pub fn expand(template: &str, caps: Option<&Captures>) -> String {
    let group = |i: usize| {
        caps.and_then(|c| c.get(i))
            .map_or(String::new(), |m| m.as_str().to_string())
    };

    let chars: Vec<char> = template.chars().collect();

    let mut out = String::new();

    let mut i = 0;

    while i < chars.len() {
        match (chars[i], chars.get(i + 1)) {
            ('$', Some('$')) => {
                out.push('$');

                i += 2;
            }
            ('$', Some('&')) => {
                out.push_str(&group(0));

                i += 2;
            }
            ('$', Some(d)) if d.is_ascii_digit() => {
                let mut n = d.to_digit(10).unwrap_or(0) as usize;

                i += 2;

                // Two digits when that group exists, as in JavaScript.
                if let Some(d2) = chars.get(i).and_then(|c| c.to_digit(10)) {
                    let two = n * 10 + d2 as usize;

                    if caps.is_some_and(|c| two < c.len()) {
                        n = two;

                        i += 1;
                    }
                }

                out.push_str(&group(n));
            }
            ('\\', Some('n')) => {
                out.push('\n');

                i += 2;
            }
            ('\\', Some('t')) => {
                out.push('\t');

                i += 2;
            }
            ('\\', Some('\\')) => {
                out.push('\\');

                i += 2;
            }
            (c, _) => {
                out.push(c);

                i += 1;
            }
        }
    }

    out
}

/// VS Code's `buildReplaceStringWithCasePreserved`: the replacement takes the case pattern of
/// the matched text.
pub fn with_case_of(matched: &str, replace: &str) -> String {
    if matched.is_empty() || replace.is_empty() {
        return replace.to_string();
    }

    let has_letters = matched.chars().any(char::is_alphabetic);

    if has_letters && matched == matched.to_uppercase() {
        return replace.to_uppercase();
    }

    if has_letters && matched == matched.to_lowercase() {
        return replace.to_lowercase();
    }

    // Words joined by `-` or `_` keep each word's case.
    for sep in ['-', '_'] {
        if matched.contains(sep) && replace.contains(sep) {
            let m: Vec<&str> = matched.split(sep).collect();

            let r: Vec<&str> = replace.split(sep).collect();

            if m.len() == r.len() {
                let parts: Vec<String> =
                    m.iter().zip(&r).map(|(m, r)| with_case_of(m, r)).collect();

                return parts.join(&sep.to_string());
            }
        }
    }

    let first_upper = matched.chars().next().is_some_and(char::is_uppercase);

    let mut chars = replace.chars();

    let first = chars.next().map(|c| {
        if first_upper {
            c.to_uppercase().collect::<String>()
        } else {
            c.to_lowercase().collect()
        }
    });

    first.unwrap_or_default() + chars.as_str()
}

/// Calls `f` with each match (char range, and its groups when asked for) from byte `start`
/// until it returns false. Returns false only when cancelled.
fn scan(
    rope: &Rope,
    re: &Regex,
    whole_word: bool,
    start: usize,
    cancel: Option<&AtomicBool>,
    mut f: impl FnMut((usize, usize), Option<&Captures>) -> bool,
) -> bool {
    // shortcut: a regex match longer than this can be missed where it crosses a 64 KB window
    // edge; literal matches up to this length never are.
    let overlap = 4096;

    let window = 64 * 1024;

    // Start at a line start, so `^`, `\b` and whole-word checks see the text before `start`.
    let mut buf_start = rope.line_to_byte(rope.byte_to_line(start.min(rope.len_bytes())));

    // Matches starting before this absolute byte were reported already.
    let mut done = start;

    let mut buf = String::new();

    let mut chunks = rope.byte_slice(buf_start..).chunks();

    loop {
        let chunk = chunks.next();

        if let Some(c) = chunk {
            buf.push_str(c);

            if buf.len() < window {
                continue;
            }
        }

        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return false;
        }

        let last = chunk.is_none();

        // Report matches starting before `limit`; later ones are found again with more text.
        let limit = if last {
            buf.len()
        } else {
            floor_boundary(&buf, buf.len() - overlap.min(buf.len()))
        };

        let mut pos = done - buf_start;

        while pos <= buf.len() {
            let Some(caps) = re.captures_at(&buf, pos) else {
                break;
            };

            let Some(m) = caps.get(0) else {
                break;
            };

            if m.start() >= limit {
                break;
            }

            // An empty match moves on by one character.
            pos = if m.end() > m.start() {
                m.end()
            } else {
                buf[m.end()..]
                    .chars()
                    .next()
                    .map_or(buf.len() + 1, |c| m.end() + c.len_utf8())
            };

            done = buf_start + pos.min(buf.len());

            let range = (
                rope.byte_to_char(buf_start + m.start()),
                rope.byte_to_char(buf_start + m.end()),
            );

            if whole_word && !is_whole_word(rope, range) {
                continue;
            }

            if !f(range, Some(&caps)) {
                return true;
            }
        }

        if last {
            return true;
        }

        done = done.max(buf_start + limit);

        // Keep the line `done` is on, for context; drop everything before it.
        let rel = done - buf_start;

        let mut keep = buf[..rel].rfind('\n').map_or(0, |i| i + 1);

        // A very long line cannot be kept whole.
        if keep == 0 && buf.len() > 4 * window {
            keep = floor_boundary(&buf, rel.saturating_sub(overlap));
        }

        buf.drain(..keep);

        buf_start += keep;
    }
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
        Query::literal(text, match_case, whole_word)
    }

    fn regex(text: &str) -> Query {
        Query {
            regex: true,
            match_case: true,
            ..query(text, true, false)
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

        assert_eq!(
            find_prev(&rope, &query("foo", true, true), 13),
            Some((0, 3))
        );

        // Wraps around to the last match.
        assert_eq!(
            find_prev(&rope, &query("foo", true, true), 0),
            Some((13, 16))
        );
    }

    /// A line break ends a word, so whole-word matches at line edges count.
    #[test]
    fn whole_word_at_line_breaks() {
        let rope = Rope::from_str("foo\nbar foo\n");

        assert_eq!(
            find_next(&rope, &query("foo", true, true), 3),
            Some((8, 11))
        );
    }

    #[test]
    fn regex_table() {
        let rope = Rope::from_str("let a = 1;\r\nlet bb = 22;\nx");

        assert_eq!(find_all(&rope, &regex(r"\d+")), [(8, 9), (21, 23)]);

        // `^` and `$` work per line, with CRLF too.
        assert_eq!(find_all(&rope, &regex(r"^let")), [(0, 3), (12, 15)]);

        assert_eq!(find_all(&rope, &regex(r";$")), [(9, 10), (23, 24)]);

        // A search starting mid-line still sees the line start.
        assert_eq!(find_next(&rope, &regex(r"^let"), 1), Some((12, 15)));

        assert!(regex("(").compile().is_err());
    }

    #[test]
    fn matches_across_chunk_and_window_edges() {
        let text = format!("{}needle{}needle", "x".repeat(70_000), "漢".repeat(30_000));

        let rope = Rope::from_str(&text);

        let found = find_all(&rope, &query("NEEDLE", false, false));

        assert_eq!(found, [(70_000, 70_006), (100_006, 100_012)]);

        let lines = "ab\n".repeat(50_000);

        assert_eq!(
            find_all(&Rope::from_str(&lines), &regex("^a")).len(),
            50_000
        );
    }

    #[test]
    fn limit_and_cancel() {
        let rope = Rope::from_str(&"a ".repeat(100));

        let q = query("a", true, false);

        let cancel = AtomicBool::new(false);

        let (found, complete) = find_limited(&rope, &q, 10, &cancel).unwrap();

        assert_eq!((found.len(), complete), (10, false));

        cancel.store(true, Ordering::Relaxed);

        assert!(find_limited(&rope, &q, 10, &cancel).is_none());
    }

    #[test]
    fn replace_table() {
        let rope = Rope::from_str("fooBar foo_bar FOO");

        let q = Query {
            regex: true,
            ..query(r"(foo)(\w*)", false, false)
        };

        let changes =
            replace_all(&rope, &q, "<$2|$1|$&|$$>", false, &AtomicBool::new(false)).unwrap();

        let texts: Vec<&str> = changes.iter().map(|c| c.text.as_str()).collect();

        assert_eq!(
            texts,
            ["<Bar|foo|fooBar|$>", "<_bar|foo|foo_bar|$>", "<|FOO|FOO|$>"]
        );

        assert_eq!(expand(r"a\nb\\t\t", None), "a\nb\\t\t");

        assert_eq!(
            replacement_at(&rope, &query("bar", false, false), 11, "baz", true),
            Some(Change {
                start: 11,
                end: 14,
                text: "baz".into()
            })
        );

        assert_eq!(
            replace_in_str("one two", &query("two", true, false), "2", false).as_deref(),
            Some("one 2")
        );
    }

    #[test]
    fn preserve_case_table() {
        let cases = [
            ("FOO", "bar", "BAR"),
            ("foo", "Bar", "bar"),
            ("Foo", "bar", "Bar"),
            ("fOO", "Bar", "bar"),
            ("Foo-Bar", "baz-qux", "Baz-Qux"),
            ("foo_BAR", "baz_qux", "baz_QUX"),
            ("123", "abc", "abc"),
        ];

        for (matched, replace, expected) in cases {
            assert_eq!(
                with_case_of(matched, replace),
                expected,
                "{matched} {replace}"
            );
        }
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
