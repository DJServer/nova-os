//! A program whose zero-filled data is larger than the former 64-page image
//! budget. Its 4 MiB of BSS is mapped from frames charged to its task's
//! domain when it starts (ADR 0107). It checks that every page reads zero,
//! writes each page and reads the values back.

#![no_std]
#![no_main]

use core::{fmt::Write, ptr};
use nova_abi::FRAME_SIZE;
use nova_user::{
    console::Console,
    process::{self, Args},
};

/// Pages of zero-filled data, spanning more than one leaf table.
const PAGES: usize = 1024;
const PAGE: usize = FRAME_SIZE as usize;

static mut DATA: [u8; PAGES * PAGE] = [0; PAGES * PAGE];

nova_user::entry!(main);

fn main(_: Args<'_>) -> u64 {
    let base = (&raw mut DATA).cast::<u8>();
    for page in 0..PAGES {
        for offset in [0, PAGE - 1] {
            // SAFETY: The offset lies inside DATA, which only this
            // single-threaded program uses.
            let byte = unsafe { base.add(page * PAGE + offset) };
            // SAFETY: As above; the volatile access keeps the read.
            if unsafe { ptr::read_volatile(byte) } != 0 {
                return 1;
            }
            // SAFETY: As above.
            unsafe { ptr::write_volatile(byte, page as u8 ^ 0x5a) };
        }
    }
    for page in 0..PAGES {
        // SAFETY: As above.
        let byte = unsafe { ptr::read_volatile(base.add(page * PAGE + PAGE - 1)) };
        if byte != page as u8 ^ 0x5a {
            return 2;
        }
    }
    let address = base.addr();
    u64::from(
        writeln!(
            Console,
            "Zero-filled data: {PAGES} pages at 0x{address:x} read zero and hold their values."
        )
        .is_err(),
    )
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
