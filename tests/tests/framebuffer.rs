use nova_abi::framebuffer::Layout;

#[test]
fn uses_the_row_pitch_and_channel_order() {
    let rgb = Layout::rgb32(3, 2, 16, [0, 8, 16]).unwrap();
    assert_eq!(rgb.pixel_offset(2, 1), Some(24));
    assert_eq!(rgb.pixel_offset(3, 0), None);
    assert_eq!(rgb.pixel_offset(0, 2), None);
    assert_eq!(rgb.encode(0x12_34_56), 0x56_34_12);
    let bgr = Layout::rgb32(3, 2, 16, [16, 8, 0]).unwrap();
    assert_eq!(bgr.encode(0x12_34_56), 0x12_34_56);
}

#[test]
fn rejects_invalid_dimensions_pitch_and_pixel_formats() {
    for (width, height, pitch, channels) in [
        (0, 2, 16, [0, 8, 16]),
        (3, 0, 16, [0, 8, 16]),
        (3, 2, 8, [0, 8, 16]),
        (3, 2, 13, [0, 8, 16]),
        (3, 2, 16, [0, 4, 16]),
        (3, 2, 16, [0, 0, 16]),
        (3, 2, 16, [0, 8, 32]),
        (u64::MAX, 2, 16, [0, 8, 16]),
        (3, u64::MAX, 16, [0, 8, 16]),
        (1024, 8193, 4096, [0, 8, 16]),
    ] {
        assert!(Layout::rgb32(width, height, pitch, channels).is_none());
    }
}

#[test]
fn maps_only_pages_covering_the_device_span() {
    let layout = Layout::rgb32(8, 2, 32, [16, 8, 0]).unwrap();
    assert_eq!(layout.page_range(0x20_0fc4), Some(0x20_0000..0x20_2000));
    assert_eq!(layout.page_range(0x20_0fc0), Some(0x20_0000..0x20_1000));
    assert!(layout.page_range(0x20_0fc1).is_none());
    assert!(layout.page_range(u64::MAX - 3).is_none());
}
