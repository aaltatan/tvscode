# Development phases

Work through one phase at a time, in order. A phase is finished only when every item under "Done when" holds and the benchmarks still meet the budget in [README.md](README.md).

Tick the checkboxes as tasks are completed so progress survives between sessions.

**Current phase: 1**

---

## Phase 0: Project setup

**Goal:** an empty project where performance is measured from the start.

- [x] Cargo workspace with `crates/editor-core` and `crates/editor-tui`
- [x] `rustfmt` and `clippy` configured, warnings denied in CI
- [x] CI running format, lint, tests on Linux, macOS, Windows
- [x] `criterion` benchmark harness with placeholder benches for startup, edit latency, large-file open
- [x] Script that generates test files (1 KB, 10 MB, 1 GB, one very long single line)
- [x] Binary that enters the alternate screen, draws a blank frame, exits cleanly on `Ctrl+Q`
- [x] Terminal state restored on exit and on panic

**Done when:** CI is green on three platforms and the benchmark command produces numbers.

---

## Phase 1: Buffer, view and rendering

**Goal:** open a file, move around it and type, with the final data model in place.

- [ ] Rope buffer wrapper over `ropey`: load, insert, delete, line and offset conversion
- [ ] Encoding and line ending detection (UTF-8, LF and CRLF), preserved on save
- [ ] Selection model: sorted list of ranges with anchor and head, merge on overlap
- [ ] Edit transactions that apply to all selections and map selections through the edit
- [ ] Viewport: vertical and horizontal scrolling, cursor kept in view
- [ ] Grapheme and wide-character aware column handling, tab rendering
- [ ] Cell grid renderer with frame diffing and one buffered write per frame
- [ ] Synchronized output, truecolor, cursor shape
- [ ] Line number gutter
- [ ] Basic input (hard-coded for now): character insert, backspace, delete, enter, arrows, home, end, page up and down
- [ ] Open file from command line argument, save
- [ ] Background file loading so first paint does not wait on a large file

**Done when:**
- A 1 GB file opens and scrolls within budget.
- Typing in the middle of a 10 MB file meets the keystroke budget.
- Property tests cover buffer edits and selection mapping.

---

## Phase 2: Commands, keybindings and context keys

**Goal:** replace the hard-coded input with VS Code's command and keybinding model.

- [ ] Command registry: ID, handler, optional arguments
- [ ] Context key store and `when` clause parser and evaluator (`&&`, `||`, `!`, `==`, `!=`, `=~`, parentheses)
- [ ] Keybinding resolver: chords, `when` clauses, negative bindings, user rules over defaults, last match wins
- [ ] Parser for VS Code's `keybindings.json` format (JSON with comments)
- [ ] Default keymaps per platform under `assets/keybindings/`, derived from Code-OSS
- [ ] Input decoding with the Kitty keyboard protocol, win32 input mode on Windows Terminal, legacy fallback
- [ ] Capability detection at startup, with a list of bindings unavailable in the current terminal
- [ ] Chord pending state shown in the status line
- [ ] Phase 1 actions re-registered as commands with VS Code IDs
- [ ] Tool that reports default keybindings whose commands are not implemented yet

**Done when:**
- No key is handled outside the resolver.
- A real VS Code `keybindings.json` loads without errors.
- The unimplemented-commands report exists. It is the backlog for the next phases.

---

## Phase 3: Editing commands

**Goal:** the editing experience of VS Code, driven by the backlog from Phase 2.

- [ ] Undo and redo with transaction grouping, selections restored
- [ ] Word, line and document movement and selection (`Ctrl+Left/Right`, `Shift` variants, `Ctrl+Home/End`)
- [ ] Multi-cursor: add above and below, add next match (`Ctrl+D`), select all matches (`Ctrl+Shift+L`), skip match, cursor undo (`Ctrl+U`), cursors at line ends (`Shift+Alt+I`)
- [ ] Column (box) selection
- [ ] Line operations: move up and down, copy up and down, delete line, insert line above and below, join lines
- [ ] Select line (`Ctrl+L`), expand and shrink selection
- [ ] Indent, outdent, auto-indent on enter, tabs or spaces with detection
- [ ] Auto-closing and auto-surrounding pairs, type-over closing characters
- [ ] Toggle line comment and block comment (per-language comment tokens)
- [ ] Clipboard: cut, copy, paste, including VS Code's multi-cursor paste rules and whole-line copy with empty selection
- [ ] System clipboard integration (OSC 52 plus native fallback)
- [ ] Bracketed paste as a single transaction
- [ ] Transform case, trim trailing whitespace, sort lines

**Done when:**
- Behaviour matches VS Code for each command, checked against a written test table of before and after states.
- A 1,000-cursor edit stays within the keystroke budget.

---

## Phase 4: Files and layout

**Goal:** work on a project, not a single file.

- [ ] Layout tree: editor groups, splits (horizontal and vertical), resize, focus movement
- [ ] Tabs: open, close, reorder, switch (`Ctrl+Tab`, `Ctrl+PageUp/PageDown`, `Alt+1..9`), dirty indicator, preview tabs
- [ ] One buffer shared across multiple views
- [ ] File explorer sidebar: lazy tree, expand and collapse, open, new file and folder, rename, delete, toggle (`Ctrl+B`)
- [ ] Respect `.gitignore` in project scanning
- [ ] Save, save as, save all, close with unsaved-changes prompt
- [ ] File watching: reload unchanged buffers, warn on conflict
- [ ] Status bar: cursor position, selection count, encoding, line endings, indentation, language
- [ ] Open folder from command line argument

**Done when:**
- Opening a folder with 100,000 files does not delay first paint.
- Split and tab keybindings from the default keymap all work.

---

## Phase 5: Navigation and search

**Goal:** find anything fast.

- [ ] Shared picker component: input, fuzzy filtering with `nucleo`, results streamed from a background thread
- [ ] Quick open (`Ctrl+P`) with recent files first
- [ ] Command palette (`Ctrl+Shift+P`) showing keybindings beside commands
- [ ] Go to line (`Ctrl+G`), and the `:`, `@`, `>` prefixes inside quick open
- [ ] Find in file: incremental, case, whole word, regex, match count, next and previous, find from selection
- [ ] Replace and replace all, with regex capture groups and preserve case
- [ ] Search across files using ripgrep's library crates, results streamed, include and exclude globs
- [ ] Replace across files
- [ ] Navigate back and forward through cursor history (`Alt+Left/Right`)

**Done when:**
- Quick open shows first results within one frame on a 100,000 file project.
- Find in a 1 GB file never blocks typing.

---

## Phase 6: Syntax and themes

**Goal:** it looks like a code editor.

- [ ] tree-sitter integration with incremental reparse on edit
- [ ] Parsing off the UI thread for large files, viewport-first highlighting
- [ ] Language detection by extension, file name and shebang
- [ ] Initial grammars: Rust, Python, JavaScript, TypeScript, JSON, TOML, YAML, Markdown, HTML, CSS, C, C++, Go, Bash
- [ ] Theme format and loader, with import of VS Code colour theme JSON
- [ ] Default dark and light themes
- [ ] Bracket matching and jump to bracket (`Ctrl+Shift+\`)
- [ ] Bracket pair colourization, indent guides
- [ ] Go to symbol in file (`Ctrl+Shift+O`) from tree-sitter queries
- [ ] Code folding from syntax tree, with fold commands
- [ ] Syntax-aware expand selection

**Done when:**
- Highlighting never appears on the keystroke path in a profile.
- Startup stays within budget with all grammars compiled in (grammars load lazily).

---

## Phase 7: Configuration and polish

**Goal:** ready for daily use.

- [ ] `settings.json` in VS Code's format for the supported subset (`editor.tabSize`, `editor.insertSpaces`, `editor.wordWrap`, `files.autoSave`, `files.exclude`, and so on), with per-language overrides
- [ ] User `keybindings.json` loaded from the config directory, live reload on change
- [ ] Mouse: click, drag select, double and triple click, scroll, `Alt+Click` cursors, tab and explorer clicks, split resize
- [ ] Word wrap
- [ ] Very long line handling
- [ ] Session restore: open files, layout, cursor positions, optional hot exit for unsaved buffers
- [ ] Minimap replacement or scrollbar with find and cursor markers
- [ ] Recommended config documented for Kitty, WezTerm, Ghostty, Alacritty, Windows Terminal
- [ ] Release builds for three platforms, install instructions

**Done when:** the editor can replace VS Code for plain editing for a full working week, with every issue found logged and fixed or scheduled.

---

## Phase 8 (optional): LSP

**Goal:** language intelligence without extensions. Decide whether to do this after Phase 7.

- [ ] LSP client over stdio on a background thread, server lifecycle management
- [ ] Per-language server configuration in settings
- [ ] Incremental document sync
- [ ] Diagnostics: underlines, gutter marks, problems list, next and previous problem (`F8`)
- [ ] Completion with snippet support, signature help, hover
- [ ] Go to definition (`F12`), references, rename (`F2`), code actions (`Ctrl+.`), format document
- [ ] Workspace symbols (`Ctrl+T`)

**Done when:** a slow or crashed language server has no measurable effect on typing latency.
