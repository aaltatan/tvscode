# Instructions for Claude Code

Read [README.md](README.md) for goals, scope and architecture, and [PHASES.md](PHASES.md) for the plan. Both are the source of truth.

## How to work

- Work only on the phase marked "Current phase" in PHASES.md. Do not start later phases early.
- Tick a checkbox in PHASES.md when its task is complete and tested. Update "Current phase" when a phase's "Done when" list holds.
- If a task turns out to need a design decision not covered in README.md, stop and ask.
- Out-of-scope features in README.md stay out. Do not add extension support, a terminal, a debugger or source control UI.

## Code rules

- `editor-core` must not depend on `crossterm` or any terminal code.
- Every user action is a command in the registry. Use VS Code's command ID when an equivalent exists. Keys never call editor functions directly.
- There is no single-cursor code path. All editing commands operate on the full selection list.
- Nothing slow on the UI thread: no file I/O, project scanning, search or full-file parsing. Use background threads and messages.
- Do work proportional to the visible lines, not the file size.
- Ask before adding a dependency.
- No `unwrap` or `expect` on anything that can fail at runtime. The terminal must be restored on every exit path.

## Before finishing any task

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo bench   # when the change touches the buffer, rendering, input or search
```

A benchmark regression against the budget in README.md is a bug. Report it instead of accepting it.

## Testing

- Editing commands get table tests with before and after states, using a marker notation for cursors and selections.
- Buffer and selection mapping get property tests.
- When behaviour is ambiguous, the reference is what VS Code does.
