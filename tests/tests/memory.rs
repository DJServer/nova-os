use nova_abi::{
    BOOTLOADER_RECLAIMABLE, FRAME_SIZE, FrameAllocator, Region, Summary, USABLE, summarize,
};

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
