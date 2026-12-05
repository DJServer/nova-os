use nova_abi::acpi::{self, Error, MAX_PROCESSORS, Processor, TABLE_BYTES, Topology};

const RSDP: usize = 0xff0;
const ROOT: usize = 0x1ff0;
const MADT: usize = 0x2ff0;
const OTHER: usize = 0x3900;
const LAPIC: u64 = 0xfee0_0000;

fn seal(bytes: &mut [u8], offset: usize) {
    bytes[offset] = 0;
    bytes[offset] = 0_u8.wrapping_sub(bytes.iter().copied().fold(0, u8::wrapping_add));
}

fn table(signature: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 36];
    bytes.extend_from_slice(body);
    let length = bytes.len() as u32;
    bytes[..4].copy_from_slice(signature);
    bytes[4..8].copy_from_slice(&length.to_le_bytes());
    bytes[8] = 1;
    seal(&mut bytes, 9);
    bytes
}

fn local_apic(uid: u8, id: u8, flags: u8) -> [u8; 8] {
    [0, 8, uid, id, flags, 0, 0, 0]
}

fn x2apic(uid: u32, id: u32, flags: u32) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[..2].copy_from_slice(&[9, 16]);
    bytes[4..8].copy_from_slice(&id.to_le_bytes());
    bytes[8..12].copy_from_slice(&flags.to_le_bytes());
    bytes[12..16].copy_from_slice(&uid.to_le_bytes());
    bytes
}

fn serialize_madt(entries: &[&[u8]]) -> Vec<u8> {
    let mut body = (LAPIC as u32).to_le_bytes().to_vec();
    body.extend_from_slice(&[0; 4]);
    for entry in entries {
        body.extend_from_slice(entry);
    }
    table(b"APIC", &body)
}

fn place(image: &mut [u8], address: usize, bytes: &[u8]) {
    image[address..address + bytes.len()].copy_from_slice(bytes);
}

fn fixture(entries: &[&[u8]], xsdt: bool) -> Vec<u8> {
    let mut image = vec![0; 0x5000];
    let mut pointer = [0; 36];
    pointer[..8].copy_from_slice(b"RSD PTR ");
    if xsdt {
        pointer[15] = 2;
        pointer[20..24].copy_from_slice(&36_u32.to_le_bytes());
        pointer[24..32].copy_from_slice(&(ROOT as u64).to_le_bytes());
    } else {
        pointer[16..20].copy_from_slice(&(ROOT as u32).to_le_bytes());
    }
    seal(&mut pointer[..20], 8);
    seal(&mut pointer, 32);
    place(&mut image, RSDP, &pointer);
    let mut addresses = Vec::new();
    for address in [OTHER, MADT] {
        if xsdt {
            addresses.extend_from_slice(&(address as u64).to_le_bytes());
        } else {
            addresses.extend_from_slice(&(address as u32).to_le_bytes());
        }
    }
    place(
        &mut image,
        ROOT,
        &table(if xsdt { b"XSDT" } else { b"RSDT" }, &addresses),
    );
    place(&mut image, MADT, &serialize_madt(entries));
    place(&mut image, OTHER, &table(b"FACP", &[]));
    image
}

fn discover(image: &[u8], bsp: u32) -> Result<Topology, Error> {
    acpi::discover(RSDP as u64, bsp, &mut [0; TABLE_BYTES], |address, bytes| {
        let start = address as usize;
        let Some(source) = start
            .checked_add(bytes.len())
            .and_then(|end| image.get(start..end))
        else {
            return false;
        };
        bytes.copy_from_slice(source);
        true
    })
}

#[test]
fn xsdt_keeps_enabled_lapic_and_x2apic_ids_and_uses_the_address_override() {
    let mut address_override = [0; 12];
    address_override[..2].copy_from_slice(&[5, 12]);
    address_override[4..12].copy_from_slice(&0x1_fee0_0000_u64.to_le_bytes());
    let image = fixture(
        &[
            &local_apic(7, 4, 1),
            &local_apic(8, 6, 2),
            &[47, 3, 0],
            &x2apic(258, 0x302, 1),
            &address_override,
        ],
        true,
    );
    let topology = discover(&image, 0x302).unwrap();
    assert_eq!(topology.bootstrap_id, 0x302);
    assert_eq!(topology.local_apic_address, 0x1_fee0_0000);
    assert_eq!(
        topology.processors(),
        &[
            Processor {
                apic_id: 4,
                acpi_uid: 7
            },
            Processor {
                apic_id: 0x302,
                acpi_uid: 258
            }
        ]
    );
}

#[test]
fn acpi_one_follows_the_rsdt() {
    let image = fixture(&[&local_apic(1, 3, 1)], false);
    let topology = discover(&image, 3).unwrap();
    assert_eq!(
        topology.processors(),
        &[Processor {
            apic_id: 3,
            acpi_uid: 1
        }]
    );
    assert_eq!(topology.local_apic_address, LAPIC);
}

#[test]
fn invalid_root_checksums_and_lengths_are_rejected() {
    let clean = fixture(&[&local_apic(0, 0, 1)], true);
    for field in [RSDP + 8, RSDP + 32] {
        let mut image = clean.clone();
        image[field] ^= 1;
        assert_eq!(discover(&image, 0), Err(Error::InvalidRsdp));
    }
    for field in [ROOT + 9, ROOT + 4, MADT + 9] {
        let mut image = clean.clone();
        image[field] ^= 0x80;
        assert_eq!(discover(&image, 0), Err(Error::InvalidTable));
    }
    let mut image = clean;
    place(&mut image, ROOT, &table(b"XSDT", &[0; 7]));
    assert_eq!(discover(&image, 0), Err(Error::InvalidTable));
}

#[test]
fn unreadable_and_ambiguous_tables_are_rejected() {
    let mut image = fixture(&[&local_apic(0, 0, 1)], true);
    let addresses = [OTHER as u64, u64::MAX].map(u64::to_le_bytes).concat();
    place(&mut image, ROOT, &table(b"XSDT", &addresses));
    assert_eq!(discover(&image, 0), Err(Error::Unreadable));
    place(
        &mut image,
        ROOT,
        &table(b"XSDT", &(OTHER as u64).to_le_bytes()),
    );
    assert_eq!(discover(&image, 0), Err(Error::MissingMadt));
    let addresses = [MADT as u64; 2].map(u64::to_le_bytes).concat();
    place(&mut image, ROOT, &table(b"XSDT", &addresses));
    assert_eq!(discover(&image, 0), Err(Error::DuplicateMadt));
}

#[test]
fn malformed_madt_records_are_rejected() {
    for truncated in [&[0][..], &[77, 0], &[77, 6, 0], &[9, 2], &[5, 2]] {
        let image = fixture(&[&local_apic(0, 0, 1), truncated], true);
        assert_eq!(discover(&image, 0), Err(Error::InvalidMadt));
    }
}

#[test]
fn bootstrap_and_processor_ids_must_be_unambiguous() {
    let first = local_apic(1, 2, 1);
    for duplicate in [x2apic(1, 0x302, 1), x2apic(5, 2, 1)] {
        let image = fixture(&[&first, &duplicate], true);
        assert_eq!(discover(&image, 2), Err(Error::DuplicateProcessor));
    }
    let image = fixture(&[&first, &local_apic(0, 3, 2)], true);
    assert_eq!(discover(&image, 3), Err(Error::MissingBootstrap));
}

#[test]
fn loader_handoff_must_match_the_complete_enabled_inventory() {
    let image = fixture(&[&local_apic(7, 4, 1), &x2apic(258, 0x302, 1)], true);
    let topology = discover(&image, 4).unwrap();
    let [bootstrap, secondary] = topology.processors() else {
        panic!("expected two enabled CPUs");
    };
    assert!(topology.matches_handoff(4, [*secondary, *bootstrap]));
    assert!(!topology.matches_handoff(0x302, [*secondary, *bootstrap]));
    assert!(!topology.matches_handoff(4, [*bootstrap]));
    assert!(!topology.matches_handoff(4, [*bootstrap, *bootstrap]));
    let foreign = Processor {
        acpi_uid: secondary.acpi_uid + 1,
        ..*secondary
    };
    assert!(!topology.matches_handoff(4, [*bootstrap, foreign]));
}

#[test]
fn oversized_inventory_is_rejected_without_truncation() {
    let processors: Vec<_> = (0..=MAX_PROCESSORS)
        .map(|id| local_apic(id as u8, id as u8, 1))
        .collect();
    let records: Vec<_> = processors.iter().map(|record| record.as_slice()).collect();
    let image = fixture(&records, true);
    assert_eq!(discover(&image, 0), Err(Error::TooManyProcessors));
}

#[test]
fn xapic_mmio_requires_a_page_outside_named_allocations() {
    use nova_abi::{FRAME_SIZE, Region};

    let base = 0xfee0_0000;
    let region = |address, length, kind| Region {
        base: address,
        length,
        kind,
    };
    assert!(acpi::xapic_page_available(base, &[]));
    assert!(acpi::xapic_page_available(
        base,
        &[region(base, FRAME_SIZE, 1)]
    ));
    for kind in [0, 2, 3, 4, 5, 6, 7] {
        assert!(!acpi::xapic_page_available(
            base,
            &[region(base + FRAME_SIZE - 1, 1, kind)]
        ));
    }
    assert!(acpi::xapic_page_available(
        base,
        &[
            region(base - FRAME_SIZE, FRAME_SIZE, 0),
            region(base + FRAME_SIZE, FRAME_SIZE, 7),
        ]
    ));
    for address in [0, base + 1, 1 << 52, u64::MAX - FRAME_SIZE + 1] {
        assert!(!acpi::xapic_page_available(address, &[]));
    }
}
