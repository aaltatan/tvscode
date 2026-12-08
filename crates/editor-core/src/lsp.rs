//! Language Server Protocol pieces with no process or terminal code: message framing, position
//! encodings, and conversions between LSP shapes and the editor's char offsets.
//!
//! Messages are `serde_json::Value`s; only the fields tvscode uses are read.

use std::io::{self, BufRead, Write};

use ropey::Rope;
use serde_json::{Value, json};

use crate::text;

/// How the `character` of an LSP position counts: UTF-8 bytes, UTF-16 code units (the default)
/// or chars.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    #[default]
    Utf16,
    Utf32,
}

impl Encoding {
    /// The server's choice from `capabilities.positionEncoding`; UTF-16 when absent.
    pub fn from_capabilities(capabilities: &Value) -> Self {
        match capabilities["positionEncoding"].as_str() {
            Some("utf-8") => Self::Utf8,
            Some("utf-32") => Self::Utf32,
            _ => Self::Utf16,
        }
    }
}

/// An LSP position: zero-based line and `character` in the server's encoding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

impl Position {
    pub fn to_json(self) -> Value {
        json!({ "line": self.line, "character": self.character })
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            line: u32::try_from(v["line"].as_u64()?).ok()?,
            character: u32::try_from(v["character"].as_u64()?).ok()?,
        })
    }
}

/// `{ start, end }` positions as JSON.
pub fn range_json(start: Position, end: Position) -> Value {
    json!({ "start": start.to_json(), "end": end.to_json() })
}

/// A `Range`'s two positions.
pub fn range_from_json(v: &Value) -> Option<(Position, Position)> {
    Some((
        Position::from_json(&v["start"])?,
        Position::from_json(&v["end"])?,
    ))
}

/// The LSP position of char offset `pos`. Costs a few rope lookups, whatever the line length.
pub fn position(rope: &Rope, pos: usize, encoding: Encoding) -> Position {
    let pos = pos.min(rope.len_chars());

    let line = rope.char_to_line(pos);

    let start = rope.line_to_char(line);

    let character = match encoding {
        Encoding::Utf8 => rope.char_to_byte(pos) - rope.line_to_byte(line),
        Encoding::Utf16 => rope.char_to_utf16_cu(pos) - rope.char_to_utf16_cu(start),
        Encoding::Utf32 => pos - start,
    };

    Position {
        line: line as u32,
        character: character as u32,
    }
}

/// The char offset of an LSP position, clamped to the document and to the line's content, as the
/// protocol asks. A position inside a char moves to its start.
pub fn offset(rope: &Rope, p: Position, encoding: Encoding) -> usize {
    let line = p.line as usize;

    if line >= rope.len_lines() {
        return rope.len_chars();
    }

    let start = rope.line_to_char(line);

    let end = text::line_end(rope, line);

    let units = p.character as usize;

    let pos = match encoding {
        Encoding::Utf8 => {
            let byte = (rope.line_to_byte(line) + units).min(rope.char_to_byte(end));

            rope.byte_to_char(byte)
        }
        Encoding::Utf16 => {
            let base = rope.char_to_utf16_cu(start);

            let cu = (base + units).min(rope.char_to_utf16_cu(end));

            rope.utf16_cu_to_char(cu)
        }
        Encoding::Utf32 => start + units,
    };

    pos.clamp(start, end)
}

/// One `textDocument/didChange` content change: replace `start..end` (in the document as it was
/// after the changes before it) with `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentChange {
    pub start: Position,
    pub end: Position,
    pub text: String,
}

impl ContentChange {
    pub fn to_json(&self) -> Value {
        json!({ "range": range_json(self.start, self.end), "text": self.text })
    }
}

/// What a document's server has to be told since it was last synced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Pending {
    #[default]
    Nothing,
    Changes(Vec<ContentChange>),
    /// The whole text was replaced, e.g. by a load: send it all.
    Full,
}

/// A file location from a server: `Location` or `LocationLink`, as a path and a range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub uri: String,
    pub start: Position,
    pub end: Position,
}

impl Location {
    pub fn from_json(v: &Value) -> Option<Self> {
        // A LocationLink's target selection range is the name, which is where VS Code goes.
        let (uri, range) = match v.get("targetUri") {
            Some(uri) => (
                uri,
                v.get("targetSelectionRange").unwrap_or(&v["targetRange"]),
            ),
            None => (&v["uri"], &v["range"]),
        };

        let (start, end) = range_from_json(range)?;

        Some(Self {
            uri: uri.as_str()?.to_string(),
            start,
            end,
        })
    }

    /// A definition or references result: one location, a list, or null.
    pub fn list(v: &Value) -> Vec<Self> {
        match v {
            Value::Array(items) => items.iter().filter_map(Self::from_json).collect(),
            Value::Null => Vec::new(),
            v => Self::from_json(v).into_iter().collect(),
        }
    }
}

/// Severity of a diagnostic: 1 error, 2 warning, 3 information, 4 hint.
pub type Severity = u8;

/// A diagnostic as published: its range is in the server's positions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub start: Position,
    pub end: Position,
    pub severity: Severity,
    pub message: String,
    pub source: Option<String>,
    pub code: Option<String>,
    /// The diagnostic as sent, for code action requests.
    pub raw: Value,
}

impl Diagnostic {
    pub fn from_json(v: &Value) -> Option<Self> {
        let (start, end) = range_from_json(&v["range"])?;

        let code = match &v["code"] {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        };

        Some(Self {
            start,
            end,
            severity: v["severity"].as_u64().map_or(1, |s| s.clamp(1, 4) as u8),
            message: v["message"].as_str()?.to_string(),
            source: v["source"].as_str().map(str::to_string),
            code,
            raw: v.clone(),
        })
    }

    /// "message  source(code)", as VS Code's problems list shows it.
    pub fn label(&self) -> String {
        let message = self.message.lines().next().unwrap_or_default();

        match (&self.source, &self.code) {
            (Some(s), Some(c)) => format!("{message}  {s}({c})"),
            (Some(s), None) => format!("{message}  {s}"),
            (None, Some(c)) => format!("{message}  ({c})"),
            (None, None) => message.to_string(),
        }
    }
}

/// A `TextEdit` as char offsets into `rope`.
pub fn text_edit(rope: &Rope, v: &Value, encoding: Encoding) -> Option<crate::Change> {
    let (start, end) = range_from_json(&v["range"])?;

    let (start, end) = (offset(rope, start, encoding), offset(rope, end, encoding));

    Some(crate::Change {
        start: start.min(end),
        end: start.max(end),
        text: v["newText"].as_str()?.to_string(),
    })
}

/// A file path as a `file://` URI: percent-encoded, with Windows drive letters as `/c%3A/`... as
/// VS Code writes them.
pub fn path_to_uri(path: &std::path::Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");

    let s = s.strip_prefix("//?/").unwrap_or(&s);

    let mut out = String::from("file://");

    if !s.starts_with('/') {
        out.push('/');
    }

    for (i, b) in s.bytes().enumerate() {
        let keep = b.is_ascii_alphanumeric() || b"-._~/".contains(&b);

        // A drive letter's colon stays as is; servers expect `file:///c:/...` or `%3A`.
        if keep || (b == b':' && i == 1) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }

    out
}

/// The path of a `file://` URI; `None` for other schemes.
pub fn uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;

    // `file://host/share` is a UNC path; a local one has an empty host.
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);

    let bytes = rest.as_bytes();

    let mut decoded = Vec::with_capacity(bytes.len());

    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = rest
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            decoded.push(b);

            i += 3;

            continue;
        }

        decoded.push(bytes[i]);

        i += 1;
    }

    let s = String::from_utf8(decoded).ok()?;

    // `/c:/x` is `c:/x` on Windows.
    let windows = s.len() > 2 && s.as_bytes()[2] == b':' && s.starts_with('/');

    let s = if cfg!(windows) && windows {
        &s[1..]
    } else {
        &s
    };

    Some(std::path::PathBuf::from(if cfg!(windows) {
        s.replace('/', "\\")
    } else {
        s.to_string()
    }))
}

/// Writes one message with its `Content-Length` header.
pub fn write_message(w: &mut impl Write, msg: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(msg)?;

    write!(w, "Content-Length: {}\r\n\r\n", body.len())?;

    w.write_all(&body)?;

    w.flush()
}

/// Reads one message. `None` at the end of the stream.
pub fn read_message(r: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length = None;

    let mut line = String::new();

    loop {
        line.clear();

        if r.read_line(&mut line)? == 0 {
            return Ok(None);
        }

        let header = line.trim_end();

        if header.is_empty() {
            if length.is_some() {
                break;
            }

            // Stray blank lines before a header are skipped.
            continue;
        }

        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }

    let mut body = vec![0; length.unwrap_or(0)];

    r.read_exact(&mut body)?;

    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Plain text of hover contents: `MarkupContent`, a `MarkedString` or a list of them. Code fences
/// are dropped and the code kept, so the text reads like VS Code's rendered hover.
pub fn hover_text(v: &Value) -> String {
    let parts: Vec<String> = match v {
        Value::Array(items) => items.iter().map(hover_text).collect(),
        Value::String(s) => vec![s.clone()],
        Value::Object(o) => match (o.get("value"), o.get("language")) {
            (Some(Value::String(s)), _) => vec![s.clone()],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };

    let joined = parts
        .iter()
        .filter(|p| !p.trim().is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join("\n---\n");

    let mut out = Vec::new();

    for line in joined.lines() {
        if line.trim_start().starts_with("```") {
            continue;
        }

        let line = line.trim_end();

        // Headings lose their marks; escaped markdown characters lose the backslash.
        let line = line.trim_start_matches('#').trim_start_matches(' ');

        out.push(unescape_markdown(line));
    }

    // Blank lines at the ends say nothing.
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }

    let first = out.iter().position(|l| !l.is_empty()).unwrap_or(out.len());

    out[first..].join("\n")
}

fn unescape_markdown(line: &str) -> String {
    let mut out = String::with_capacity(line.len());

    let mut chars = line.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && next.is_ascii_punctuation()
        {
            out.push(next);

            chars.next();

            continue;
        }

        out.push(c);
    }

    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn positions_in_each_encoding() {
        // "a€😀b": € is 3 UTF-8 bytes and 1 UTF-16 unit; 😀 is 4 bytes and 2 units.
        let rope = Rope::from_str("x\na€😀b\n");

        let cases = [
            (2, (1, 0), (1, 0), (1, 0)),
            (3, (1, 1), (1, 1), (1, 1)),
            (4, (1, 4), (1, 2), (1, 2)),
            (5, (1, 8), (1, 4), (1, 3)),
            (6, (1, 9), (1, 5), (1, 4)),
        ];

        for (pos, utf8, utf16, utf32) in cases {
            for (enc, (line, character)) in [
                (Encoding::Utf8, utf8),
                (Encoding::Utf16, utf16),
                (Encoding::Utf32, utf32),
            ] {
                let p = position(&rope, pos, enc);

                assert_eq!(p, Position { line, character }, "{pos} {enc:?}");

                assert_eq!(offset(&rope, p, enc), pos, "{pos} {enc:?}");
            }
        }
    }

    #[test]
    fn offsets_clamp() {
        let rope = Rope::from_str("ab\r\ncd");

        let at = |line, character| offset(&rope, Position { line, character }, Encoding::Utf16);

        // Past the end of a line stays before its line break; past the last line is the end.
        assert_eq!(at(0, 9), 2);

        assert_eq!(at(1, 9), 6);

        assert_eq!(at(7, 0), 6);

        // Inside a surrogate pair moves to the char's start.
        let rope = Rope::from_str("😀x");

        assert_eq!(
            offset(
                &rope,
                Position {
                    line: 0,
                    character: 1
                },
                Encoding::Utf16
            ),
            0
        );
    }

    #[test]
    fn framing_round_trip() {
        let msgs = [json!({ "id": 1, "method": "a" }), json!({ "x": "ü\r\n" })];

        let mut buf = Vec::new();

        for m in &msgs {
            write_message(&mut buf, m).unwrap_or_default();
        }

        let mut r = io::Cursor::new(buf);

        for m in &msgs {
            assert_eq!(read_message(&mut r).ok().flatten().as_ref(), Some(m));
        }

        assert!(matches!(read_message(&mut r), Ok(None)));
    }

    #[test]
    fn uris() {
        let path = if cfg!(windows) {
            std::path::PathBuf::from(r"C:\a b\c#.rs")
        } else {
            std::path::PathBuf::from("/a b/c#.rs")
        };

        let uri = path_to_uri(&path);

        assert!(uri.starts_with("file:///"));

        assert!(uri.contains("a%20b/c%23.rs"));

        assert_eq!(uri_to_path(&uri), Some(path));

        assert_eq!(uri_to_path("untitled:x"), None);
    }

    #[test]
    fn hover_markdown() {
        let v = json!({ "kind": "markdown", "value": "```rust\nfn a()\n```\n\n# Docs\nSays \\*hi\\*\n" });

        assert_eq!(hover_text(&v), "fn a()\n\nDocs\nSays *hi*");

        let v = json!([{ "language": "c", "value": "int x" }, "plain"]);

        assert_eq!(hover_text(&v), "int x\n---\nplain");
    }

    fn text_strategy() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            prop_oneof![
                Just("a"),
                Just("é"),
                Just("€"),
                Just("😀"),
                Just("\n"),
                Just("\r\n"),
                Just("\r"),
            ],
            0..30,
        )
        .prop_map(|v| v.concat())
    }

    proptest! {
        /// Every char offset survives a round trip through each encoding.
        #[test]
        fn position_round_trip(text in text_strategy()) {
            let rope = Rope::from_str(&text);

            for pos in 0..=rope.len_chars() {
                // A position between `\r` and `\n` is inside a line break, which LSP cannot name.
                if pos > 0 && pos < rope.len_chars() && rope.char(pos - 1) == '\r' && rope.char(pos) == '\n' {
                    continue;
                }

                for enc in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
                    let p = position(&rope, pos, enc);

                    let line_end = text::line_end(&rope, p.line as usize);

                    // Positions on a line break clamp to the line's end.
                    prop_assert_eq!(offset(&rope, p, enc), pos.min(line_end));
                }
            }
        }
    }
}
