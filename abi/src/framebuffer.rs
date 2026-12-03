use core::ops::Range;

use crate::FRAME_SIZE;

const PIXEL_BYTES: u64 = 4;
const MAX_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy)]
pub struct Layout {
    width: usize,
    height: usize,
    pitch: usize,
    bytes: u64,
    shifts: [u8; 3],
}

impl Layout {
    pub fn rgb32(width: u64, height: u64, pitch: u64, shifts: [u8; 3]) -> Option<Self> {
        let row = width.checked_mul(PIXEL_BYTES)?;
        let bytes = height.checked_mul(pitch)?;
        if width == 0
            || height == 0
            || pitch < row
            || !pitch.is_multiple_of(PIXEL_BYTES)
            || bytes > MAX_BYTES
        {
            return None;
        }
        let mut channels = 0;
        for shift in shifts {
            if shift > 24 || shift % 8 != 0 || channels & (0xff_u32 << shift) != 0 {
                return None;
            }
            channels |= 0xff_u32 << shift;
        }
        Some(Self {
            width: width as usize,
            height: height as usize,
            pitch: pitch as usize,
            bytes,
            shifts,
        })
    }

    pub fn width(self) -> usize {
        self.width
    }

    pub fn height(self) -> usize {
        self.height
    }

    pub fn pixel_offset(self, x: usize, y: usize) -> Option<usize> {
        (x < self.width && y < self.height).then(|| y * self.pitch + x * PIXEL_BYTES as usize)
    }

    pub fn encode(self, rgb: u32) -> u32 {
        let [red, green, blue] = self.shifts;
        ((rgb >> 16) & 0xff) << red | ((rgb >> 8) & 0xff) << green | (rgb & 0xff) << blue
    }

    pub fn page_range(self, address: u64) -> Option<Range<u64>> {
        if !address.is_multiple_of(PIXEL_BYTES) {
            return None;
        }
        let mask = FRAME_SIZE - 1;
        let end = address.checked_add(self.bytes)?.checked_add(mask)? & !mask;
        Some((address & !mask)..end)
    }

    pub fn bytes(self) -> u64 {
        self.bytes
    }
}
