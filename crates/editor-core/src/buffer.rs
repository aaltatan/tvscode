//! Text storage, file loading and saving.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use ropey::Rope;

use crate::change::ChangeSet;

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::Crlf => "\r\n",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::Crlf => "CRLF",
        }
    }

    /// Used for files without any line ending, like VS Code's `files.eol: auto`.
    pub const fn platform() -> Self {
        if cfg!(windows) {
            LineEnding::Crlf
        } else {
            LineEnding::Lf
        }
    }
}

/// The text keeps its line endings exactly as loaded, so mixed endings survive a save.
/// New line breaks use `line_ending`, detected from the first line break in the file.
#[derive(Clone, Debug)]
pub struct Buffer {
    text: Rope,
    line_ending: LineEnding,
    has_bom: bool,
    read_only: bool,
}

impl Buffer {
    pub fn from_text(text: &str) -> Self {
        Self::from_rope(Rope::from_str(text), false)
    }

    /// Reads a UTF-8 file. A file that is not valid UTF-8 opens lossily and read-only,
    /// so saving can never replace the invalid bytes.
    pub fn load(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;

        match Rope::from_reader(BufReader::with_capacity(1 << 20, file)) {
            Ok(text) => Ok(Self::from_rope(text, false)),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let bytes = fs::read(path)?;

                Ok(Self::from_rope(
                    Rope::from_str(&String::from_utf8_lossy(&bytes)),
                    true,
                ))
            }
            Err(e) => Err(e),
        }
    }

    fn from_rope(mut text: Rope, read_only: bool) -> Self {
        let has_bom = text.len_chars() > 0 && text.char(0) == '\u{FEFF}';

        if has_bom {
            text.remove(0..1);
        }

        let line_ending = detect_line_ending(&text);

        Self {
            text,
            line_ending,
            has_bom,
            read_only,
        }
    }

    pub fn text(&self) -> &Rope {
        &self.text
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn has_bom(&self) -> bool {
        self.has_bom
    }

    pub fn read_only(&self) -> bool {
        self.read_only
    }

    pub fn apply(&mut self, changes: &ChangeSet) {
        changes.apply(&mut self.text);
    }

    /// Writes to a temporary file next to the target, then renames it over the target,
    /// so a failed or interrupted save never leaves a half-written file.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if self.read_only {
            return Err(io::Error::other(
                "the file is not valid UTF-8 and is open read-only",
            ));
        }

        // Write through symlinks instead of replacing them.
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());

        let tmp = temp_path(&target);

        let result = self.write_to(&tmp).and_then(|()| {
            if let Ok(meta) = fs::metadata(&target) {
                fs::set_permissions(&tmp, meta.permissions())?;
            }

            fs::rename(&tmp, &target)
        });

        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }

        result
    }

    fn write_to(&self, path: &Path) -> io::Result<()> {
        let mut out = BufWriter::with_capacity(1 << 20, File::create(path)?);

        if self.has_bom {
            out.write_all(UTF8_BOM)?;
        }

        for chunk in self.text.chunks() {
            out.write_all(chunk.as_bytes())?;
        }

        out.into_inner().map_err(|e| e.into_error())?.sync_all()
    }
}

fn detect_line_ending(text: &Rope) -> LineEnding {
    if text.len_lines() < 2 {
        return LineEnding::platform();
    }

    let first_break_end = text.line_to_char(1);

    if first_break_end >= 2 && text.slice(first_break_end - 2..first_break_end) == "\r\n" {
        LineEnding::Crlf
    } else {
        LineEnding::Lf
    }
}

fn temp_path(target: &Path) -> PathBuf {
    let mut name = std::ffi::OsString::from(".");

    name.push(target.file_name().unwrap_or_default());

    name.push(".tvscode-save");

    target.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tvscode-test-{}", std::process::id()));

        fs::create_dir_all(&dir).unwrap();

        let path = dir.join(name);

        fs::write(&path, bytes).unwrap();

        path
    }

    #[test]
    fn detects_line_endings() {
        let cases = [
            ("a\nb\r\n", LineEnding::Lf),
            ("a\r\nb\n", LineEnding::Crlf),
            ("", LineEnding::platform()),
            ("no break", LineEnding::platform()),
        ];

        for (text, expected) in cases {
            assert_eq!(Buffer::from_text(text).line_ending(), expected, "{text:?}");
        }
    }

    #[test]
    fn save_round_trips_bytes() {
        let cases: [&[u8]; 4] = [
            b"plain\nlf\n",
            b"crlf\r\nfile\r\n",
            b"\xEF\xBB\xBFwith bom\r\nmixed\n",
            b"",
        ];

        for (i, bytes) in cases.into_iter().enumerate() {
            let path = temp_file(&format!("roundtrip{i}.txt"), bytes);

            let buffer = Buffer::load(&path).unwrap();

            assert!(!buffer.read_only());

            buffer.save(&path).unwrap();

            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn bom_is_not_part_of_the_text() {
        let path = temp_file("bom.txt", b"\xEF\xBB\xBFab");

        let buffer = Buffer::load(&path).unwrap();

        assert!(buffer.has_bom());

        assert_eq!(buffer.text().to_string(), "ab");
    }

    #[test]
    fn invalid_utf8_opens_read_only_and_refuses_to_save() {
        let bytes = b"ok \xFF\xFE bad\n";

        let path = temp_file("invalid.txt", bytes);

        let buffer = Buffer::load(&path).unwrap();

        assert!(buffer.read_only());

        assert_eq!(buffer.text().to_string(), "ok \u{FFFD}\u{FFFD} bad\n");

        assert!(buffer.save(&path).is_err());

        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn save_creates_new_file() {
        let path = temp_file("placeholder.txt", b"");

        let new_path = path.with_file_name("created.txt");

        let _ = fs::remove_file(&new_path);

        Buffer::from_text("new\n").save(&new_path).unwrap();

        assert_eq!(fs::read(&new_path).unwrap(), b"new\n");
    }
}
