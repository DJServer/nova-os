use nova_abi::{
    FRAME_SIZE,
    elf::{MAX_IMAGE_PAGES, Permission, StackNote, USER_END, UserElf, stack_note},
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
        (DATA_HEADER + 16, user::STACK_GUARD),
        (DATA_HEADER + 16, user::RESERVED_END - FRAME_SIZE),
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
fn places_the_shared_window_above_the_stack_in_the_reserved_range() {
    let bytes = elf();
    let window = nova_abi::buffers::WINDOW_PAGES as u64 * FRAME_SIZE;
    assert_eq!(
        UserElf::parse(&bytes).unwrap().shared_base(),
        Some(user::STACK_TOP)
    );
    assert_eq!(user::STACK_TOP + window, user::RESERVED_END);
    // The first page past the reserved range loads again.
    let mut bytes = elf();
    write(
        &mut bytes,
        DATA_HEADER + 16,
        &user::RESERVED_END.to_le_bytes(),
    );
    assert!(UserElf::parse(&bytes).is_ok());
}

/// Append `notes` as a third program header of type PT_NOTE.
fn with_notes(notes: &[u8]) -> Vec<u8> {
    const NOTE_HEADER: usize = DATA_HEADER + 56;
    let mut bytes = elf();
    let offset = bytes.len();
    bytes.extend_from_slice(notes);
    write(&mut bytes, 56, &3_u16.to_le_bytes());
    write(&mut bytes, NOTE_HEADER, &4_u32.to_le_bytes());
    write(&mut bytes, NOTE_HEADER + 4, &4_u32.to_le_bytes());
    write(&mut bytes, NOTE_HEADER + 8, &(offset as u64).to_le_bytes());
    write(
        &mut bytes,
        NOTE_HEADER + 32,
        &(notes.len() as u64).to_le_bytes(),
    );
    bytes
}

fn note_bytes(bytes: u64) -> Vec<u8> {
    let note = StackNote::new(bytes);
    // SAFETY: StackNote is plain repr(C) data without padding.
    unsafe { core::slice::from_raw_parts((&raw const note).cast::<u8>(), size_of::<StackNote>()) }
        .to_vec()
}

#[test]
fn reads_the_stack_size_from_its_note() {
    assert_eq!(UserElf::parse(&elf()).unwrap().stack_pages, 1);
    assert_eq!(UserElf::parse(&with_notes(&[])).unwrap().stack_pages, 1);
    for (bytes, pages) in [(0, 1), (1, 1), (4096, 1), (4097, 2), (64 * 1024, 16)] {
        let image = with_notes(&note_bytes(bytes));
        let parsed = UserElf::parse(&image).unwrap();
        assert_eq!(parsed.stack_pages, pages, "{bytes} bytes");
        assert_eq!(parsed.segments().count(), 2);
    }
    let largest = user::MAX_STACK_PAGES as u64 * FRAME_SIZE;
    assert!(UserElf::parse(&with_notes(&note_bytes(largest))).is_ok());
    assert!(UserElf::parse(&with_notes(&note_bytes(largest + 1))).is_err());
    assert_eq!(user::stack_bottom(user::MAX_STACK_PAGES), user::STACK_LIMIT);
}

#[test]
fn skips_foreign_notes_and_rejects_malformed_ones() {
    // A GNU build ID note: owner "GNU", type 3, four descriptor bytes.
    let mut notes = vec![4, 0, 0, 0, 4, 0, 0, 0, 3, 0, 0, 0];
    notes.extend_from_slice(b"GNU\0");
    notes.extend_from_slice(&[1, 2, 3, 4]);
    assert_eq!(stack_note(&notes), Ok(None));
    notes.extend_from_slice(&note_bytes(8192));
    assert_eq!(stack_note(&notes), Ok(Some(2)));

    let twice = [note_bytes(8192), note_bytes(8192)].concat();
    assert!(stack_note(&twice).is_err());
    let valid = note_bytes(8192);
    assert!(stack_note(&valid[..valid.len() - 1]).is_err());
    assert!(stack_note(&valid[..8]).is_err());
    let mut wrong_size = valid.clone();
    wrong_size[4] = 4;
    assert!(stack_note(&wrong_size).is_err());
    let mut huge_name = valid;
    huge_name[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(stack_note(&huge_name).is_err());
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
