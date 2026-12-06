//! Solid-rectangle drawing shared by the kernel console and user-space
//! renderers: a canvas trait, bitmap text and a clipping adapter.

use crate::{desktop::Rect, glyphs::glyph};

/// A surface that accepts solid rectangles. Implementations clip to their own
/// bounds; callers may pass rectangles that extend past them.
pub trait Canvas {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32);
}

/// Draw `text` with the 5x7 font in cells of 6x9 pixels, each pixel `scale`
/// device pixels square.
pub fn draw_text(
    canvas: &mut (impl Canvas + ?Sized),
    x: usize,
    y: usize,
    scale: usize,
    color: u32,
    text: &[u8],
) {
    for (index, &character) in text.iter().enumerate() {
        for (row, mask) in glyph(character).into_iter().enumerate() {
            for column in 0..5 {
                if mask & (1 << (4 - column)) != 0 {
                    canvas.fill_rect(
                        x + (index * 6 + column) * scale,
                        y + row * scale,
                        scale,
                        scale,
                        color,
                    );
                }
            }
        }
    }
}

/// A canvas that ignores drawing outside one rectangle.
pub struct Clip<'a, C: Canvas + ?Sized> {
    canvas: &'a mut C,
    area: Rect,
}

impl<'a, C: Canvas + ?Sized> Clip<'a, C> {
    pub fn new(canvas: &'a mut C, area: Rect) -> Self {
        Self { canvas, area }
    }

    pub fn area(&self) -> Rect {
        self.area
    }
}

impl<C: Canvas + ?Sized> Canvas for Clip<'_, C> {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
        let visible = Rect::new(x, y, width, height).intersect(self.area);
        if !visible.is_empty() {
            self.canvas
                .fill_rect(visible.x, visible.y, visible.width, visible.height, rgb);
        }
    }
}
