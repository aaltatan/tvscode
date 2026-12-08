# Configuration

tvscode reads VS Code's own files from its config folder, so you can copy yours over unchanged.

| OS | Folder |
|---|---|
| Windows | `%APPDATA%\tvscode` |
| macOS | `~/Library/Application Support/tvscode` |
| Linux | `$XDG_CONFIG_HOME/tvscode` (default `~/.config/tvscode`) |

- `settings.json`: settings (see below)
- `keybindings.json`: your keybindings, layered on VS Code's defaults. `-command` entries remove a default.
- `themes/`: VS Code colour theme files (see [the themes README](../assets/themes/README.md))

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
