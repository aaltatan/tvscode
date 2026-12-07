//! Terminal front end: input decoding, layout, rendering and the event loop.

use std::io::{self, Write};
use std::panic;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::{cursor, execute, queue, terminal};

/// Puts the terminal in raw mode on the alternate screen and restores it when dropped.
pub struct TerminalGuard;

impl TerminalGuard {
    pub fn enter() -> io::Result<Self> {
        install_panic_hook();

        terminal::enable_raw_mode()?;

        // Constructed before entering the alternate screen so a failure below still restores raw mode.
        let guard = TerminalGuard;

        execute!(io::stdout(), terminal::EnterAlternateScreen, cursor::Hide)?;

        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// Best effort: errors are ignored because there is nowhere left to report them.
pub fn restore_terminal() {
    let _ = execute!(io::stdout(), cursor::Show, terminal::LeaveAlternateScreen);

    let _ = terminal::disable_raw_mode();
}

/// Restores the terminal before the default hook prints, so the panic message lands on the normal screen.
/// Runs before unwinding, so it also covers `panic = "abort"` where `Drop` never runs.
fn install_panic_hook() {
    let default_hook = panic::take_hook();

    panic::set_hook(Box::new(move |info| {
        restore_terminal();

        default_hook(info);
    }));
}

pub fn draw_blank_frame(out: &mut impl Write) -> io::Result<()> {
    queue!(
        out,
        terminal::BeginSynchronizedUpdate,
        terminal::Clear(terminal::ClearType::All),
        cursor::MoveTo(0, 0),
        terminal::EndSynchronizedUpdate
    )?;

    out.flush()
}

// shortcut: hard-coded quit key, replaced by the command registry and keybinding resolver in Phase 2.
pub fn is_quit(key: &KeyEvent) -> bool {
    key.kind == KeyEventKind::Press
        && key.code == KeyCode::Char('q')
        && key.modifiers == KeyModifiers::CONTROL
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_only_on_ctrl_q_press() {
        let cases = [
            (
                KeyCode::Char('q'),
                KeyModifiers::CONTROL,
                KeyEventKind::Press,
                true,
            ),
            (
                KeyCode::Char('q'),
                KeyModifiers::CONTROL,
                KeyEventKind::Release,
                false,
            ),
            (
                KeyCode::Char('q'),
                KeyModifiers::NONE,
                KeyEventKind::Press,
                false,
            ),
            (
                KeyCode::Char('q'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
                KeyEventKind::Press,
                false,
            ),
            (
                KeyCode::Char('w'),
                KeyModifiers::CONTROL,
                KeyEventKind::Press,
                false,
            ),
        ];

        for (code, modifiers, kind, expected) in cases {
            let key = KeyEvent::new_with_kind(code, modifiers, kind);

            assert_eq!(is_quit(&key), expected, "{key:?}");
        }
    }

    #[test]
    fn blank_frame_is_one_synchronized_write() {
        let mut out = Vec::new();

        draw_blank_frame(&mut out).unwrap();

        let text = String::from_utf8(out).unwrap();

        assert!(text.starts_with("\x1b[?2026h"), "{text:?}");

        assert!(text.ends_with("\x1b[?2026l"), "{text:?}");
    }
}
