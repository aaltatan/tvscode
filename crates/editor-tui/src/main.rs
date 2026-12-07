use std::io;

use crossterm::event::{self, Event};
use editor_tui::{TerminalGuard, draw_blank_frame, is_quit};

fn main() -> io::Result<()> {
    let _guard = TerminalGuard::enter()?;

    run()
}

fn run() -> io::Result<()> {
    draw_blank_frame(&mut io::stdout())?;

    loop {
        match event::read()? {
            Event::Key(key) if is_quit(&key) => return Ok(()),
            Event::Resize(..) => draw_blank_frame(&mut io::stdout())?,
            _ => {}
        }
    }
}
