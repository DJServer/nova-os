use nova_abi::acpi::{
    self, Error, MAX_NODES, MAX_PROCESSORS, MemoryRange, Processor, TABLE_BYTES, Topology,
};

const RSDP: usize = 0xff0;
const ROOT: usize = 0x1ff0;
const OTHER: usize = 0x2f00;
const SRAT: usize = 0x3000;
const SLIT: usize = 0x6000;
const MADT: usize = 0x8000;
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
    numa_fixture(entries, xsdt, &[])
}

/// A fixture whose root also lists each `(address, table)` pair.
fn numa_fixture(entries: &[&[u8]], xsdt: bool, extra: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut image = vec![0; 0xc000];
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
    let listed = [OTHER, MADT]
        .into_iter()
        .chain(extra.iter().map(|(address, _)| *address));
    for address in listed {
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
    for (address, bytes) in extra {
        place(&mut image, *address, bytes);
    }
    image
}

fn lapic_affinity(domain: u32, id: u8, flags: u8) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[..4].copy_from_slice(&[0, 16, domain as u8, id]);
    bytes[4] = flags;
    bytes[9..12].copy_from_slice(&domain.to_le_bytes()[1..]);
    bytes
}

fn x2apic_affinity(domain: u32, id: u32, flags: u32) -> [u8; 24] {
    let mut bytes = [0; 24];
    bytes[..2].copy_from_slice(&[2, 24]);
    bytes[4..8].copy_from_slice(&domain.to_le_bytes());
    bytes[8..12].copy_from_slice(&id.to_le_bytes());
    bytes[12..16].copy_from_slice(&flags.to_le_bytes());
    bytes
}

fn memory_affinity(domain: u32, base: u64, length: u64, flags: u32) -> [u8; 40] {
    let mut bytes = [0; 40];
    bytes[..2].copy_from_slice(&[1, 40]);
    bytes[2..6].copy_from_slice(&domain.to_le_bytes());
    bytes[8..16].copy_from_slice(&base.to_le_bytes());
    bytes[16..24].copy_from_slice(&length.to_le_bytes());
    bytes[28..32].copy_from_slice(&flags.to_le_bytes());
    bytes
}

fn srat(records: &[&[u8]]) -> Vec<u8> {
    let mut body = 1_u32.to_le_bytes().to_vec();
    body.extend_from_slice(&[0; 8]);
    for record in records {
        body.extend_from_slice(record);
    }
    table(b"SRAT", &body)
}

fn slit(count: usize, distance: impl Fn(usize, usize) -> u8) -> Vec<u8> {
    let mut body = (count as u64).to_le_bytes().to_vec();
    for from in 0..count {
        for to in 0..count {
            body.push(distance(from, to));
        }
    }
    table(b"SLIT", &body)
}

/// Two processors with domains 7 and 3, which become nodes 0 and 1.
fn two_node_madt() -> [Vec<u8>; 2] {
    [local_apic(1, 2, 1).to_vec(), x2apic(2, 0x300, 1).to_vec()]
}

fn two_node_srat(extra: &[&[u8]]) -> Vec<u8> {
    let mut records: Vec<&[u8]> = Vec::new();
    let processor = lapic_affinity(7, 2, 1);
    let disabled = lapic_affinity(9, 2, 0);
    let absent = x2apic_affinity(11, 0x999, 1);
    let x2 = x2apic_affinity(3, 0x300, 1);
    let low = memory_affinity(7, 0, 0x8000_0000, 1);
    let unused = memory_affinity(12, 0x1_0000_0000, 0, 0);
    let high = memory_affinity(3, 0x1_0000_0000, 0x4000_0000, 1);
    let hotplug = memory_affinity(3, 0x2_0000_0000, 0x4000_0000, 3);
    records.extend([
        &processor[..],
        &disabled,
        &absent,
        &x2,
        &low,
        &unused,
        &high,
        &hotplug,
    ]);
    records.extend_from_slice(extra);
    srat(&records)
}

fn discover_numa(srat: Vec<u8>, slit: Option<Vec<u8>>) -> Topology {
    let madt = two_node_madt();
    let records: Vec<&[u8]> = madt.iter().map(Vec::as_slice).collect();
    let mut extra = vec![(SRAT, srat)];
    extra.extend(slit.map(|slit| (SLIT, slit)));
    discover(&numa_fixture(&records, true, &extra), 2).unwrap()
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
    let processors: Vec<_> = (0..=MAX_PROCESSORS as u32)
        .map(|id| x2apic(id, id * 2, 1))
        .collect();
    let records: Vec<_> = processors.iter().map(|record| record.as_slice()).collect();
    let image = fixture(&records, true);
    assert_eq!(discover(&image, 0), Err(Error::TooManyProcessors));
}

#[test]
fn a_full_inventory_of_x2apic_processors_matches_its_handoff() {
    assert_eq!(MAX_PROCESSORS, 256);
    let processors: Vec<_> = (0..MAX_PROCESSORS as u32)
        .map(|id| x2apic(id, id * 2, 1))
        .collect();
    let records: Vec<_> = processors.iter().map(|record| record.as_slice()).collect();
    let topology = discover(&fixture(&records, true), 0).unwrap();
    assert_eq!(topology.processors().len(), MAX_PROCESSORS);
    assert_eq!(topology.processors()[255].apic_id, 510);
    assert_eq!(topology.numa, Err(Error::MissingSrat));
    let reversed: Vec<_> = topology.processors().iter().rev().copied().collect();
    assert!(topology.matches_handoff(0, reversed.iter().copied()));
    assert!(!topology.matches_handoff(0, reversed[1..].iter().copied()));
    let mut repeated = reversed.clone();
    repeated[0] = repeated[255];
    assert!(!topology.matches_handoff(0, repeated));
}

#[test]
fn the_srat_assigns_processors_and_memory_to_dense_nodes() {
    let topology = discover_numa(two_node_srat(&[]), None);
    let numa = topology.numa.unwrap();
    assert_eq!(numa.node_count(), 2);
    assert_eq!((numa.proximity_domain(0), numa.proximity_domain(1)), (7, 3));
    assert_eq!((numa.processor_node(0), numa.processor_node(1)), (0, 1));
    assert_eq!(
        (topology.node_processors(0), topology.node_processors(1)),
        (1, 1)
    );
    assert_eq!(
        numa.memory(),
        &[
            MemoryRange {
                base: 0,
                length: 0x8000_0000,
                node: 0,
                hot_pluggable: false
            },
            MemoryRange {
                base: 0x1_0000_0000,
                length: 0x4000_0000,
                node: 1,
                hot_pluggable: false
            },
            MemoryRange {
                base: 0x2_0000_0000,
                length: 0x4000_0000,
                node: 1,
                hot_pluggable: true
            },
        ]
    );
    assert_eq!(numa.distance(0, 1), None);
}

#[test]
fn slit_localities_are_proximity_domains() {
    let distances = slit(8, |from, to| match (from, to) {
        _ if from == to => 10,
        (7, 3) => 21,
        (3, 7) => 31,
        _ => 99,
    });
    let numa = discover_numa(two_node_srat(&[]), Some(distances))
        .numa
        .unwrap();
    assert_eq!(numa.distance(0, 0), Some(10));
    assert_eq!(numa.distance(0, 1), Some(21));
    assert_eq!(numa.distance(1, 0), Some(31));
    assert_eq!(numa.distance(1, 1), Some(10));
}

#[test]
fn numa_errors_leave_the_processor_inventory_usable() {
    let cases: Vec<(Vec<u8>, Option<Vec<u8>>, Error)> = vec![
        (
            two_node_srat(&[&memory_affinity(3, 0x7fff_f000, 0x2000, 1)]),
            None,
            Error::InvalidSrat,
        ),
        (
            two_node_srat(&[&x2apic_affinity(4, 0x300, 1)]),
            None,
            Error::InvalidSrat,
        ),
        (two_node_srat(&[&[2, 16, 0, 0]]), None, Error::InvalidSrat),
        (two_node_srat(&[&[77, 1]]), None, Error::InvalidSrat),
        (
            two_node_srat(&[&memory_affinity(3, u64::MAX, 2, 1)]),
            None,
            Error::InvalidSrat,
        ),
        (
            srat(&[&lapic_affinity(7, 2, 1)]),
            None,
            Error::UnplacedProcessor,
        ),
        (
            two_node_srat(&[]),
            Some(slit(8, |_, _| 10)),
            Error::InvalidSlit,
        ),
        (
            two_node_srat(&[]),
            Some(slit(7, |from, to| if from == to { 10 } else { 20 })),
            Error::InvalidSlit,
        ),
        (
            two_node_srat(&[]),
            Some(slit(8, |from, to| if from == to { 10 } else { 9 })),
            Error::InvalidSlit,
        ),
    ];
    for (srat, slit, error) in cases {
        let topology = discover_numa(srat, slit);
        assert_eq!(topology.processors().len(), 2);
        assert_eq!(topology.numa, Err(error));
    }
    let mut corrupt = two_node_srat(&[]);
    corrupt[20] ^= 1;
    assert_eq!(discover_numa(corrupt, None).numa, Err(Error::InvalidSrat));
    let mut short = slit(8, |from, to| if from == to { 10 } else { 20 });
    short.truncate(short.len() - 1);
    let length = short.len() as u32;
    short[4..8].copy_from_slice(&length.to_le_bytes());
    seal(&mut short, 9);
    assert_eq!(
        discover_numa(two_node_srat(&[]), Some(short)).numa,
        Err(Error::InvalidSlit)
    );
}

#[test]
fn numa_tables_must_be_unique_and_nodes_bounded() {
    let madt = two_node_madt();
    let records: Vec<&[u8]> = madt.iter().map(Vec::as_slice).collect();
    let image = numa_fixture(
        &records,
        true,
        &[(SRAT, two_node_srat(&[])), (SRAT, two_node_srat(&[]))],
    );
    assert_eq!(discover(&image, 2).unwrap().numa, Err(Error::DuplicateSrat));
    let image = numa_fixture(
        &records,
        true,
        &[
            (SRAT, two_node_srat(&[])),
            (SLIT, slit(8, |from, to| if from == to { 10 } else { 20 })),
            (SLIT, slit(8, |from, to| if from == to { 10 } else { 20 })),
        ],
    );
    assert_eq!(discover(&image, 2).unwrap().numa, Err(Error::DuplicateSlit));
    let ranges: Vec<_> = (0..MAX_NODES as u64 - 2)
        .map(|node| memory_affinity(100 + node as u32, 0x1_0000_0000 * (node + 4), 4096, 1))
        .collect();
    let mut extra: Vec<&[u8]> = ranges.iter().map(|range| range.as_slice()).collect();
    let topology = discover_numa(two_node_srat(&extra), None);
    assert_eq!(topology.numa.unwrap().node_count(), MAX_NODES);
    let overflow = memory_affinity(99, 0x100_0000_0000, 4096, 1);
    extra.push(&overflow);
    assert_eq!(
        discover_numa(two_node_srat(&extra), None).numa,
        Err(Error::TooManyNodes)
    );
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

#[test]
fn local_and_remote_steals_preserve_exclusive_smt_pairs() {
    use nova_abi::smp::{CpuMask, CpuQueues, choose_cores};

    // Alternate nodes in firmware order, keep each physical core intact.
    let ids = [0_u32, 1, 4, 5, 2, 3, 6, 7];
    let cpus = ids.map(|id| x2apic(id, id, 1));
    let affinity = ids.map(|id| x2apic_affinity(id / 4, id, 1));
    let low = memory_affinity(0, 0, 1 << 30, 1);
    let high = memory_affinity(1, 1 << 30, 1 << 30, 1);
    let mut records: Vec<&[u8]> = affinity.iter().map(|a| a.as_slice()).collect();
    records.extend([low.as_slice(), high.as_slice()]);
    let madt: Vec<&[u8]> = cpus.iter().map(|a| a.as_slice()).collect();
    let fixture = numa_fixture(
        &madt,
        true,
        &[
            (SRAT, srat(&records)),
            (SLIT, slit(2, |a, b| if a == b { 10 } else { 21 })),
        ],
    );
    let topology = discover(&fixture, 0).unwrap();
    let numa = topology.numa.unwrap();
    let apics: Vec<_> = topology
        .processors()
        .iter()
        .map(|cpu| Some(cpu.apic_id))
        .collect();
    let mut peers = CpuMask::EMPTY;
    for i in 1..8 {
        peers.insert(i);
    }
    let dedicated = choose_cores(&apics, &peers, 1, 1).unwrap();
    assert_eq!(dedicated.iter().collect::<Vec<_>>(), [2, 3]);
    let peers = peers.without(&dedicated);
    let queues = CpuQueues::<16>::new();
    for (cpu, task) in [(2, 1), (6, 2), (5, 3)] {
        queues.push(cpu, task);
    }
    let mut near = CpuMask::EMPTY;
    let node = numa.processor_node(4);
    for cpu in peers.iter() {
        if numa.processor_node(cpu) == node {
            near.insert(cpu);
        }
    }
    assert_eq!(queues.steal_among(4, &near), Some((3, 5)));
    assert_eq!(queues.steal_among(4, &near), None);
    assert_eq!(queues.steal_among(4, &peers), Some((2, 6)));
    assert_eq!(numa.distance(node, numa.processor_node(6)), Some(21));
    assert_eq!(queues.steal_among(4, &peers), None);
    assert_eq!(queues.queue_of(1), Some(2));
    assert_eq!(queues.steal_among(3, &dedicated), Some((1, 2)));
    assert!(!queues.has_work());
}
