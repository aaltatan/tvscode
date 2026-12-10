# Configuration

tvscode reads VS Code's own files from its config folder, so you can copy yours over unchanged.

| OS | Folder |
|---|---|
| Windows | `%APPDATA%\tvscode` |
| macOS | `~/Library/Application Support/tvscode` |
| Linux | `$XDG_CONFIG_HOME/tvscode` (default `~/.config/tvscode`) |

- `settings.json`: settings (see below)
- `keybindings.json`: your keybindings, layered on VS Code's defaults. `-command` entries remove a default.
- `themes/`: VS Code colour theme files (see [the themes README](https://github.com/aaltatan/tvscode/blob/main/assets/themes/README.md))

Both JSON files allow comments and trailing commas. They reload as soon as they change on disk. A file with errors is reported in the status bar, and the last good version stays in effect.

## Settings

Unknown settings are ignored. A value of the wrong type falls back to VS Code's default.

| Setting | Default | |
|---|---|---|
| `editor.tabSize` | `4` | |
| `editor.insertSpaces` | `true` | |
| `editor.detectIndentation` | `true` | Overrides the two above from the file's content |
| `editor.wordWrap` | `"off"` | `"on"`, `"wordWrapColumn"`, `"bounded"` (`Alt+Z` toggles) |
| `editor.wordWrapColumn` | `80` | Wraps at this column, or at the view's edge if that is narrower |
| `editor.lineNumbers` | `"on"` | `"off"` hides them |
| `editor.scrollbar` | | `{ "vertical": "hidden" }` hides the scrollbar |
| `files.autoSave` | `"off"` | `"afterDelay"`, `"onFocusChange"`, `"onWindowChange"` |
| `files.autoSaveDelay` | `1000` | Milliseconds |
| `files.exclude` | VS Code's | Globs hidden from the explorer, quick open and search. Merged with the defaults; `false` turns a default off |
| `files.hotExit` | `"onExit"` | `"off"` asks about unsaved changes when quitting |
| `files.trimTrailingWhitespace` | `false` | On save |
| `files.insertFinalNewline` | `false` | On save |
| `workbench.colorTheme` | `"Default Dark+"` | Written when you pick a theme |

Language overrides work as in VS Code:

```jsonc
{
    "editor.tabSize": 2,
    "[python]": { "editor.tabSize": 4 },
    "[c][cpp]": { "editor.insertSpaces": false }
}
```

## Sessions and hot exit

When you quit, tvscode saves each folder's open editors, split layout, cursors and scroll positions, and brings them back next time. Starting without a folder restores the last session that had no folder.

With `files.hotExit` on (the default), quitting doesn't ask about unsaved changes. The unsaved text is kept in backup files and comes back as unsaved edits; undo returns to the file on disk. Sessions and backups are stored next to `recent.json` in the OS state folder: `%APPDATA%\tvscode` on Windows, `~/Library/Application Support/tvscode` on macOS, and `$XDG_STATE_HOME/tvscode` (default `~/.local/state/tvscode`) on Linux.

## Language servers

tvscode starts a language server for each language that has one, the first time a file of that language opens. Built in, and used only when the program is on `PATH`:

| Languages | Server |
|---|---|
| `rust` | `rust-analyzer` |
| `go` | `gopls` |
| `c`, `cpp` | `clangd` |
| `python` | `pyright-langserver --stdio`, else `pylsp` |
| `javascript`, `typescript` and their React variants | `typescript-language-server --stdio` |

`tvscode.languageServers` sets the server for a language, or turns it off with `false`:

```jsonc
{
    "tvscode.languageServers": {
        "rust": {
            "command": "rust-analyzer",
            "args": [],
            // Sent with `initialize`.
            "initializationOptions": {},
            // What the server reads through `workspace/configuration`.
            "settings": { "rust-analyzer": { "check": { "command": "clippy" } } }
        },
        "python": false
    }
}
```

A server starts in the open folder, or in the file's folder when there is none. Files over 50 MB are not sent to servers. A server that crashes is restarted, at most five times in three minutes.

What works, with VS Code's keys:

- Problems: wavy underlines, coloured line numbers and scrollbar marks, the Problems view (`Ctrl+Shift+M`), and `F8` / `Shift+F8` to step through them
- Completion as you type or with `Ctrl+Space`, with snippets (`Tab` moves between placeholders), signature help, and hover (`Ctrl+K Ctrl+I`)
- Go to Definition (`F12`), Implementations (`Ctrl+F12`), References (`Shift+F12` or `Shift+Alt+F12`, then `F4` / `Shift+F4`), Rename (`F2`), Quick Fix (`Ctrl+.`), Format Document (`Shift+Alt+F`) and Format Selection (`Ctrl+K Ctrl+F`)
- Go to Symbol in Workspace (`Ctrl+T`)

There are no peek views: peeking goes to the location instead, and several results open in the References view.
