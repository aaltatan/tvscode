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
    fn errors_report_the_line() {
        let err = parse("[\n// comment\n1 2]").unwrap_err();

        assert!(err.starts_with("line 3"), "{err}");
    }
}
