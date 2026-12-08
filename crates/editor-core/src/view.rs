//! The visible part of the text, in lines and visual columns.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Viewport {
    pub top: usize,
    /// With word wrap, the row of line `top` shown first.
    pub top_row: usize,
    pub left: usize,
    pub width: usize,
    pub height: usize,
}

impl Viewport {
    /// Scrolls the least amount that brings `(line, col)` into view.
    pub fn scroll_to(&mut self, line: usize, col: usize) {
        if line < self.top {
            self.top = line;
        } else if self.height > 0 && line >= self.top + self.height {
            self.top = line + 1 - self.height;
        }

        if col < self.left {
            self.left = col;
        } else if self.width > 0 && col >= self.left + self.width {
            self.left = col + 1 - self.width;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_table() {
        let view = Viewport {
            top: 10,
            top_row: 0,
            left: 5,
            width: 20,
            height: 10,
        };

        let cases = [
            ((12, 6), (10, 5)),
            ((3, 6), (3, 5)),
            ((25, 6), (16, 5)),
            ((12, 2), (10, 2)),
            ((12, 30), (10, 11)),
        ];

        for ((line, col), (top, left)) in cases {
            let mut v = view;

            v.scroll_to(line, col);

            assert_eq!((v.top, v.left), (top, left), "{line} {col}");
        }
    }
}
