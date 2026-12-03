use nova_abi::{FRAME_SIZE, elf::UserElf, user};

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
    assert_eq!(parsed.text, [0xcc, 0xc3]);
    assert_eq!(parsed.data, [13, 37]);
    assert_eq!(parsed.bss_bytes, 2);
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
        (DATA_HEADER + 40, FRAME_SIZE + 1),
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
fn extended_layout_has_bounded_segments_and_a_file_backed_entry() {
    let capacity = FRAME_SIZE * user::MAX_SEGMENT_PAGES as u64;
    let mut bytes = elf();
    let data_offset = TEXT_OFFSET as u64 + capacity;
    bytes.resize((data_offset + FRAME_SIZE + 1) as usize, 0);
    let entry = user::EXTENDED_TEXT_BASE + capacity - 1;
    for (offset, value) in [
        (24, entry),
        (TEXT_HEADER + 16, user::EXTENDED_TEXT_BASE),
        (TEXT_HEADER + 32, capacity),
        (TEXT_HEADER + 40, capacity),
        (DATA_HEADER + 8, data_offset),
        (DATA_HEADER + 16, user::EXTENDED_DATA_BASE),
        (DATA_HEADER + 32, FRAME_SIZE + 1),
        (DATA_HEADER + 40, capacity),
    ] {
        write(&mut bytes, offset, &value.to_le_bytes());
    }
    let parsed = UserElf::parse(&bytes).unwrap();
    assert_eq!(parsed.entry, entry);
    assert_eq!(parsed.text_base, user::EXTENDED_TEXT_BASE);
    assert_eq!(parsed.data_base, user::EXTENDED_DATA_BASE);
    assert_eq!(parsed.text_memory_bytes, capacity as usize);
    assert_eq!(parsed.bss_bytes, (capacity - FRAME_SIZE - 1) as usize);

    for (offset, value) in [
        (24, user::EXTENDED_DATA_BASE),
        (TEXT_HEADER + 32, capacity - 1),
        (TEXT_HEADER + 40, capacity + 1),
        (DATA_HEADER + 8, data_offset - FRAME_SIZE),
        (DATA_HEADER + 16, user::DATA_BASE),
        (DATA_HEADER + 40, capacity + 1),
    ] {
        let mut malformed = bytes.clone();
        write(&mut malformed, offset, &value.to_le_bytes());
        assert!(
            UserElf::parse(&malformed).is_err(),
            "field {offset} = {value}"
        );
    }
}
