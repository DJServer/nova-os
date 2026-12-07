use nova_abi::{
    FRAME_SIZE,
    elf::{MAX_IMAGE_PAGES, Permission, USER_END, UserElf},
    user,
};

const TEXT_HEADER: usize = 64;
const DATA_HEADER: usize = TEXT_HEADER + 56;
const TEXT_OFFSET: usize = 4096;
const DATA_OFFSET: usize = 8192;

fn write(bytes: &mut [u8], offset: usize, value: &[u8]) {
    bytes[offset..offset + value.len()].copy_from_slice(value);
}

fn set_load(bytes: &mut [u8], offset: usize, flags: u32, file_offset: u64, address: u64) {
    write(bytes, offset, &1_u32.to_le_bytes());
    write(bytes, offset + 4, &flags.to_le_bytes());
    write(bytes, offset + 8, &file_offset.to_le_bytes());
    write(bytes, offset + 16, &address.to_le_bytes());
    write(bytes, offset + 32, &2_u64.to_le_bytes());
    write(bytes, offset + 40, &4_u64.to_le_bytes());
    write(bytes, offset + 48, &FRAME_SIZE.to_le_bytes());
}

fn elf() -> Vec<u8> {
    let mut bytes = vec![0; DATA_OFFSET + 2];
    bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    write(&mut bytes, 16, &2_u16.to_le_bytes());
    write(&mut bytes, 18, &62_u16.to_le_bytes());
    write(&mut bytes, 20, &1_u32.to_le_bytes());
    write(&mut bytes, 24, &(user::TEXT_BASE + 1).to_le_bytes());
    write(&mut bytes, 32, &(TEXT_HEADER as u64).to_le_bytes());
    write(&mut bytes, 52, &64_u16.to_le_bytes());
    write(&mut bytes, 54, &56_u16.to_le_bytes());
    write(&mut bytes, 56, &2_u16.to_le_bytes());
    set_load(
        &mut bytes,
        TEXT_HEADER,
        5,
        TEXT_OFFSET as u64,
        user::TEXT_BASE,
    );
    set_load(
        &mut bytes,
        DATA_HEADER,
        6,
        DATA_OFFSET as u64,
        user::DATA_BASE,
    );
    write(&mut bytes, TEXT_OFFSET, &[0xcc, 0xc3]);
    write(&mut bytes, DATA_OFFSET, &[13, 37]);
    bytes
}

#[test]
fn reads_the_file_entry_and_zero_fill_extent() {
    let bytes = elf();
    let parsed = UserElf::parse(&bytes).unwrap();
    assert_eq!(parsed.entry, user::TEXT_BASE + 1);
    let mut segments = parsed.segments();
    let text = segments.next().unwrap();
    let data = segments.next().unwrap();
    assert_eq!(text.bytes, [0xcc, 0xc3]);
    assert_eq!(data.bytes, [13, 37]);
    assert_eq!(data.memory_bytes - data.bytes.len(), 2);
}

#[test]
fn bounds_checks_headers_and_file_extents() {
    let bytes = elf();
    for length in [0, 63, DATA_HEADER, TEXT_OFFSET + 1, DATA_OFFSET + 1] {
        assert!(UserElf::parse(&bytes[..length]).is_err(), "length {length}");
    }
    for (offset, value) in [
        (32, u64::MAX),
        (32, 0),
        (DATA_HEADER + 8, u64::MAX),
        (DATA_HEADER + 8, (DATA_OFFSET + 1) as u64),
        (DATA_HEADER + 8, TEXT_OFFSET as u64),
        (DATA_HEADER + 32, 5),
        (DATA_HEADER + 40, 0),
    ] {
        let mut bytes = bytes.clone();
        write(&mut bytes, offset, &value.to_le_bytes());
        assert!(UserElf::parse(&bytes).is_err(), "field {offset} = {value}");
    }
}

#[test]
fn rejects_wrong_machine_permissions_mappings_and_entry() {
    let mut bytes = elf();
    write(&mut bytes, 18, &183_u16.to_le_bytes());
    assert!(UserElf::parse(&bytes).is_err());
    let mut bytes = elf();
    write(&mut bytes, TEXT_HEADER + 4, &7_u32.to_le_bytes());
    assert!(UserElf::parse(&bytes).is_err());
    let mut bytes = elf();
    write(&mut bytes, DATA_HEADER, &3_u32.to_le_bytes());
    assert!(UserElf::parse(&bytes).is_err());
    for (offset, value) in [
        (24, user::TEXT_BASE + 2),
        (24, user::DATA_BASE),
        (DATA_HEADER + 16, user::TEXT_BASE),
        (DATA_HEADER + 16, user::STACK_BASE),
    ] {
        let mut bytes = elf();
        write(&mut bytes, offset, &value.to_le_bytes());
        assert!(UserElf::parse(&bytes).is_err(), "field {offset} = {value}");
    }
}

#[test]
fn loads_sparse_segments_with_independent_permissions_under_one_image_budget() {
    const RODATA_HEADER: usize = DATA_HEADER + 56;
    let mut bytes = elf();
    let text_base = 0x5ff000;
    let data_base = 0x4200_0000;
    let rodata_offset = DATA_OFFSET + 4096;
    bytes.resize(rodata_offset + 2, 0);
    write(&mut bytes, 56, &3_u16.to_le_bytes());
    set_load(&mut bytes, RODATA_HEADER, 4, rodata_offset as u64, 0x800000);
    let text_pages = 20_u64;
    for (offset, value) in [
        (24, text_base + 1),
        (TEXT_HEADER + 16, text_base),
        (TEXT_HEADER + 40, FRAME_SIZE * text_pages),
        (DATA_HEADER + 16, data_base),
        (DATA_HEADER + 40, FRAME_SIZE * 43),
    ] {
        write(&mut bytes, offset, &value.to_le_bytes());
    }
    let parsed = UserElf::parse(&bytes).unwrap();
    let segments: Vec<_> = parsed.segments().collect();
    assert_eq!(segments[0].base, text_base);
    assert_eq!(segments[0].permission, Permission::Execute);
    assert_eq!(segments[0].pages(), text_pages as usize);
    assert_eq!(segments[1].base, data_base);
    assert_eq!(segments[1].permission, Permission::Write);
    assert_eq!(segments[2].permission, Permission::ReadOnly);

    for (offset, value) in [
        (24, text_base + 2),
        (24, 0x800000),
        (DATA_HEADER + 16, text_base + FRAME_SIZE),
        (DATA_HEADER + 16, user::STACK_GUARD),
        (DATA_HEADER + 16, USER_END - FRAME_SIZE),
        (DATA_HEADER + 16, USER_END),
        (DATA_HEADER + 16, data_base + 1),
        // The text and read-only pages pass the image budget.
        (TEXT_HEADER + 40, FRAME_SIZE * MAX_IMAGE_PAGES as u64),
    ] {
        let mut malformed = bytes.clone();
        write(&mut malformed, offset, &value.to_le_bytes());
        assert!(
            UserElf::parse(&malformed).is_err(),
            "field {offset} = {value}"
        );
    }
}

#[test]
fn keeps_the_previous_extended_addresses_valid() {
    let mut bytes = elf();
    for (offset, value) in [
        (24, user::EXTENDED_TEXT_BASE),
        (TEXT_HEADER + 16, user::EXTENDED_TEXT_BASE),
        (DATA_HEADER + 16, user::EXTENDED_DATA_BASE),
    ] {
        write(&mut bytes, offset, &value.to_le_bytes());
    }
    assert!(UserElf::parse(&bytes).is_ok());
}

#[test]
fn places_the_shared_window_above_the_stack_outside_segments() {
    let mut bytes = elf();
    let window = nova_abi::buffers::WINDOW_PAGES as u64 * FRAME_SIZE;
    assert_eq!(
        UserElf::parse(&bytes).unwrap().shared_base(),
        Some(user::STACK_TOP)
    );

    // A segment in the first free range moves the window past it.
    write(&mut bytes, DATA_HEADER + 16, &user::STACK_TOP.to_le_bytes());
    write(&mut bytes, DATA_HEADER + 40, &(window + 1).to_le_bytes());
    assert_eq!(
        UserElf::parse(&bytes).unwrap().shared_base(),
        Some(user::STACK_TOP + 2 * window)
    );
}

#[test]
fn rejects_segments_in_the_heap_region() {
    let heap_end = user::HEAP_BASE + user::HEAP_REGION_PAGES as u64 * FRAME_SIZE;
    for base in [user::HEAP_BASE, heap_end - FRAME_SIZE] {
        let mut bytes = elf();
        write(&mut bytes, DATA_HEADER + 16, &base.to_le_bytes());
        assert!(UserElf::parse(&bytes).is_err(), "segment at {base:#x}");
    }
    // The region's first page after the end is ordinary user memory.
    let mut bytes = elf();
    write(&mut bytes, DATA_HEADER + 16, &heap_end.to_le_bytes());
    assert!(UserElf::parse(&bytes).is_ok());
}

#[test]
fn bounds_only_the_image_pages_of_a_writable_segment() {
    let mut bytes = elf();
    let data_base = 0x4200_0000;
    // A writable segment's zero-filled tail may reach the heap region.
    let tail = user::HEAP_BASE - data_base;
    write(&mut bytes, DATA_HEADER + 16, &data_base.to_le_bytes());
    write(&mut bytes, DATA_HEADER + 40, &tail.to_le_bytes());
    let parsed = UserElf::parse(&bytes).unwrap();
    let data = parsed.segments().nth(1).unwrap();
    assert_eq!(data.image_pages(), 1);
    assert_eq!(data.zero_pages(), (tail / FRAME_SIZE) as usize - 1);
    assert_eq!(data.zero_base(), data_base + FRAME_SIZE);
    assert_eq!(parsed.segments().next().unwrap().zero_pages(), 0);

    // One page more overlaps the heap region.
    write(
        &mut bytes,
        DATA_HEADER + 40,
        &(tail + FRAME_SIZE).to_le_bytes(),
    );
    assert!(UserElf::parse(&bytes).is_err());
}
