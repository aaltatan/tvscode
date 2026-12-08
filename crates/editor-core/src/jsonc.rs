//! JSON with comments and trailing commas, as VS Code's settings and keybindings files allow.

use serde_json::Value;

/// Parses JSONC: `//` and `/* */` comments and trailing commas are accepted.
pub fn parse(src: &str) -> Result<Value, String> {
    serde_json::from_str(&strip(src)).map_err(|e| format!("line {}: {e}", e.line()))
}

/// Replaces comments and trailing commas with spaces, keeping newlines so error lines stay right.
fn strip(src: &str) -> String {
    let bytes = src.as_bytes();

    let mut out = String::with_capacity(src.len());

    let mut i = 0;

    // Byte index in `out` of the last comma outside strings, while only whitespace follows it.
    let mut pending_comma: Option<usize> = None;

    while i < bytes.len() {
        let b = bytes[i];

        match b {
            b'"' => {
                let start = i;

                i += 1;

                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }

                i = (i + 1).min(bytes.len());

                out.push_str(&src[start..i]);

                pending_comma = None;

                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }

                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;

                while i < bytes.len() && !(bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/')) {
                    if bytes[i] == b'\n' {
                        out.push('\n');
                    }

                    i += 1;
                }

                i = (i + 2).min(bytes.len());

                continue;
            }
            b',' => pending_comma = Some(out.len()),
            b']' | b'}' => {
                if let Some(at) = pending_comma.take() {
                    out.replace_range(at..at + 1, " ");
                }
            }
            _ if b.is_ascii_whitespace() => {}
            _ => pending_comma = None,
        }

        // Copy one whole UTF-8 character.
        let len = src[i..].chars().next().map_or(1, char::len_utf8);

        out.push_str(&src[i..i + len]);

        i += len;
    }

    out
}

/// Sets a top-level key of a JSONC object to `value` (JSON text), keeping everything else,
/// comments included, as VS Code does when it writes a setting. An empty file becomes an object
/// with that key.
pub fn set_top_level(src: &str, key: &str, value: &str) -> Result<String, String> {
    let quoted = serde_json::to_string(key).map_err(|e| e.to_string())?;

    if src.trim().is_empty() {
        return Ok(format!("{{\n    {quoted}: {value}\n}}\n"));
    }

    if !parse(src)?.is_object() {
        return Err("expected a JSON object".into());
    }

    let b = src.as_bytes();

    // The source parses as an object, so the walk below stays in bounds.
    let mut i = skip_blank(b, 0) + 1;

    // The end of the last member (or the `{`), where a new key goes.
    let mut last = i;

    loop {
        i = skip_blank(b, i);

        if b[i] == b'}' {
            break;
        }

        if b[i] == b',' {
            i += 1;

            continue;
        }

        let key_end = skip_string(b, i);

        let found = serde_json::from_str::<String>(&src[i..key_end]).is_ok_and(|k| k == key);

        // Past the colon to the value.
        let start = skip_blank(b, skip_blank(b, key_end) + 1);

        let end = skip_value(b, start);

        if found {
            return Ok(format!("{}{value}{}", &src[..start], &src[end..]));
        }

        last = end;

        i = end;
    }

    let comma = if b[skip_blank(b, 0)..last].ends_with(b"{") {
        ""
    } else {
        ","
    };

    Ok(format!(
        "{}{comma}\n    {quoted}: {value}{}",
        &src[..last],
        &src[last..]
    ))
}

/// Skips whitespace and comments.
fn skip_blank(b: &[u8], mut i: usize) -> usize {
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;

                while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                    i += 1;
                }

                i = (i + 2).min(b.len());
            }
            c if c.is_ascii_whitespace() => i += 1,
            _ => break,
        }
    }

    i
}

/// From an opening quote to just past the closing one.
fn skip_string(b: &[u8], mut i: usize) -> usize {
    i += 1;

    while i < b.len() && b[i] != b'"' {
        i += if b[i] == b'\\' { 2 } else { 1 };
    }

    (i + 1).min(b.len())
}

/// From the start of a value to just past its end.
fn skip_value(b: &[u8], mut i: usize) -> usize {
    match b.get(i) {
        Some(b'"') => skip_string(b, i),
        Some(b'{' | b'[') => {
            let mut depth = 0;

            while i < b.len() {
                match b[i] {
                    b'"' => {
                        i = skip_string(b, i);

                        continue;
                    }
                    b'/' if matches!(b.get(i + 1), Some(b'/' | b'*')) => {
                        i = skip_blank(b, i);

                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;

                        if depth == 0 {
                            return i + 1;
                        }
                    }
                    _ => {}
                }

                i += 1;
            }

            i
        }
        _ => {
            while i < b.len()
                && !matches!(b[i], b',' | b'}' | b']' | b'/')
                && !b[i].is_ascii_whitespace()
            {
                i += 1;
            }

            i
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn jsonc_table() {
        let cases = [
            ("[1, 2,]", json!([1, 2])),
            ("// c\n{\"a\": 1, /* x */ }", json!({"a": 1})),
            (
                "[\"// not a comment\", \"a,]\"]",
                json!(["// not a comment", "a,]"]),
            ),
            (
                "[\"esc \\\" quote\", /* multi\nline */ 3 , ]",
                json!(["esc \" quote", 3]),
            ),
            ("{\"é\": \"ü\"}", json!({"é": "ü"})),
        ];

        for (src, expected) in cases {
            assert_eq!(parse(src).unwrap(), expected, "{src}");
        }
    }

    #[test]
    fn set_top_level_keeps_comments() {
        let cases = [
            (
                "",
                "{
    \"k\": 1
}
",
            ),
            (
                "{}",
                "{
    \"k\": 1}",
            ),
            (
                "{
  // note
  \"a\": [1, {\"k\": 2}], /* x */
}",
                "{
  // note
  \"a\": [1, {\"k\": 2}],
    \"k\": 1, /* x */
}",
            ),
            (
                "{ \"k\": \"old\" // c
, \"b\": true }",
                "{ \"k\": 1 // c
, \"b\": true }",
            ),
            ("{\"a\": {}, \"k\": {\"x\": [ ]}}", "{\"a\": {}, \"k\": 1}"),
        ];

        for (src, expected) in cases {
            let out = set_top_level(src, "k", "1").unwrap();

            assert_eq!(out, expected, "{src:?}");

            assert_eq!(parse(&out).unwrap()["k"], 1);
        }

        assert!(set_top_level("[1]", "k", "1").is_err());
    }

    #[test]
    fn errors_report_the_line() {
        let err = parse("[\n// comment\n1 2]").unwrap_err();

        assert!(err.starts_with("line 3"), "{err}");
    }
}
