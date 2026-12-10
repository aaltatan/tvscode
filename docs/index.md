# tvscode

A terminal text editor that behaves like VS Code's editor: the same keyboard shortcuts, the same command names and the same editing model. It is a single native binary written in Rust, built to start instantly and stay fast on large files.

> **Beta.** Version 0.1.0-beta.1 is the first release for testing. Please report problems on [GitHub issues](https://github.com/aaltatan/tvscode/issues).

## Install

Download the archive for your platform from the [releases page](https://github.com/aaltatan/tvscode/releases). Builds are available for:

- x86-64 Linux
- macOS on Apple silicon and Intel
- x86-64 Windows

Unpack the archive and put `tvscode` (`tvscode.exe` on Windows) on your `PATH`.

You can also build it yourself with Rust stable:

```
cargo install --locked --git https://github.com/aaltatan/tvscode editor-tui
```

## Start

```
tvscode                # restores the last session
tvscode path/to/folder
tvscode path/to/file.rs
tvscode --check-keys   # lists shortcuts your terminal cannot deliver
tvscode --version
```

Quit with `Ctrl+Q`.

## Guides

- [Using tvscode](usage.md): what the editor does and the keys for it
- [Configuration](configuration.md): settings, keybindings, themes, sessions and language servers
- [Terminal setup](terminals.md): settings for Kitty, WezTerm, Ghostty, Alacritty and Windows Terminal
- [Unimplemented commands](unimplemented-commands.md): VS Code commands that tvscode does not have yet
- [Changelog](https://github.com/aaltatan/tvscode/blob/main/CHANGELOG.md)

## What it is not

tvscode is the editor only. It does not run VS Code extensions. It has no debugger, integrated terminal, source control UI, settings UI, notebooks or remote editing.
