# Changelog

All notable changes to tvscode are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [0.1.0-beta.1] - 2026-12-10

First beta, for testing. Expect rough edges, and please report them as GitHub issues.

### Added

- **Editing:** a rope buffer with UTF-8 and line ending detection (LF and CRLF, kept on save). Multi-cursor and column selection, line operations (move, copy, delete, join), indent and outdent, comment toggling, auto-closing pairs, case transforms, undo and redo that restore selections.
- **Commands and keys:** every action is a command with VS Code's ID. VS Code's default keymaps for Windows, macOS and Linux are included, with chords, `when` clauses and negative bindings. Your own `keybindings.json` loads unchanged and reloads when it changes on disk.
- **Files and layout:** tabs with preview mode and dirty markers, split editor groups, a file explorer that respects `.gitignore`, save, save as, save all, file watching and a status bar.
- **Navigation and search:** quick open, the command palette, go to line and go to symbol. Find and replace with regex, case, whole word and preserve case. Search and replace across files with ripgrep's crates, and cursor history.
- **Syntax and themes:**
  - tree-sitter highlighting for Rust, Python, JavaScript, TypeScript, JSON, TOML, YAML, Markdown, HTML, CSS, C, C++, Go and Bash.
  - Bracket matching, bracket pair colours, indent guides, folding and syntax-aware expand selection.
  - VS Code's Dark+ and Light+ themes, and support for importing VS Code colour themes.
- **Configuration:**
  - `settings.json` in VS Code's format, with per-language overrides.
  - Mouse support and word wrap.
  - Sessions that restore editors, layout and cursors; hot exit for unsaved changes.
  - A scrollbar with find, cursor and problem marks.
- **Language servers:** diagnostics and the Problems view, completion with snippets, signature help, hover, go to definition, references, rename, code actions, formatting and workspace symbols. Built-in setups for rust-analyzer, gopls, clangd, pyright or pylsp, and typescript-language-server.
- `tvscode --check-keys` lists the shortcuts your terminal cannot deliver. `tvscode --version` prints the version.
- Release archives for x86-64 Linux, macOS on Apple silicon and Intel, and x86-64 Windows.

### Known limitations

- No peek views. Peeking goes to the location, and several results open in the References view.
- Some VS Code commands bound in the default keymaps are not implemented yet. See [docs/unimplemented-commands.md](docs/unimplemented-commands.md).
- Full keyboard support needs a terminal with the Kitty keyboard protocol, or Windows Terminal. See [docs/terminals.md](docs/terminals.md).

[0.1.0-beta.1]: https://github.com/aaltatan/tvscode/releases/tag/v0.1.0-beta.1
