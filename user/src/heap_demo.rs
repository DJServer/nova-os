extern crate alloc;

use alloc::{boxed::Box, vec::Vec};
use core::{arch::asm, hint::black_box};
use nova_abi::{
    FRAME_SIZE,
    user::{CONSOLE_WRITE_VECTOR, HEAP_MAX_PAGES},
};
use nova_user::heap::HeapAllocator;

#[global_allocator]
static HEAP: HeapAllocator = HeapAllocator;

#[repr(align(256))]
struct Aligned(u64);

#[unsafe(no_mangle)]
extern "C" fn nova_heap_demo() -> u64 {
    if !exercise() {
        return 70;
    }
    for byte in b"Heap allocator OK\n" {
        let status: u64;
        // SAFETY: The shell's output gate accepts one ASCII byte and returns status.
        unsafe {
            asm!(
                "int {vector}",
                vector = const CONSOLE_WRITE_VECTOR,
                in("rdi") u64::from(*byte),
                lateout("rax") status,
                options(nostack, preserves_flags),
            );
        }
        if status != 0 {
            return 71;
        }
    }
    0
}

fn exercise() -> bool {
    let first = black_box(Box::new(17_u64));
    let first_address = (&*first as *const u64).addr();
    let aligned = black_box(Box::new(Aligned(29)));
    if !(&*aligned as *const Aligned)
        .addr()
        .is_multiple_of(align_of::<Aligned>())
    {
        return false;
    }
    drop(first);
    let reused = black_box(Box::new(37_u64));
    if (&*reused as *const u64).addr() != first_address {
        return false;
    }

    let mut values = Vec::new();
    for value in 0..1300_u32 {
        values.push(black_box(value));
    }
    let mut oversized = Vec::<u8>::new();
    let limit = HEAP_MAX_PAGES * FRAME_SIZE as usize;
    oversized.try_reserve_exact(limit + 1).is_err()
        && values.iter().copied().eq(0..1300)
        && aligned.0 == 29
        && *reused == 37
}
