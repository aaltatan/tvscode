//! Test notation for text with selections.
//!
//! `|` is a cursor or a selection head. `[` before a head marks a forward selection's anchor,
//! `]` after a head marks a backward selection's anchor: `a[bc|d`, `a|bc]d`, `a|b|c`.

use crate::selection::{Range, Selection};

pub fn parse(marked: &str) -> (String, Selection) {
    let mut text = String::new();

    let mut ranges = Vec::new();

    let mut pending_anchor = None;

    let mut pending_head: Option<usize> = None;

    for c in marked.chars() {
        let pos = text.chars().count();

        match c {
            '[' => {
                if let Some(head) = pending_head.take() {
                    ranges.push(Range::cursor(head));
                }

                pending_anchor = Some(pos);
            }
            '|' => {
                if let Some(head) = pending_head.take() {
                    ranges.push(Range::cursor(head));
                }

                match pending_anchor.take() {
                    Some(anchor) => ranges.push(Range::new(anchor, pos)),
                    None => pending_head = Some(pos),
                }
            }
            ']' => {
                let head = pending_head.take().unwrap_or(pos);

                ranges.push(Range::new(pos, head));
            }
            _ => text.push(c),
        }
    }

    if let Some(head) = pending_head {
        ranges.push(Range::cursor(head));
    }

    (text, Selection::new(ranges, 0))
}

pub fn render(text: &str, selection: &Selection) -> String {
    let mut marks: Vec<(usize, u8, char)> = Vec::new();

    for r in selection.ranges() {
        if r.is_empty() {
            marks.push((r.head, 1, '|'));
        } else if r.anchor < r.head {
            marks.push((r.anchor, 0, '['));

            marks.push((r.head, 1, '|'));
        } else {
            marks.push((r.head, 1, '|'));

            marks.push((r.anchor, 2, ']'));
        }
    }

    marks.sort();

    let mut out = String::new();

    let mut marks = marks.into_iter().peekable();

    for (i, c) in text.chars().chain(std::iter::once('\0')).enumerate() {
        while let Some(&(pos, _, mark)) = marks.peek()
            && pos == i
        {
            out.push(mark);

            marks.next();
        }

        if c != '\0' {
            out.push(c);
        }
    }

    out
}

#[test]
fn round_trip() {
    for marked in ["ab|c", "a[bc|d", "a|bc]d", "|a|b|", "[ab|\n|c"] {
        let (text, selection) = parse(marked);

        assert_eq!(render(&text, &selection), marked);
    }
}
