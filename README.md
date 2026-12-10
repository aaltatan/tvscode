# tvscode

[![CI](https://github.com/aaltatan/tvscode/actions/workflows/ci.yml/badge.svg)](https://github.com/aaltatan/tvscode/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/aaltatan/tvscode?include_prereleases)](https://github.com/aaltatan/tvscode/releases)

A terminal text editor that behaves like VS Code's editor: the same keyboard shortcuts, the same command names, the same editing model. Written in Rust, with performance as a hard requirement.

This is the editor only. It is not a VS Code port and does not run VS Code extensions.

> **Status: beta.** 0.1.0-beta.1 is the first release for testing. Please report problems on [GitHub issues](https://github.com/aaltatan/tvscode/issues). Changes are listed in [CHANGELOG.md](CHANGELOG.md).

**Documentation:** <https://aaltatan.github.io/tvscode/>

## Features

- VS Code's default keymaps for Windows, macOS and Linux. Your own `keybindings.json` and `settings.json` work unchanged.
- Editing:
  - Multi-cursor and column selection.
  - Line operations, comment toggling and auto-closing pairs.
  - Undo that restores your cursors.
- Tabs, split editors, a file explorer, quick open, the command palette, and go to line or symbol.
- Find and replace with regex, and search and replace across files.
- tree-sitter highlighting for 14 languages, folding, bracket pair colours, and VS Code colour themes.
- Language servers: diagnostics, completion with snippets, hover, go to definition, references, rename, code actions and formatting.
- Mouse support, word wrap, session restore and hot exit.
- A single native binary that starts instantly and stays responsive on files of 1 GB.

## Documentation

- [Using tvscode](docs/usage.md): what the editor does and the keys for it
- [Configuration](docs/configuration.md): settings, keybindings, themes, sessions and language servers
- [Terminal setup](docs/terminals.md): how to configure your terminal so every shortcut reaches the editor
- [Unimplemented commands](docs/unimplemented-commands.md): VS Code commands that are not available yet

## Goals

- **VS Code muscle memory works.** Default keybindings match VS Code. A user's existing `keybindings.json` loads unchanged.
- **Extremely fast.** Instant startup, no perceptible typing latency, large files stay responsive. See [Performance budget](#performance-budget).
- **Single native binary.** No runtime, no Node, no plugins.

## Scope

### In scope

- Editing: multi-cursor, column selection, line operations (move, copy, delete, join), indent and outdent, comment toggling, auto-closing pairs, bracket matching, undo and redo
- Tabs, split editors, file explorer sidebar, status bar
- Command palette, quick open, go to line, go to symbol in file
- Find and replace (with regex), search across files
- Syntax highlighting with tree-sitter, colour themes
- `settings.json` and `keybindings.json` in VS Code's format
- Mouse support (click, drag select, scroll, `Alt+Click` to add a cursor)
- Language servers (LSP): diagnostics, completion with snippets, hover, signature help, go to definition, references, rename, code actions, formatting, workspace symbols. See [docs/configuration.md](docs/configuration.md#language-servers).

### Out of scope

- VS Code extensions and the extension host
- Debugger, integrated terminal, source control UI
- Settings UI, webviews, notebooks
- Remote editing

## Tech stack

| Concern | Choice |
|---|---|
| Language | Rust (stable) |
| Terminal input and output | `crossterm` |
| Text buffer | `ropey` (rope) |
| Rendering | Custom cell grid with diffing (no widget toolkit) |
| Syntax highlighting | `tree-sitter` |
| Regex and file search | `regex`, plus ripgrep's library crates (`grep-searcher`, `ignore`) |
| Fuzzy matching | `nucleo` |
| Config parsing | `serde`, plus a JSON-with-comments parser |
| Benchmarks | `criterion` |

Add a dependency only when it removes real work. Every dependency costs startup time and binary size.

## Architecture

### Workspace layout

```
crates/
  editor-core/    # No terminal dependency. Buffer, selections, history,
                  # commands, keybinding resolver, context keys, syntax, search.
  editor-tui/     # Terminal front end. Input decoding, layout, rendering,
                  # the event loop, the binary entry point.
assets/
  keybindings/    # Default keymaps per platform (derived from Code-OSS, MIT)
  themes/
benches/
```

`editor-core` must be fully testable without a terminal.

### Everything is a command

This mirrors VS Code's design and is what makes "all keyboard shortcuts" achievable.

1. **Command registry.** Every action is a command with a VS Code-compatible ID, for example `editor.action.addSelectionToNextFindMatch` or `workbench.action.quickOpen`. Use VS Code's IDs wherever an equivalent command exists.
2. **Keybinding resolver.** Maps key sequences to command IDs. Supports chords (`Ctrl+K Ctrl+S`), `when` clauses, negative bindings (`-command`), and user overrides layered on defaults.
3. **Context keys.** Named values such as `editorTextFocus`, `editorHasSelection`, `sideBarVisible`, `inQuickOpen`. `when` clauses are boolean expressions over these.

Keys never call editor functions directly. A key resolves to a command ID, and the command runs.

### Event loop

- One UI thread owns the editor state and the terminal.
- Slow work (file I/O, search, parsing large files, project scanning) runs on background threads and returns results as messages.
- The loop blocks waiting for input or a message. It redraws only when state changed. Idle CPU use is zero.

### Text model

- Rope buffer.
- Selections are a sorted list of ranges, each with an anchor and a head. A single cursor is the one-element case. There is no separate single-cursor code path.
- Undo history groups edits into transactions. One multi-cursor edit is one undo step, and undo restores selections as well as text.

## Performance budget

These are targets to measure against from the first week. Editor time only, excluding the terminal emulator.

| Metric | Target |
|---|---|
| Cold start to first paint (small file) | under 50 ms |
| Keystroke to frame written | under 5 ms |
| Open a 1 GB file to usable | under 1 s |
| Idle memory, small file | under 30 MB |
| Idle CPU | 0% |

### Rules that keep it fast

1. Nothing slow on the keystroke path: edit the rope, update selections, redraw changed cells.
2. Work proportional to the screen, not the file. Highlight, wrap and measure only visible lines plus a margin.
3. Incremental everything: tree-sitter reparses the edited range, the renderer writes only changed cells in one buffered write per frame.
4. Render on demand, never on a fixed frame loop.
5. Lazy startup: paint first, then load grammars, scan the project and read non-essential config.
6. Benchmarks run on every change. A regression is a bug.

## Terminal requirements

Many VS Code shortcuts cannot be detected in the legacy terminal protocol (`Ctrl+Shift+P` arrives as `Ctrl+P`, `Ctrl+I` as `Tab`, and so on).

- **Full support:** terminals implementing the Kitty keyboard protocol (Kitty, WezTerm, Ghostty, foot, Alacritty) and Windows Terminal through its win32 input mode.
- **Fallback:** on other terminals the editor runs with a reduced keymap and reports which bindings are unavailable.
- **Terminal-owned shortcuts:** some combinations (`Ctrl+Shift+C`, `Ctrl+Shift+V`, `Ctrl+Shift+T`, `Ctrl+Tab`) are taken by the terminal emulator. Users must unbind them in the terminal. Document the recommended terminal config.

Also required: truecolor, synchronized output, bracketed paste, mouse reporting.

Recommended settings for Kitty, WezTerm, Ghostty, Alacritty and Windows Terminal are in [docs/terminals.md](docs/terminals.md).

## Platforms

Linux, macOS and Windows. The default keymap is platform-specific, as in VS Code.

## Install

Download the archive for your platform from the [releases page](https://github.com/aaltatan/tvscode/releases). Builds cover x86-64 Linux, macOS on Apple silicon and Intel, and x86-64 Windows. Put `tvscode` (`tvscode.exe` on Windows) somewhere on your `PATH`. Or build it with Rust stable:

```
cargo install --locked --git https://github.com/aaltatan/tvscode editor-tui
```

Then run `tvscode [folder or file]`. To list the shortcuts your terminal cannot deliver, run `tvscode --check-keys`. To print the version, run `tvscode --version`.

Releases are built by `.github/workflows/release.yml` when a `v*` tag is pushed.

Settings, keybindings, themes, sessions and hot exit are described in [docs/configuration.md](docs/configuration.md).

## Roadmap

Development is split into phases, each ending in something usable and measurable. See [PHASES.md](PHASES.md).

## License

MIT, see [LICENSE](LICENSE).
