//! Per-language editing settings: comment tokens and auto-closing pairs.
//!
//! shortcut: detection by file extension and a small built-in table; Phase 6 replaces detection
//! with extension, file name and shebang matching and adds the full grammar list.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    /// VS Code's language ID, for `editorLangId`.
    pub id: &'static str,
    pub line_comment: Option<&'static str>,
    pub block_comment: Option<(&'static str, &'static str)>,
    /// `()`, `[]` and `{}` auto-close, surround, and indent on Enter.
    pub brackets: bool,
    /// Quote characters that auto-close and surround.
    pub quotes: &'static str,
}

impl Language {
    /// The name VS Code shows in the status bar.
    pub fn name(&self) -> &'static str {
        match self.id {
            "rust" => "Rust",
            "c" => "C",
            "cpp" => "C++",
            "csharp" => "C#",
            "java" => "Java",
            "go" => "Go",
            "javascript" => "JavaScript",
            "typescript" => "TypeScript",
            "json" => "JSON",
            "css" => "CSS",
            "python" => "Python",
            "shellscript" => "Shell Script",
            "yaml" => "YAML",
            "toml" => "TOML",
            "ruby" => "Ruby",
            "sql" => "SQL",
            "lua" => "Lua",
            "html" => "HTML",
            "markdown" => "Markdown",
            _ => "Plain Text",
        }
    }
}

pub const PLAINTEXT: Language = Language {
    id: "plaintext",
    line_comment: None,
    block_comment: None,
    brackets: false,
    quotes: "",
};

/// (line comment, block comment)
type Comments = (Option<&'static str>, Option<(&'static str, &'static str)>);

const C_STYLE: Comments = (Some("//"), Some(("/*", "*/")));

const HASH: Comments = (Some("#"), None);

const MARKUP: Comments = (None, Some(("<!--", "-->")));

/// (extensions, language)
const TABLE: &[(&[&str], &str, Comments, bool, &str)] = &[
    (&["rs"], "rust", C_STYLE, true, "\""),
    (&["c", "h"], "c", C_STYLE, true, "\"'"),
    (
        &["cc", "cpp", "cxx", "hpp", "hh", "hxx"],
        "cpp",
        C_STYLE,
        true,
        "\"'",
    ),
    (&["cs"], "csharp", C_STYLE, true, "\"'"),
    (&["java"], "java", C_STYLE, true, "\"'"),
    (&["go"], "go", C_STYLE, true, "\"'`"),
    (
        &["js", "mjs", "cjs", "jsx"],
        "javascript",
        C_STYLE,
        true,
        "\"'`",
    ),
    (
        &["ts", "mts", "cts", "tsx"],
        "typescript",
        C_STYLE,
        true,
        "\"'`",
    ),
    (&["json", "jsonc"], "json", C_STYLE, true, "\""),
    (
        &["css", "scss", "less"],
        "css",
        (None, Some(("/*", "*/"))),
        true,
        "\"'",
    ),
    (
        &["py", "pyw"],
        "python",
        (Some("#"), Some(("\"\"\"", "\"\"\""))),
        true,
        "\"'",
    ),
    (&["sh", "bash", "zsh"], "shellscript", HASH, true, "\"'`"),
    (&["yml", "yaml"], "yaml", HASH, true, "\"'"),
    (&["toml"], "toml", HASH, true, "\"'"),
    (&["rb"], "ruby", HASH, true, "\"'`"),
    (
        &["sql"],
        "sql",
        (Some("--"), Some(("/*", "*/"))),
        true,
        "\"'",
    ),
    (
        &["lua"],
        "lua",
        (Some("--"), Some(("--[[", "]]"))),
        true,
        "\"'",
    ),
    (&["html", "htm", "xml", "svg"], "html", MARKUP, true, "\"'"),
    (&["md", "markdown"], "markdown", MARKUP, true, ""),
];

pub fn from_path(path: &Path) -> Language {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return PLAINTEXT;
    };

    let ext = ext.to_ascii_lowercase();

    TABLE
        .iter()
        .find(|(exts, ..)| exts.contains(&ext.as_str()))
        .map_or(PLAINTEXT, |&(_, id, (line, block), brackets, quotes)| {
            Language {
                id,
                line_comment: line,
                block_comment: block,
                brackets,
                quotes,
            }
        })
}

pub fn by_id(id: &str) -> Language {
    TABLE
        .iter()
        .find(|(_, lang_id, ..)| *lang_id == id)
        .and_then(|(exts, ..)| exts.first())
        .map_or(PLAINTEXT, |ext| from_path(Path::new(&format!("x.{ext}"))))
}

/// Detects `(insert_spaces, tab_size)` from the first lines, like VS Code's `detectIndentation`.
/// `None` when no line is indented.
pub fn detect_indentation(text: &ropey::Rope) -> Option<(bool, usize)> {
    let mut tab_lines = 0;

    let mut space_lines = 0;

    // Counts of the indentation step between consecutive space-indented lines, by size 1..=8.
    let mut steps = [0usize; 9];

    let mut prev_spaces = 0;

    for line in text.lines().take(10_000) {
        let mut spaces = 0usize;

        let mut first = None;

        for c in line.chars() {
            match c {
                ' ' => spaces += 1,
                '\t' => {
                    first.get_or_insert('\t');

                    break;
                }
                _ => break,
            }

            first.get_or_insert(' ');
        }

        if line.chars().all(char::is_whitespace) {
            continue;
        }

        match first {
            Some('\t') => tab_lines += 1,
            Some(_) => space_lines += 1,
            None => {}
        }

        let step = spaces.abs_diff(prev_spaces);

        if (1..=8).contains(&step) && first != Some('\t') {
            steps[step] += 1;
        }

        prev_spaces = spaces;
    }

    if tab_lines == 0 && space_lines == 0 {
        return None;
    }

    if tab_lines > space_lines {
        return Some((false, 4));
    }

    // Prefer 4, then 2, then 8 on ties, then any other step.
    let size = [4, 2, 8, 3, 6, 5, 7, 1]
        .into_iter()
        .max_by_key(|&s| (steps[s], s == 4, s == 2))
        .unwrap_or(4);

    Some((true, if steps[size] == 0 { 4 } else { size }))
}

#[cfg(test)]
mod tests {
    use ropey::Rope;

    use super::*;

    #[test]
    fn languages() {
        assert_eq!(from_path(Path::new("src/main.RS")).id, "rust");

        assert_eq!(from_path(Path::new("notes.txt")).id, "plaintext");

        assert_eq!(from_path(Path::new("Makefile")).id, "plaintext");

        assert_eq!(by_id("python").line_comment, Some("#"));
    }

    #[test]
    fn indentation() {
        let cases = [
            ("a\n  b\n    c\n  d\n", Some((true, 2))),
            ("a\n    b\n        c\n", Some((true, 4))),
            ("a\n\tb\n\t\tc\n  d\n", Some((false, 4))),
            ("a\nb\n", None),
        ];

        for (text, expected) in cases {
            assert_eq!(
                detect_indentation(&Rope::from_str(text)),
                expected,
                "{text:?}"
            );
        }
    }
}
