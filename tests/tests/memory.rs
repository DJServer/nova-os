use nova_abi::{
    BOOTLOADER_RECLAIMABLE, FRAME_SIZE, FrameAllocator, RECYCLED_FRAME_CAPACITY, RECYCLED_PER_PAGE,
    Region, Summary, USABLE, recycled_storage_pages, summarize,
};

#[test]
fn returned_frames_are_reused_before_untouched_frames() {
    let regions = [Region {
        base: FRAME_SIZE,
        length: 3 * FRAME_SIZE,
        kind: USABLE,
    }];
    let mut allocator = FrameAllocator::new(&regions, 0x10_0000..0x10_1000).unwrap();
    let first = allocator.allocate().unwrap();
    let second = allocator.allocate().unwrap();
    // SAFETY: Both handles came from this allocator and were never mapped.
    unsafe {
        allocator.release(first).unwrap();
        allocator.release(second).unwrap();
    }
    assert_eq!(allocator.allocate().unwrap().start(), 2 * FRAME_SIZE);
    assert_eq!(allocator.allocate_recycled().unwrap().start(), FRAME_SIZE);
    assert!(allocator.allocate_recycled().is_none());
    assert_eq!(allocator.allocate().unwrap().start(), 3 * FRAME_SIZE);
    assert!(allocator.allocate().is_none());
}

#[test]
fn frame_batch_failure_preserves_recycled_and_untouched_frames() {
    let regions = [
        region(FRAME_SIZE, 2 * FRAME_SIZE, USABLE),
        region(3 * FRAME_SIZE, FRAME_SIZE, BOOTLOADER_RECLAIMABLE),
        region(4 * FRAME_SIZE, FRAME_SIZE, USABLE),
    ];
    let mut allocator = FrameAllocator::new(&regions, 0x10_0000..0x10_1000).unwrap();
    let first = allocator.allocate().unwrap();
    // SAFETY: This frame came from the allocator and was never mapped.
    unsafe { allocator.release(first) }.unwrap();
    assert!(allocator.allocate_batch::<4>().is_none());
    let mut slots = [const { None }; 4];
    assert!(allocator.allocate_into(&mut slots).is_none());
    assert!(slots.iter().all(Option::is_none));
    assert_eq!(allocator.recycled_frames(), 1);
    assert_eq!(
        allocator
            .allocate_batch::<3>()
            .unwrap()
            .map(|frame| frame.start()),
        [FRAME_SIZE, 2 * FRAME_SIZE, 4 * FRAME_SIZE],
    );
    assert!(allocator.allocate().is_none());
}

#[test]
fn taking_a_specific_recycled_frame_preserves_the_other_returns() {
    let regions = [region(FRAME_SIZE, 4 * FRAME_SIZE, USABLE)];
    let mut allocator = FrameAllocator::new(&regions, 0x10_0000..0x10_1000).unwrap();
    let first = allocator.allocate().unwrap();
    let second = allocator.allocate().unwrap();
    let third = allocator.allocate().unwrap();
    for frame in [first, second, third] {
        // SAFETY: These frames came from this allocator and were never mapped.
        unsafe { allocator.release(frame) }.unwrap();
    }
    assert!(allocator.take_recycled(4 * FRAME_SIZE).is_none());
    assert_eq!(
        allocator.take_recycled(2 * FRAME_SIZE).unwrap().start(),
        2 * FRAME_SIZE
    );
    assert!(allocator.take_recycled(2 * FRAME_SIZE).is_none());
    assert_eq!(
        allocator.allocate_recycled().unwrap().start(),
        3 * FRAME_SIZE
    );
    assert_eq!(allocator.allocate_recycled().unwrap().start(), FRAME_SIZE);
    assert_eq!(allocator.allocate().unwrap().start(), 4 * FRAME_SIZE);
}

#[test]
fn full_pool_returns_the_unconsumed_frame() {
    let count = RECYCLED_FRAME_CAPACITY + 1;
    let regions = [Region {
        base: FRAME_SIZE,
        length: count as u64 * FRAME_SIZE,
        kind: USABLE,
    }];
    let kernel_start = regions[0].base + regions[0].length;
    let mut allocator =
        FrameAllocator::new(&regions, kernel_start..kernel_start + FRAME_SIZE).unwrap();
    let mut frames = (0..count)
        .map(|_| allocator.allocate().unwrap())
        .collect::<Vec<_>>();
    let overflow = frames.pop().unwrap();
    let address = overflow.start();
    for frame in frames {
        // SAFETY: This handle came from this allocator and was never mapped.
        unsafe { allocator.release(frame) }.unwrap();
    }
    // SAFETY: The overflow handle also belongs to this allocator and is unmapped.
    let returned = unsafe { allocator.release(overflow) }.unwrap_err();
    assert_eq!(returned.start(), address);
    assert_ne!(allocator.allocate().unwrap().start(), address);
    // SAFETY: The rejected frame remained owned by this test and was never mapped.
    unsafe { allocator.release(returned) }.unwrap();
    assert_eq!(allocator.allocate().unwrap().start(), address);
}

#[test]
fn storage_pages_cover_every_frame_beyond_the_inline_pool() {
    let inline = RECYCLED_FRAME_CAPACITY as u64;
    assert_eq!(RECYCLED_PER_PAGE, 512);
    assert_eq!(recycled_storage_pages(0), 0);
    assert_eq!(recycled_storage_pages(inline), 0);
    assert_eq!(recycled_storage_pages(inline + 1), 1);
    assert_eq!(recycled_storage_pages(inline + 512), 1);
    assert_eq!(recycled_storage_pages(inline + 513), 2);
    // 128 MiB of frames, as in the QEMU guests.
    assert_eq!(recycled_storage_pages(32768), 64);
    // 1 TiB keeps one word per frame, 1/512 of memory.
    assert_eq!(recycled_storage_pages(1 << 28), (1 << 28) / 512);
}

#[test]
fn extended_pool_holds_every_frame_in_one_stack() {
    let count = 3 * RECYCLED_FRAME_CAPACITY;
    let regions = [Region {
        base: FRAME_SIZE,
        length: count as u64 * FRAME_SIZE,
        kind: USABLE,
    }];
    let kernel_start = regions[0].base + regions[0].length;
    let mut allocator =
        FrameAllocator::new(&regions, kernel_start..kernel_start + FRAME_SIZE).unwrap();
    let pages = recycled_storage_pages(count as u64) as usize;
    let storage: &'static mut [u64] =
        Box::leak(vec![0; pages * RECYCLED_PER_PAGE as usize].into_boxed_slice());
    let words = storage.len();
    assert!(allocator.extend_recycled(storage));
    assert!(!allocator.extend_recycled(Box::leak(Box::new([0u64; 1]))));
    assert_eq!(
        allocator.recycled_capacity(),
        RECYCLED_FRAME_CAPACITY + words
    );
    assert!(allocator.recycled_capacity() >= count);

    let frames = (0..count)
        .map(|_| allocator.allocate().unwrap())
        .collect::<Vec<_>>();
    assert!(allocator.allocate().is_none());
    let addresses = frames.iter().map(|frame| frame.start()).collect::<Vec<_>>();
    for frame in frames {
        // SAFETY: This handle came from this allocator and was never mapped.
        unsafe { allocator.release(frame) }.unwrap();
    }
    assert_eq!(allocator.recycled_frames(), count);
    assert_eq!(allocator.available_frames(), count as u64);

    // Take one inline frame and one spilled frame out of the middle.
    let inline = addresses[7];
    let spilled = addresses[RECYCLED_FRAME_CAPACITY + 9];
    assert_eq!(allocator.take_recycled(inline).unwrap().start(), inline);
    assert_eq!(allocator.take_recycled(spilled).unwrap().start(), spilled);
    assert!(allocator.take_recycled(spilled).is_none());

    // The rest come back last in, first out, across the inline boundary.
    let expected = addresses
        .iter()
        .rev()
        .copied()
        .filter(|&address| address != inline && address != spilled);
    for address in expected {
        assert_eq!(allocator.allocate().unwrap().start(), address);
    }
    assert!(allocator.allocate().is_none());
    assert_eq!(allocator.recycled_frames(), 0);
}

#[test]
fn accounts_only_immediately_usable_ranges() {
    let ranges = [
        (0, 4096, 1),
        (4096, 8192, 0),
        (12288, 4096, 5),
        (16384, 4096, 0),
        (20480, 4096, 99),
    ];
    let map = ranges.map(|(base, length, kind)| Ok(Region { base, length, kind }));
    assert_eq!(
        summarize(map),
        Ok(Summary {
            entries: 5,
            usable_bytes: 12288
        })
    );
    assert_eq!(
        summarize([map[1], Err("invalid descriptor pointer")]),
        Err("invalid descriptor pointer")
    );
}

fn region(base: u64, length: u64, kind: u64) -> Region {
    Region { base, length, kind }
}

#[test]
fn rejects_exclusive_region_overlaps_in_either_order() {
    let usable = region(0x2000, 0x3000, USABLE);
    for kind in [1, 6, 7, 99, BOOTLOADER_RECLAIMABLE] {
        let earlier = region(0x1000, 0x2000, kind);
        let later = region(0x3000, 0x1000, kind);
        assert!(summarize([Ok(earlier), Ok(usable)]).is_err());
        assert!(summarize([Ok(usable), Ok(later)]).is_err());
    }

    let reclaimable = region(0x5000, 0x2000, BOOTLOADER_RECLAIMABLE);
    let reserved = region(0x6000, 0x2000, 1);
    assert!(summarize([Ok(usable), Ok(reclaimable), Ok(reserved)]).is_err());
    assert!(
        summarize([
            Ok(usable),
            Ok(region(0x5001, 0x1000, BOOTLOADER_RECLAIMABLE))
        ])
        .is_err()
    );
    assert!(
        summarize([
            Ok(usable),
            Ok(region(0x7000, 0x1000, 1)),
            Ok(region(0x6000, 0x1000, 1))
        ])
        .is_err()
    );
}

#[test]
fn issues_each_usable_frame_across_fragments_and_stays_exhausted() {
    let regions = [
        region(0x1000, 0x2000, USABLE),
        region(0x3000, 0x1000, BOOTLOADER_RECLAIMABLE),
        region(0x4000, 0x1800, 1),
        region(0x5008, 0x800, 6),
        region(0x7000, 0x1000, USABLE),
        region(0x9000, 0x2000, 99),
        region(0xb000, 0x1000, USABLE),
    ];
    let mut allocator = FrameAllocator::new(&regions, 0x5000..0x6000).unwrap();
    assert_eq!(allocator.summary().usable_bytes, 4 * FRAME_SIZE);
    for address in [0x1000, 0x2000, 0x7000, 0xb000] {
        assert_eq!(allocator.allocate().unwrap().start(), address);
    }
    assert!(allocator.allocate().is_none());
    assert!(allocator.allocate().is_none());
}

#[test]
fn kernel_reservation_is_checked_independently_of_the_memory_type() {
    let regions = [region(0x1000, 0x4000, USABLE)];
    assert_eq!(
        FrameAllocator::new(&regions, 0x2000..0x3000).err(),
        Some("usable memory intersects the physical kernel image")
    );
    assert!(FrameAllocator::new(&regions, 0x5000..0x6000).is_ok());
    assert!(FrameAllocator::new(&regions, 0x5001..0x6000).is_err());
}

#[test]
fn issues_last_representable_aligned_frame_without_wrapping() {
    let end = !(FRAME_SIZE - 1);
    let regions = [region(end - FRAME_SIZE, FRAME_SIZE, USABLE)];
    let mut allocator = FrameAllocator::new(&regions, 0x1000..0x2000).unwrap();
    assert_eq!(allocator.allocate().unwrap().start(), end - FRAME_SIZE);
    assert!(allocator.allocate().is_none());
}
