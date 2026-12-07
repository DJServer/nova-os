//! The pixels a pointer drag has crossed on a client surface. The desktop's
//! test client draws them to show the moves and the release it received.

use crate::surface::{HEIGHT, WIDTH};

/// One bit per surface pixel and the end of the stroke in progress.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Trail {
    rows: [u128; HEIGHT],
    end: Option<(usize, usize)>,
}

impl Default for Trail {
    fn default() -> Self {
        Self::new()
    }
}

impl Trail {
    pub const fn new() -> Self {
        Self {
            rows: [0; HEIGHT],
            end: None,
        }
    }

    /// Start a stroke at a pressed pixel.
    pub fn press(&mut self, x: usize, y: usize) {
        self.set(x, y);
        self.end = Some((x, y));
    }

    /// Extend the stroke with a straight line to `x`, `y`. Without a stroke
    /// in progress, only mark the pixel.
    pub fn extend(&mut self, x: usize, y: usize) {
        let (mut column, mut row) = self.end.unwrap_or((x, y));
        // Bresenham's line from the stroke's end, which is already marked.
        let (dx, dy) = (x.abs_diff(column) as isize, -(y.abs_diff(row) as isize));
        let mut error = dx + dy;
        loop {
            self.set(column, row);
            if (column, row) == (x, y) {
                break;
            }
            let twice = 2 * error;
            if twice >= dy {
                error += dy;
                column = if x > column { column + 1 } else { column - 1 };
            }
            if twice <= dx {
                error += dx;
                row = if y > row { row + 1 } else { row - 1 };
            }
        }
        self.end = Some((x, y));
    }

    /// End the stroke at `x`, `y`.
    pub fn release(&mut self, x: usize, y: usize) {
        self.extend(x, y);
        self.end = None;
    }

    /// Whether the stroke crossed pixel `x`, `y`.
    pub fn contains(&self, x: usize, y: usize) -> bool {
        x < WIDTH && y < HEIGHT && self.rows[y] >> x & 1 != 0
    }

    fn set(&mut self, x: usize, y: usize) {
        if x < WIDTH && y < HEIGHT {
            self.rows[y] |= 1 << x;
        }
    }
}
