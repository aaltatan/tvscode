# Default keybindings

- `windows.json`, `macos.json`, `linux.json`: VS Code's default keybindings per platform, from the
  exports kept at [codebling/vs-code-default-keybindings](https://github.com/codebling/vs-code-default-keybindings).
  Bindings for commands of VS Code's built-in extensions (`markdown.*`, `git.*`, `references-view.*`,
  `editor.emmet.*`) are removed, so what remains is Code-OSS core. That repository has no license file;
  the bindings are VS Code's (Code-OSS is MIT licensed, © Microsoft Corporation).
- `tvscode.json`: tvscode's own additions, applied after the platform file.

To update, download the three `<platform>.keybindings.json` files into a folder as
`windows.json`, `macos.json` and `linux.json`, then run:

```
cargo run -p editor-core --example import_keymaps -- <folder> <source commit>
```

Then regenerate the backlog with `cargo run -p editor-tui --example unimplemented_commands`.
