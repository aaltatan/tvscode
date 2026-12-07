//! Words as VS Code sees them with the default `editor.wordSeparators`.

pub const SEPARATORS: &str = "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Whitespace,
    Separator,
    Regular,
}

pub fn class(c: char) -> Class {
    if matches!(c, ' ' | '\t' | '\n' | '\r') {
        Class::Whitespace
    } else if SEPARATORS.contains(c) {
        Class::Separator
    } else {
        Class::Regular
    }
}

/// A run of regular or of separator characters, in char indices of its line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word {
    pub start: usize,
    pub end: usize,
    pub separator: bool,
    /// Class of the character right after the word, if any.
    pub next: Option<Class>,
}

impl Word {
    /// VS Code skips a single separator followed by a regular character, like the `.` in `a.b`.
    pub fn is_lone_separator(&self) -> bool {
        self.separator && self.end - self.start == 1 && self.next == Some(Class::Regular)
    }
}

pub fn words(line: &[char]) -> Vec<Word> {
    let mut words = Vec::new();

    let mut i = 0;

    while i < line.len() {
        let c = class(line[i]);

        if c == Class::Whitespace {
            i += 1;

            continue;
        }

        let start = i;

        while i < line.len() && class(line[i]) == c {
            i += 1;
        }

        words.push(Word {
            start,
            end: i,
            separator: c == Class::Separator,
            next: line.get(i).map(|&ch| class(ch)),
        });
    }

    words
}

/// The run of regular characters at `idx` or ending at `idx`, like VS Code's word at position.
pub fn word_at(line: &[char], idx: usize) -> Option<(usize, usize)> {
    let regular = |i: usize| line.get(i).is_some_and(|&c| class(c) == Class::Regular);

    let at = if regular(idx) {
        idx
    } else if idx > 0 && regular(idx - 1) {
        idx - 1
    } else {
        return None;
    };

    let mut start = at;

    while start > 0 && regular(start - 1) {
        start -= 1;
    }

    let mut end = at;

    while regular(end) {
        end += 1;
    }

    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_word_at() {
        let line: Vec<char> = "  foo.bar  ==x".chars().collect();

        let found: Vec<(usize, usize, bool)> = words(&line)
            .iter()
            .map(|w| (w.start, w.end, w.separator))
            .collect();

        assert_eq!(
            found,
            [
                (2, 5, false),
                (5, 6, true),
                (6, 9, false),
                (11, 13, true),
                (13, 14, false)
            ]
        );

        assert_eq!(word_at(&line, 3), Some((2, 5)));

        assert_eq!(word_at(&line, 5), Some((2, 5)));

        assert_eq!(word_at(&line, 0), None);

        assert_eq!(word_at(&line, 14), Some((13, 14)));
    }
}
