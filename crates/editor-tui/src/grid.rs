//! Cell grid and the screen that writes only the cells that changed since the last frame.

use std::io::{self, Write};
use std::mem;

use crossterm::style::{Attribute, Color, Colors, SetAttribute, SetColors, SetUnderlineColor};
use crossterm::{cursor, queue, terminal};

const SYMBOL_CAP: usize = 22;

/// A grapheme stored inline. Empty means the cell is covered by the wide grapheme to its left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Symbol {
    len: u8,
    bytes: [u8; SYMBOL_CAP],
}

impl Symbol {
    const CONTINUATION: Symbol = Symbol {
        len: 0,
        bytes: [0; SYMBOL_CAP],
    };

    fn new(s: &str) -> Self {
        // shortcut: graphemes over 22 bytes (long emoji ZWJ sequences) show as U+FFFD.
        let s = if s.len() > SYMBOL_CAP { "\u{FFFD}" } else { s };

        let mut bytes = [0; SYMBOL_CAP];

        bytes[..s.len()].copy_from_slice(s.as_bytes());

        Symbol {
            len: s.len() as u8,
            bytes,
        }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    symbol: Symbol,
    pub fg: Color,
    pub bg: Color,
    /// A wavy underline in this colour, for diagnostics.
    pub underline: Option<Color>,
}

#[derive(Clone, Debug)]
pub struct Grid {
    width: u16,
    height: u16,
    cells: Vec<Cell>,
}

impl Grid {
    pub fn new(width: u16, height: u16) -> Self {
        let blank = Cell {
            symbol: Symbol::new(" "),
            fg: Color::Reset,
            bg: Color::Reset,
            underline: None,
        };

        Self {
            width,
            height,
            cells: vec![blank; width as usize * height as usize],
        }
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    pub fn fill(&mut self, fg: Color, bg: Color) {
        let blank = Cell {
            symbol: Symbol::new(" "),
            fg,
            bg,
            underline: None,
        };

        self.cells.fill(blank);
    }

    /// Puts a grapheme `width` cells wide at `(x, y)`. Out-of-bounds parts are dropped.
    pub fn set(&mut self, x: u16, y: u16, symbol: &str, width: usize, fg: Color, bg: Color) {
        if y >= self.height || x as usize + width > self.width as usize {
            return;
        }

        let i = y as usize * self.width as usize + x as usize;

        self.cells[i] = Cell {
            symbol: Symbol::new(symbol),
            fg,
            bg,
            underline: None,
        };

        for cell in &mut self.cells[i + 1..i + width] {
            *cell = Cell {
                symbol: Symbol::CONTINUATION,
                fg,
                bg,
                underline: None,
            };
        }
    }

    /// Each row as text, wide graphemes once.
    #[cfg(test)]
    pub fn rows(&self) -> Vec<String> {
        self.cells
            .chunks(self.width as usize)
            .map(|row| {
                row.iter()
                    .map(|c| String::from_utf8_lossy(c.symbol.as_bytes()).into_owned())
                    .collect()
            })
            .collect()
    }

    /// Underlines the cell at `(x, y)` with a wavy line.
    pub fn underline(&mut self, x: u16, y: u16, color: Color) {
        if let Some(cell) = self.cell_mut(x, y) {
            cell.underline = Some(color);
        }
    }

    pub fn cell_mut(&mut self, x: u16, y: u16) -> Option<&mut Cell> {
        if x >= self.width || y >= self.height {
            return None;
        }

        self.cells
            .get_mut(y as usize * self.width as usize + x as usize)
    }
}

/// Owns the current and previous frames and turns their difference into one buffered write.
pub struct Screen {
    current: Grid,
    previous: Grid,
    full_redraw: bool,
    out: Vec<u8>,
}

impl Screen {
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            current: Grid::new(width, height),
            previous: Grid::new(width, height),
            full_redraw: true,
            out: Vec::with_capacity(64 * 1024),
        }
    }

    pub fn resize(&mut self, width: u16, height: u16) {
        *self = Self::new(width, height);
    }

    pub fn grid(&mut self) -> &mut Grid {
        &mut self.current
    }

    /// Writes the changed cells and places the cursor, inside a synchronized update.
    pub fn flush(&mut self, cursor_at: Option<(u16, u16)>, w: &mut impl Write) -> io::Result<()> {
        let out = &mut self.out;

        out.clear();

        queue!(out, terminal::BeginSynchronizedUpdate, cursor::Hide)?;

        // Where the terminal cursor is, when known. Only plain ASCII advances it predictably;
        // anything else is followed by an explicit move, in case the terminal disagrees on width.
        let mut at: Option<(u16, u16)> = None;

        let mut colors: Option<(Color, Color)> = None;

        let mut underline: Option<Color> = None;

        let width = self.current.width;

        for (i, (cell, old)) in self
            .current
            .cells
            .iter()
            .zip(&self.previous.cells)
            .enumerate()
        {
            if (!self.full_redraw && cell == old) || cell.symbol == Symbol::CONTINUATION {
                continue;
            }

            let x = (i % width as usize) as u16;

            let y = (i / width as usize) as u16;

            if at != Some((x, y)) {
                queue!(out, cursor::MoveTo(x, y))?;
            }

            if colors != Some((cell.fg, cell.bg)) {
                queue!(out, SetColors(Colors::new(cell.fg, cell.bg)))?;

                colors = Some((cell.fg, cell.bg));
            }

            if underline != cell.underline {
                match cell.underline {
                    Some(color) => queue!(
                        out,
                        SetUnderlineColor(color),
                        SetAttribute(Attribute::Undercurled)
                    )?,
                    None => queue!(out, SetAttribute(Attribute::NoUnderline))?,
                }

                underline = cell.underline;
            }

            let bytes = cell.symbol.as_bytes();

            out.extend_from_slice(bytes);

            at = (bytes.len() == 1 && bytes[0].is_ascii_graphic() || bytes == b" ")
                .then_some((x + 1, y))
                .filter(|&(x, _)| x < width);
        }

        if underline.is_some() {
            queue!(out, SetAttribute(Attribute::NoUnderline))?;
        }

        if let Some((x, y)) = cursor_at {
            queue!(out, cursor::MoveTo(x, y), cursor::Show)?;
        }

        queue!(out, terminal::EndSynchronizedUpdate)?;

        w.write_all(out)?;

        w.flush()?;

        mem::swap(&mut self.current, &mut self.previous);

        self.full_redraw = false;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(screen: &mut Screen, text: &str) -> String {
        let grid = screen.grid();

        grid.fill(Color::Reset, Color::Reset);

        for (x, c) in text.chars().enumerate() {
            grid.set(x as u16, 0, &c.to_string(), 1, Color::Reset, Color::Reset);
        }

        let mut out = Vec::new();

        screen.flush(None, &mut out).unwrap();

        String::from_utf8(out).unwrap()
    }

    #[test]
    fn second_frame_writes_only_changes() {
        let mut screen = Screen::new(4, 1);

        let first = frame(&mut screen, "abcd");

        assert!(first.contains("abcd"));

        let second = frame(&mut screen, "abXd");

        assert!(second.contains("\x1b[1;3H"), "{second:?}");

        assert!(second.ends_with("X\x1b[?2026l"), "{second:?}");

        assert!(!second.contains('a') && !second.contains('d'), "{second:?}");

        let third = frame(&mut screen, "abXd");

        assert!(!third.contains('X'), "{third:?}");
    }

    #[test]
    fn wide_symbol_covers_next_cell() {
        let mut screen = Screen::new(3, 1);

        let grid = screen.grid();

        grid.set(0, 0, "漢", 2, Color::Reset, Color::Reset);

        grid.set(2, 0, "x", 1, Color::Reset, Color::Reset);

        let mut out = Vec::new();

        screen.flush(None, &mut out).unwrap();

        let text = String::from_utf8(out).unwrap();

        // Explicit move after the wide symbol, and nothing printed for its second cell.
        assert!(text.contains("漢\x1b[1;3Hx"), "{text:?}");
    }

    #[test]
    fn wide_symbol_at_edge_is_dropped() {
        let mut grid = Grid::new(2, 1);

        grid.set(1, 0, "漢", 2, Color::Reset, Color::Reset);

        assert_eq!(grid.cells[1].symbol, Symbol::new(" "));
    }
}
