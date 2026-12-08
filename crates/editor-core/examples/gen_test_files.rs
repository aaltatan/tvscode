//! Generates the files used by benchmarks and manual testing, and a folder of 100,000 files.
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

    write_folder(&out_dir.join("folder_100k"), 100, 1000)?;

    Ok(())
}

/// A project folder of `dirs` folders with `files` small files each.
fn write_folder(root: &Path, dirs: usize, files: usize) -> io::Result<()> {
    let last = root
        .join(format!("d{}", dirs - 1))
        .join(format!("f{}.txt", files - 1));

    if last.exists() {
        println!("{} exists, skipped", root.display());

        return Ok(());
    }

    for d in 0..dirs {
        let dir = root.join(format!("d{d}"));

        fs::create_dir_all(&dir)?;

        for f in 0..files {
            fs::write(dir.join(format!("f{f}.txt")), LINE)?;
        }
    }

    println!("{} written", root.display());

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
