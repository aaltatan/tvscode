//! Generates the files used by benchmarks and manual testing.
//!
//! cargo run --release -p editor-core --example gen_test_files -- [out_dir]
//!
//! Default out_dir is `target/testfiles`. Existing files of the right size are skipped.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

const LINE: &[u8] = b"    let value = compute(index, &mut state); // some typical source text\n";

const KB: u64 = 1024;

const MB: u64 = 1024 * KB;

const GB: u64 = 1024 * MB;

fn main() -> io::Result<()> {
    let out_dir = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target/testfiles"));

    fs::create_dir_all(&out_dir)?;

    write_lines(&out_dir.join("1kb.txt"), KB)?;

    write_lines(&out_dir.join("10mb.txt"), 10 * MB)?;

    write_lines(&out_dir.join("1gb.txt"), GB)?;

    write_long_line(&out_dir.join("long_line.txt"), 10 * MB)?;

    Ok(())
}

/// Repeats `LINE` until the file is exactly `size` bytes (the last line may be cut short).
fn write_lines(path: &Path, size: u64) -> io::Result<()> {
    write_repeated(path, size, LINE)
}

/// One line of `size` bytes with no newline.
fn write_long_line(path: &Path, size: u64) -> io::Result<()> {
    write_repeated(path, size, &LINE[..LINE.len() - 1])
}

fn write_repeated(path: &Path, size: u64, chunk: &[u8]) -> io::Result<()> {
    if fs::metadata(path).is_ok_and(|m| m.len() == size) {
        println!("{} exists, skipped", path.display());

        return Ok(());
    }

    let mut out = BufWriter::with_capacity(MB as usize, File::create(path)?);

    let mut remaining = size;

    while remaining > 0 {
        let n = remaining.min(chunk.len() as u64) as usize;

        out.write_all(&chunk[..n])?;

        remaining -= n as u64;
    }

    out.flush()?;

    println!("{} written", path.display());

    Ok(())
}
