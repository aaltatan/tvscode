# Built-in themes

`dark_plus.json`, `dark_vs.json`, `light_plus.json` and `light_vs.json` are VS Code's Dark+ and
Light+ colour themes and the base themes they include, copied unchanged from
`extensions/theme-defaults/themes/` in the Code-OSS repository
(https://github.com/microsoft/vscode). Code-OSS is MIT licensed, © Microsoft Corporation.

The files are embedded in the binary. Colours a theme leaves out fall back to VS Code's defaults
for dark or light themes (`crates/editor-core/src/theme.rs`).

## User themes

Put a VS Code colour theme `.json` file in the `themes` folder of the config directory, then
choose it with **Preferences: Color Theme** (`Ctrl+K Ctrl+T`). Files a theme `include`s are read
relative to it.

| OS | Folder |
|---|---|
| Windows | `%APPDATA%\tvscode\themes` |
| macOS | `~/Library/Application Support/tvscode/themes` |
| Linux | `$XDG_CONFIG_HOME/tvscode/themes` (default `~/.config/tvscode/themes`) |

tvscode reads `colors` and `tokenColors`. Token rules match the single scope tvscode gives each
syntax node, so descendant selectors (`meta.x keyword`), font styles and `semanticTokenColors` are
not used.
