use core::ptr;

use nova_abi::framebuffer::Layout;

pub struct Framebuffer {
    base: *mut u8,
    layout: Layout,
}

impl Framebuffer {
    /// # Safety
    /// The caller owns this framebuffer mapping for the lifetime of the object.
    /// The base is 4-byte aligned and the span described by layout is writable
    /// device memory. No other CPU or renderer may write through this mapping.
    pub unsafe fn new(base: u64, layout: Layout) -> Self {
        Self {
            base: ptr::without_provenance_mut(base as usize),
            layout,
        }
    }

    pub fn dimensions(&self) -> (usize, usize) {
        (self.layout.width(), self.layout.height())
    }

    pub fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
        let (screen_width, screen_height) = self.dimensions();
        let right = x.saturating_add(width).min(screen_width);
        let bottom = y.saturating_add(height).min(screen_height);
        if x >= right {
            return;
        }
        let pixel = self.layout.encode(rgb);
        for row in y..bottom {
            let offset = self.layout.pixel_offset(x, row).expect("clipped pixel");
            let start = self.base.wrapping_add(offset).cast::<u32>();
            for column in 0..right - x {
                // SAFETY: The rectangle is clipped to the declared pixel grid.
                // Each word is aligned and belongs to the writable device span.
                unsafe { start.wrapping_add(column).write_volatile(pixel) };
            }
        }
    }
}

impl nova_abi::paint::Canvas for Framebuffer {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
        Framebuffer::fill_rect(self, x, y, width, height, rgb);
    }
}
