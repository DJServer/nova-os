use core::{
    alloc::{GlobalAlloc, Layout},
    arch::asm,
    cell::UnsafeCell,
    hint::spin_loop,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};
use nova_abi::{
    FRAME_SIZE,
    user::{TASK_CONTROL_VECTOR, TASK_HEAP_GROW, TASK_HEAP_SHRINK, TASK_OK},
};

/// The heap pages this allocator manages. The kernel bounds a task's heap
/// only by its domain's frames (ADR 0106); this runtime keeps a small
/// fixed bitmap.
pub const RUNTIME_HEAP_PAGES: usize = 16;

const BLOCK_BYTES: usize = 64;
const PAGE_BYTES: usize = FRAME_SIZE as usize;
const BLOCK_COUNT: usize = PAGE_BYTES * RUNTIME_HEAP_PAGES / BLOCK_BYTES;
const BITMAP_WORDS: usize = BLOCK_COUNT / u64::BITS as usize;
const _: () = assert!(BLOCK_COUNT.is_multiple_of(u64::BITS as usize));

/// A NovaOS process heap allocator for use as a Rust global allocator.
///
/// Instances share the process-wide allocation state. The allocator owns the
/// task heap for the lifetime of the process.
pub struct HeapAllocator;

struct HeapState {
    locked: AtomicBool,
    state: UnsafeCell<State>,
}

// SAFETY: The lock serializes every access to the bitmap and the heap extent.
unsafe impl Sync for HeapState {}

static HEAP_STATE: HeapState = HeapState {
    locked: AtomicBool::new(false),
    state: UnsafeCell::new(State {
        base: 0,
        pages: 0,
        occupied: [0; BITMAP_WORDS],
    }),
};

impl HeapState {
    fn with_state<R>(&self, access: impl FnOnce(&mut State) -> R) -> R {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            spin_loop();
        }
        let _guard = Unlock(&self.locked);
        // SAFETY: The acquire lock makes this the only live reference to the state.
        access(unsafe { &mut *self.state.get() })
    }
}

struct Unlock<'a>(&'a AtomicBool);

impl Drop for Unlock<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

// SAFETY: Successful requests receive an aligned, exclusive range of mapped
// heap memory. A range remains mapped until its allocation has been freed.
unsafe impl GlobalAlloc for HeapAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        HEAP_STATE
            .with_state(|state| state.allocate(layout))
            .map_or(ptr::null_mut(), ptr::with_exposed_provenance_mut)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        HEAP_STATE.with_state(|state| state.free(pointer.addr(), layout));
    }
}

struct State {
    base: usize,
    pages: usize,
    occupied: [u64; BITMAP_WORDS],
}

impl State {
    fn allocate(&mut self, layout: Layout) -> Option<usize> {
        let count = blocks(layout);
        if count > BLOCK_COUNT {
            return None;
        }
        if self.base == 0 {
            self.base = heap_call(TASK_HEAP_GROW, 0)?;
        }
        let mut span = 0;
        for block in 0..BLOCK_COUNT {
            let (word, mask) = bit(block);
            let address = self.base + block * BLOCK_BYTES;
            if self.occupied[word] & mask != 0 {
                span = 0;
                continue;
            }
            if span == 0 && !address.is_multiple_of(layout.align()) {
                continue;
            }
            span += 1;
            if span == count {
                let end = block + 1;
                let pages = (end * BLOCK_BYTES).div_ceil(PAGE_BYTES);
                if pages > self.pages {
                    heap_call(TASK_HEAP_GROW, pages - self.pages)?;
                    self.pages = pages;
                }
                let start = end - count;
                self.set_range(start, count, true);
                return Some(self.base + start * BLOCK_BYTES);
            }
        }
        None
    }

    fn free(&mut self, address: usize, layout: Layout) {
        let start = (address - self.base) / BLOCK_BYTES;
        self.set_range(start, blocks(layout), false);
        let used = self
            .occupied
            .iter()
            .rposition(|&word| word != 0)
            .map_or(0, |index| {
                (index + 1) * u64::BITS as usize - self.occupied[index].leading_zeros() as usize
            });
        let pages = (used * BLOCK_BYTES).div_ceil(PAGE_BYTES);
        if pages < self.pages && heap_call(TASK_HEAP_SHRINK, self.pages - pages).is_some() {
            self.pages = pages;
        }
    }

    fn set_range(&mut self, start: usize, count: usize, occupied: bool) {
        for block in start..start + count {
            let (word, mask) = bit(block);
            if occupied {
                self.occupied[word] |= mask;
            } else {
                self.occupied[word] &= !mask;
            }
        }
    }
}

fn blocks(layout: Layout) -> usize {
    layout.size().max(1).div_ceil(BLOCK_BYTES)
}

fn bit(block: usize) -> (usize, u64) {
    let bits = u64::BITS as usize;
    (block / bits, 1_u64 << (block % bits))
}

fn heap_call(operation: u64, pages: usize) -> Option<usize> {
    let status: u64;
    let address: usize;
    // SAFETY: This task owns the heap. The task-control gate preserves the
    // calling registers and flags except for its documented result registers.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") operation => status,
            in("rdi") pages,
            lateout("rdx") address,
            options(nostack, preserves_flags),
        );
    }
    (status == TASK_OK).then_some(address)
}
