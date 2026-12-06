//! Solid-rectangle drawing shared by the kernel console and user-space
//! renderers: a canvas trait, bitmap text, a clipping adapter and off-screen
//! composition in bands.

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

/// An off-screen band of 0xRRGGBB pixels that stands for `area` of a larger
/// canvas, row by row. Drawing outside the area is ignored.
pub struct Band<'a> {
    pixels: &'a mut [u32],
    area: Rect,
}

impl<'a> Band<'a> {
    /// Return `None` when `pixels` cannot hold the area.
    pub fn new(pixels: &'a mut [u32], area: Rect) -> Option<Self> {
        let length = area.width.checked_mul(area.height)?;
        let pixels = pixels.get_mut(..length)?;
        Some(Self { pixels, area })
    }

    pub fn area(&self) -> Rect {
        self.area
    }

    /// Row `index` of the band, counted from its top.
    pub fn row(&self, index: usize) -> &[u32] {
        &self.pixels[index * self.area.width..][..self.area.width]
    }
}

impl Canvas for Band<'_> {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
        let area = self.area;
        let left = x.max(area.x);
        let top = y.max(area.y);
        let right = x.saturating_add(width).min(area.x + area.width);
        let bottom = y.saturating_add(height).min(area.y + area.height);
        if left >= right {
            return;
        }
        for row in top..bottom {
            let start = (row - area.y) * area.width + left - area.x;
            self.pixels[start..start + right - left].fill(rgb);
        }
    }
}

/// Repaint `area` off-screen, one band of `buffer` at a time. `draw` must
/// paint every pixel of the band it receives, because the band holds the
/// previous band's pixels. `show` then receives the finished band, so a
/// target that copies it writes each pixel of the area once.
pub fn compose(
    area: Rect,
    buffer: &mut [u32],
    mut draw: impl FnMut(&mut Band<'_>),
    mut show: impl FnMut(&Band<'_>),
) {
    if area.is_empty() || buffer.is_empty() {
        return;
    }
    let width = area.width.min(buffer.len());
    let rows = buffer.len() / width;
    let (right, bottom) = (area.x + area.width, area.y + area.height);
    let mut top = area.y;
    while top < bottom {
        let height = rows.min(bottom - top);
        let mut left = area.x;
        while left < right {
            let part = Rect::new(left, top, width.min(right - left), height);
            let mut band = Band::new(buffer, part).expect("the band fits the buffer");
            draw(&mut band);
            show(&band);
            left += part.width;
        }
        top += height;
    }
}
