# Using tvscode

tvscode uses VS Code's default keymap for your platform, so the keys you know from VS Code work here too. The tables below show the Windows and Linux keys. On macOS, use `Cmd` where the table shows `Ctrl`, as VS Code does.

Every action is a command with VS Code's ID. Open the command palette with `Ctrl+Shift+P` to find any command and the key it is bound to. To change a key, see [Configuration](configuration.md).

Some shortcuts only reach tvscode if your terminal passes them through. Run `tvscode --check-keys` to list the ones your terminal blocks, and see [Terminal setup](terminals.md) to fix them.

## Editing

| Action | Key |
|---|---|
| Add the next match of the selection as a new cursor | `Ctrl+D` |
| Select all matches of the selection | `Ctrl+Shift+L` |
| Add a cursor above or below | `Ctrl+Alt+Up` / `Ctrl+Alt+Down` |
| Add a cursor with the mouse | `Alt+Click` |
| Column (box) selection | `Ctrl+Shift+Alt+Arrow` |
| Move a line up or down | `Alt+Up` / `Alt+Down` |
| Copy a line up or down | `Shift+Alt+Up` / `Shift+Alt+Down` |
| Delete the line | `Ctrl+Shift+K` |
| Insert a line below or above | `Ctrl+Enter` / `Ctrl+Shift+Enter` |
| Indent or outdent | `Ctrl+]` / `Ctrl+[` |
| Toggle a line comment | `Ctrl+/` |
| Toggle a block comment | `Shift+Alt+A` |
| Jump to the matching bracket | `Ctrl+Shift+\` |
| Expand or shrink the selection | `Shift+Alt+Right` / `Shift+Alt+Left` |
| Fold or unfold | `Ctrl+Shift+[` / `Ctrl+Shift+]` |
| Toggle word wrap | `Alt+Z` |
| Undo or redo | `Ctrl+Z` / `Ctrl+Y` |

Brackets and quotes close automatically. Undo restores the cursors as well as the text, and a multi-cursor edit is undone in one step.

## Files and layout

| Action | Key |
|---|---|
| Save, or save all | `Ctrl+S` / `Ctrl+K S` |
| Close the editor | `Ctrl+W` or `Ctrl+F4` |
| Reopen the closed editor | `Ctrl+Shift+T` |
| Next or previous tab | `Ctrl+PageDown` / `Ctrl+PageUp` |
| Go to tab 1 to 9 | `Alt+1` … `Alt+9` |
| Split the editor | `Ctrl+\` |
| Focus editor group 1, 2 or 3 | `Ctrl+1` / `Ctrl+2` / `Ctrl+3` |
| Show or hide the side bar | `Ctrl+B` |
| Focus the file explorer | `Ctrl+Shift+E` |
| Quit | `Ctrl+Q` |

A file opened with a single click in the explorer opens as a preview tab, marked with `~`. A preview tab is replaced by the next file you open. Editing the file, or double-clicking it, keeps the tab.

Files changed on disk reload automatically if you have no unsaved edits. If you have unsaved edits, tvscode warns you instead.

## Navigation and search

| Action | Key |
|---|---|
| Quick open a file | `Ctrl+P` |
| Command palette | `Ctrl+Shift+P`, or `F1` |
| Go to line | `Ctrl+G` |
| Go to symbol in the file | `Ctrl+Shift+O` |
| Go to symbol in the workspace | `Ctrl+T` |
| Find, or replace | `Ctrl+F` / `Ctrl+H` |
| Next or previous match | `F3` / `Shift+F3` |
| Search, or replace, across files | `Ctrl+Shift+F` / `Ctrl+Shift+H` |
| Go back or forward | `Alt+Left` / `Alt+Right` |

Inside quick open, these prefixes change what it searches:

- `:` goes to a line.
- `@` goes to a symbol in the file.
- `#` goes to a symbol in the workspace.
- `>` runs a command.

Find supports case matching, whole words and regular expressions. Replace supports capture groups and can preserve case.

## Language features

These need a language server. See [Configuration](configuration.md#language-servers).

| Action | Key |
|---|---|
| Trigger completion | `Ctrl+Space` |
| Show hover | `Ctrl+K Ctrl+I` |
| Go to definition | `F12` |
| Find references | `Shift+F12` |
| Rename symbol | `F2` |
| Quick fix | `Ctrl+.` |
| Format the document | `Shift+Alt+F` |
| Next or previous problem | `F8` / `Shift+F8` |
| Show the Problems view | `Ctrl+Shift+M` |

## Mouse

You can use the mouse for most actions:

- Click to place the cursor and drag to select. Double-click selects a word, and triple-click selects a line.
- Scroll with the wheel.
- Click tabs and explorer entries.
- Drag the borders between splits to resize them.

To select with the terminal itself instead, hold `Shift` while you drag.

## Themes

Choose a colour theme with `Ctrl+K Ctrl+T`. Dark+ and Light+ are built in. To add other themes, put VS Code theme files in your config folder (see [Configuration](configuration.md)).
