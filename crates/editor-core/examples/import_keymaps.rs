//! Rebuilds `assets/keybindings/{windows,macos,linux}.json` from VS Code's exported defaults.
//!
//! cargo run -p editor-core --example import_keymaps -- <dir with windows.json, macos.json, linux.json> [commit]
//!
//! The input files are the dumps from github.com/codebling/vs-code-default-keybindings.
//! Commands contributed by VS Code's built-in extensions are dropped, keeping Code-OSS core only.

use std::path::{Path, PathBuf};
use std::{env, fs, io};

use editor_core::jsonc;
use serde_json::Value;

/// Command prefixes of built-in extensions (markdown-language-features, git, references-view, emmet).
const EXTENSION_PREFIXES: [&str; 4] = ["markdown.", "git.", "references-view.", "editor.emmet."];

fn main() -> io::Result<()> {
    let mut args = env::args().skip(1);

    let Some(src_dir) = args.next().map(PathBuf::from) else {
        eprintln!("usage: import_keymaps <dir> [source commit]");

        std::process::exit(2);
    };

    let commit = args.next().unwrap_or_else(|| "unknown".into());

    let out_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/keybindings");

    for platform in ["windows", "macos", "linux"] {
        let src = fs::read_to_string(src_dir.join(format!("{platform}.json")))?;

        let title = src
            .lines()
            .next()
            .unwrap_or_default()
            .trim_start_matches("//")
            .trim();

        let entries = match jsonc::parse(&src) {
            Ok(Value::Array(entries)) => entries,
            other => return Err(io::Error::other(format!("{platform}: {other:?}"))),
        };

        let kept: Vec<String> = entries
            .iter()
            .filter(|e| {
                let command = e["command"]
                    .as_str()
                    .unwrap_or_default()
                    .trim_start_matches('-');

                !EXTENSION_PREFIXES.iter().any(|p| command.starts_with(p))
            })
            .map(Value::to_string)
            .collect();

        let out = format!(
            "// {title}.\n\
             // Source: github.com/codebling/vs-code-default-keybindings at {commit}, imported with\n\
             // the import_keymaps example. Bindings of built-in extensions are removed.\n\
             [\n{}\n]\n",
            kept.join(",\n")
        );

        fs::write(out_dir.join(format!("{platform}.json")), out)?;

        println!("{platform}: kept {} of {}", kept.len(), entries.len());
    }

    Ok(())
}
