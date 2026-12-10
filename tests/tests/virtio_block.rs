use nova_abi::storage::{
    block::Error,
    virtio::{
        DATA, DMA_BYTES, DmaAddress, FLUSH, HEADER, Layout, Operation, PAGE_BYTES, READ_ONLY,
        RING_BYTES, Request, STATUS, completion_pending, features,
    },
};

#[test]
fn writable_devices_require_flush_and_only_supported_features_are_negotiated() {
    assert_eq!(features(0), Err(Error::Device));
    assert_eq!(features(1 << 28), Err(Error::Device));
    assert_eq!(features(FLUSH | (1 << 28)), Ok(FLUSH));
    assert_eq!(features(READ_ONLY | (1 << 28)), Ok(READ_ONLY));
    assert_eq!(features(u32::MAX), Ok(READ_ONLY | FLUSH));
    assert_eq!(Operation::Read(0).written_bytes(), 513);
    assert_eq!(Operation::Write(0).written_bytes(), 1);
    assert_eq!(Operation::Flush.written_bytes(), 1);
}

#[test]
fn split_rings_fit_the_dma_reservation_and_wrap_slots() {
    for invalid in [0, 1, 2, 3, 5, 257, 512, u16::MAX] {
        assert_eq!(Layout::new(invalid), None);
    }
    for count in [4, 128, 256] {
        let layout = Layout::new(count).unwrap();
        let last = count - 1;
        assert_eq!(layout.available, usize::from(count) * 16);
        assert_eq!(layout.used % PAGE_BYTES, 0);
        assert!(layout.available_slot(last) + 4 <= layout.used);
        assert!(layout.used_slot(last) + 10 <= RING_BYTES);
        assert_eq!(layout.available_slot(count), layout.available_slot(0));
        assert_eq!(layout.used_slot(u16::MAX), layout.used_slot(last));
    }
    let layout = Layout::new(256).unwrap();
    assert_eq!(layout.available, PAGE_BYTES);
    assert_eq!(layout.used, 2 * PAGE_BYTES);
}

#[test]
fn rejects_unaligned_and_out_of_range_dma_without_truncating_the_pfn() {
    let highest = (1_u64 << 44) - DMA_BYTES as u64;
    assert_eq!(DmaAddress::new(0), None);
    assert_eq!(DmaAddress::new(0x1001), None);
    assert_eq!(DmaAddress::new(highest + PAGE_BYTES as u64), None);
    assert_eq!(DmaAddress::new(u64::MAX), None);
    assert_eq!(DmaAddress::new(0x1000).unwrap().pfn(), 1);
    assert_eq!(DmaAddress::new(highest).unwrap().pfn(), u32::MAX - 3);
}

#[test]
fn encodes_distinct_direction_chains_and_a_data_free_flush() {
    let base = 0x20_0000;
    let dma = DmaAddress::new(base).unwrap();
    let read = Request::new(Operation::Read(31), 32, dma).unwrap();
    let write = Request::new(Operation::Write(31), 32, dma).unwrap();
    let flush = Request::new(Operation::Flush, 32, dma).unwrap();
    let [header, data, status] = read.descriptors;
    assert_eq!(
        read.header,
        [0, 0, 0, 0, 0, 0, 0, 0, 31, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(header.address, base + HEADER as u64);
    assert_eq!((header.length, header.flags, header.next), (16, 1, 1));
    assert_eq!(data.address, base + DATA as u64);
    assert_eq!((data.length, data.flags, data.next), (512, 3, 2));
    assert_eq!(status.address, base + STATUS as u64);
    assert_eq!((status.length, status.flags, status.next), (1, 2, 0));
    assert_eq!(write.header[0], 1);
    assert_eq!(write.descriptors[1].flags, 1);
    assert_eq!(
        flush.header,
        [4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(flush.descriptors[header.next as usize], status);
    assert!(matches!(
        Request::new(Operation::Read(32), 32, dma),
        Err(Error::Device)
    ));
    assert!(matches!(
        Request::new(Operation::Write(0), 0, dma),
        Err(Error::Device)
    ));
    assert!(Request::new(Operation::Write(u64::from(u32::MAX)), 1 << 32, dma).is_ok());
    // Sectors beyond 32 bits reach the device's 64-bit request field.
    let request = Request::new(Operation::Read((1 << 33) + 5), 1 << 34, dma).unwrap();
    assert_eq!(request.header[8..], ((1_u64 << 33) + 5).to_le_bytes());
    assert!(Request::new(Operation::Read(1 << 34), 1 << 34, dma).is_err());
}

#[test]
fn progress_requires_exactly_one_completion_even_across_u16_wrap() {
    assert_eq!(completion_pending(10, 10), Ok(true));
    assert_eq!(completion_pending(10, 11), Ok(false));
    assert_eq!(completion_pending(u16::MAX, 0), Ok(false));
    assert_eq!(completion_pending(10, 9), Err(Error::Device));
    assert_eq!(completion_pending(10, 12), Err(Error::Device));
    assert_eq!(completion_pending(u16::MAX, 1), Err(Error::Device));
}
