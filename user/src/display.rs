//! The display grant from the task's side: map the framebuffer and read input.
//! Only a child the shell started with `run-desktop` may attach. See ADR 0085.

use core::arch::asm;
use nova_abi::{
    display::InputEvent,
    framebuffer::Layout,
    paint::Canvas,
    user::{TASK_CONTROL_VECTOR, TASK_DISPLAY_ATTACH, TASK_INPUT_READ, TASK_OK},
};

/// The framebuffer, mapped into this task.
pub struct Display {
    base: *mut u8,
    layout: Layout,
}

impl Display {
    pub fn dimensions(&self) -> (usize, usize) {
        (self.layout.width(), self.layout.height())
    }
}

/// Map the framebuffer. Return the kernel's status on refusal: denied without
/// the grant, busy when another task holds it, and platform unavailable
/// without a framebuffer and keyboard.
pub fn attach() -> Result<Display, u64> {
    let status: u64;
    let address: u64;
    let description: u64;
    // SAFETY: The task-control gate takes the operation in RAX and returns the
    // status in RAX, the address in RDX and the layout in RSI. It preserves
    // the other registers.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") TASK_DISPLAY_ATTACH => status,
            lateout("rdx") address,
            lateout("rsi") description,
            options(nostack, preserves_flags),
        );
    }
    if status != TASK_OK {
        return Err(status);
    }
    let layout = Layout::from_description(description).ok_or(status)?;
    Ok(Display {
        base: core::ptr::with_exposed_provenance_mut(address as usize),
        layout,
    })
}

/// Return the next keyboard or pointer event, if one is pending.
pub fn read_input() -> Option<InputEvent> {
    let status: u64;
    let word: u64;
    // SAFETY: As for `attach`, with the event returned in RDX.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") TASK_INPUT_READ => status,
            lateout("rdx") word,
            options(nostack, preserves_flags),
        );
    }
    (status == TASK_OK)
        .then(|| InputEvent::decode(word))
        .flatten()
}

impl Canvas for Display {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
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
                // SAFETY: The kernel mapped the whole layout read-write for
                // this task, and the rectangle is clipped to its pixel grid.
                unsafe { start.wrapping_add(column).write_volatile(pixel) };
            }
        }
    }
}
