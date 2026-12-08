# Recommended terminal configuration

tvscode needs a terminal that reports every key VS Code uses. Two things matter:

1. **A full keyboard protocol.** It needs the Kitty keyboard protocol, or Windows Terminal's win32 input mode. Without one, `Ctrl+Shift+P` arrives as `Ctrl+P`, `Ctrl+I` as `Tab`, and so on. To list the shortcuts your terminal cannot deliver, run `tvscode --check-keys`.
2. **Free shortcuts.** The terminal must not take shortcuts that VS Code uses. The usual ones are `Ctrl+Shift+P`, `Ctrl+Shift+T`, `Ctrl+Shift+F`, `Ctrl+Shift+N`, `Ctrl+Shift+W`, `Ctrl+Tab` and `Ctrl+Shift+Tab`. Unbind the ones you use in tvscode. On macOS the `Cmd` shortcuts mostly need no change.

Keep `Ctrl+Shift+C` and `Ctrl+Shift+V` bound for the terminal's own copy and paste if you like. tvscode's own clipboard commands are on `Ctrl+C`, `Ctrl+X` and `Ctrl+V`, and text pasted by the terminal arrives as one bracketed paste.

## Mouse

tvscode captures the mouse, so a plain drag selects text in the editor. Most terminals still do their own selection while you hold `Shift`. In WezTerm and kitty, a drag with `Shift` held selects in the terminal.

## Kitty

The keyboard protocol is on by default. In `kitty.conf`, mapping a shortcut to `no_op` unbinds it, so the key reaches tvscode:

```conf
map ctrl+shift+t no_op
map ctrl+shift+w no_op
map ctrl+shift+n no_op
map ctrl+shift+f no_op
map ctrl+shift+p no_op
map ctrl+tab no_op
map ctrl+shift+tab no_op
```

To see what kitty forwards, run `kitten show-key -m kitty`.

## WezTerm

The keyboard protocol is off by default. In `wezterm.lua`:

```lua
local wezterm = require 'wezterm'
local act = wezterm.action

return {
  enable_kitty_keyboard = true,
  keys = {
    { key = 'p', mods = 'CTRL|SHIFT', action = act.DisableDefaultAssignment },
    { key = 't', mods = 'CTRL|SHIFT', action = act.DisableDefaultAssignment },
    { key = 'f', mods = 'CTRL|SHIFT', action = act.DisableDefaultAssignment },
    { key = 'n', mods = 'CTRL|SHIFT', action = act.DisableDefaultAssignment },
    { key = 'w', mods = 'CTRL|SHIFT', action = act.DisableDefaultAssignment },
    { key = 'k', mods = 'CTRL|SHIFT', action = act.DisableDefaultAssignment },
    { key = 'Tab', mods = 'CTRL', action = act.DisableDefaultAssignment },
    { key = 'Tab', mods = 'CTRL|SHIFT', action = act.DisableDefaultAssignment },
  },
}
```

## Ghostty

The keyboard protocol is on by default. In Ghostty's `config`, `unbind` passes a key to tvscode:

```conf
keybind = ctrl+shift+t=unbind
keybind = ctrl+shift+w=unbind
keybind = ctrl+shift+n=unbind
keybind = ctrl+shift+p=unbind
keybind = ctrl+tab=unbind
keybind = ctrl+shift+tab=unbind
```

## Alacritty

Alacritty 0.13 or later speaks the keyboard protocol. In `alacritty.toml`, mapping a default binding to `ReceiveChar` unbinds it:

```toml
[[keyboard.bindings]]
key = "F"
mods = "Control|Shift"
action = "ReceiveChar"

[[keyboard.bindings]]
key = "Space"
mods = "Control|Shift"
action = "ReceiveChar"
```

Here `Ctrl+Shift+F` is search, which tvscode uses for Find in Files. `Ctrl+Shift+Space` is Alacritty's vi mode.

## Windows Terminal

tvscode turns on win32 input mode itself, so every key is reported. In Windows Terminal's `settings.json`, add entries to `"actions"` (older versions call it `"keybindings"`) that unbind its shortcuts:

```json
{ "command": "unbound", "keys": "ctrl+shift+p" },
{ "command": "unbound", "keys": "ctrl+shift+t" },
{ "command": "unbound", "keys": "ctrl+shift+w" },
{ "command": "unbound", "keys": "ctrl+shift+n" },
{ "command": "unbound", "keys": "ctrl+shift+f" },
{ "command": "unbound", "keys": "ctrl+shift+d" },
{ "command": "unbound", "keys": "ctrl+tab" },
{ "command": "unbound", "keys": "ctrl+shift+tab" },
{ "command": "unbound", "keys": "ctrl+c" },
{ "command": "unbound", "keys": "ctrl+v" }
```

Unbinding `Ctrl+C` and `Ctrl+V` lets tvscode handle copy and paste with VS Code's rules: whole-line copy, and one line per cursor. If you leave them bound, Windows Terminal's paste still works as a bracketed paste. Also check the defaults for `Alt+Shift+D`, `Ctrl+,` and `Ctrl+=`.
