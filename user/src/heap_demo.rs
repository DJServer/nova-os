extern crate alloc;

use alloc::{boxed::Box, vec::Vec};
use core::hint::black_box;
use nova_abi::FRAME_SIZE;
use nova_user::{
    console,
    heap::{HeapAllocator, RUNTIME_HEAP_PAGES},
};

#[global_allocator]
static HEAP: HeapAllocator = HeapAllocator;

#[repr(align(256))]
struct Aligned(u64);

#[unsafe(no_mangle)]
pub(crate) extern "C" fn nova_heap_demo() -> u64 {
    if !exercise() {
        return 70;
    }
    if console::write("Heap allocator OK\n").is_err() {
        return 71;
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
    let limit = RUNTIME_HEAP_PAGES * FRAME_SIZE as usize;
    oversized.try_reserve_exact(limit + 1).is_err()
        && values.iter().copied().eq(0..1300)
        && aligned.0 == 29
        && *reused == 37
}
