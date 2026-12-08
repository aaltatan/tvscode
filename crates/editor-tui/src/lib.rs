//! Terminal front end: input decoding, layout, rendering and the event loop.

pub mod app;
pub mod assist;
pub mod clipboard;
mod commands;
pub mod config;
pub mod explorer;
pub mod find;
mod go;
pub mod grid;
pub mod input;
pub mod layout;
pub mod locations;
pub mod lsp;
#[cfg(test)]
mod lsp_tests;
pub mod mouse;
pub mod picker;
pub mod quick_input;
pub mod render;
pub mod search_view;
pub mod session;
pub mod state;
pub mod tabs;
mod titles;
pub mod watch;
mod workbench;

use std::io;
use std::panic;
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::cursor::{self, SetCursorStyle};
use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::{execute, terminal};

use crate::input::Keyboard;

/// Whether Kitty keyboard flags were pushed and must be popped on exit.
static KEYBOARD_FLAGS_PUSHED: AtomicBool = AtomicBool::new(false);

/// Puts the terminal in raw mode on the alternate screen and restores it when dropped.
pub struct TerminalGuard {
    pub keyboard: Keyboard,
}

impl TerminalGuard {
    pub fn enter() -> io::Result<Self> {
        install_panic_hook();

        terminal::enable_raw_mode()?;

        // Constructed before anything else so a failure below still restores raw mode.
        let mut guard = TerminalGuard {
            keyboard: Keyboard::Legacy,
        };

        guard.keyboard = Keyboard::detect();

        let mut stdout = io::stdout();

        execute!(
            stdout,
            terminal::EnterAlternateScreen,
            EnableBracketedPaste,
            EnableFocusChange,
            EnableMouseCapture,
            SetCursorStyle::SteadyBar
        )?;

        if guard.keyboard == Keyboard::Kitty {
            // Only disambiguation: reporting all keys as escape codes would lose composed text.
            execute!(
                stdout,
                PushKeyboardEnhancementFlags(
                    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                        | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
                )
            )?;

            KEYBOARD_FLAGS_PUSHED.store(true, Ordering::SeqCst);
        }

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
    let mut stdout = io::stdout();

    if KEYBOARD_FLAGS_PUSHED.swap(false, Ordering::SeqCst) {
        let _ = execute!(stdout, PopKeyboardEnhancementFlags);
    }

    let _ = execute!(
        stdout,
        SetCursorStyle::DefaultUserShape,
        DisableBracketedPaste,
        DisableFocusChange,
        DisableMouseCapture,
        cursor::Show,
        terminal::LeaveAlternateScreen
    );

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
