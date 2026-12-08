//! Bounded ACPI processor inventory from firmware-owned physical memory.

/// Logical CPUs in the topology, the ceiling of ADR 0098.
pub const MAX_PROCESSORS: usize = 256;
/// NUMA nodes the topology records, twice the ceiling of ADR 0098.
pub const MAX_NODES: usize = 16;
/// Enabled memory affinity ranges the topology records.
pub const MAX_MEMORY_RANGES: usize = 64;
pub const TABLE_BYTES: usize = 16 * 1024;
const MAX_ROOT_ENTRIES: usize = 256;
const SDT_HEADER: usize = 36;
const MADT_HEADER: usize = SDT_HEADER + 8;
const RSDP_V1: usize = 20;
const RSDP_V2: usize = 36;

/// A hardware-reported xAPIC page can occupy reserved or unlisted space.
/// Any overlap with a separately described allocation or device rejects it.
pub fn xapic_page_available(address: u64, regions: &[crate::Region]) -> bool {
    const RESERVED: u64 = 1; // Limine generic reserved memory.
    let Some(end) = address.checked_add(crate::FRAME_SIZE) else {
        return false;
    };
    address != 0
        && address.is_multiple_of(crate::FRAME_SIZE)
        && end <= 1 << 52
        && !regions.iter().any(|region| {
            region.kind != RESERVED
                && region.base < end
                && address < region.base.saturating_add(region.length)
        })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unreadable,
    InvalidRsdp,
    InvalidTable,
    MissingMadt,
    DuplicateMadt,
    InvalidMadt,
    DuplicateProcessor,
    TooManyProcessors,
    MissingBootstrap,
    /// The firmware has no SRAT, so it describes no NUMA topology.
    MissingSrat,
    DuplicateSrat,
    InvalidSrat,
    DuplicateSlit,
    InvalidSlit,
    TooManyNodes,
    TooManyMemoryRanges,
    /// The SRAT gives no proximity domain for an enabled processor.
    UnplacedProcessor,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Processor {
    pub apic_id: u32,
    pub acpi_uid: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Topology {
    pub bootstrap_id: u32,
    pub local_apic_address: u64,
    processors: [Processor; MAX_PROCESSORS],
    count: usize,
    /// The NUMA topology, or why the firmware describes none. A missing or
    /// malformed SRAT or SLIT leaves the processor inventory usable.
    pub numa: Result<Numa, Error>,
}

/// One enabled SRAT memory range and the node that holds it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MemoryRange {
    pub base: u64,
    pub length: u64,
    pub node: usize,
    pub hot_pluggable: bool,
}

/// NUMA nodes from the SRAT, with SLIT distances when the firmware has one.
/// Nodes are numbered densely in the order the SRAT first names their
/// proximity domains.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Numa {
    domains: [u32; MAX_NODES],
    node_count: usize,
    processor_nodes: [u8; MAX_PROCESSORS],
    memory: [MemoryRange; MAX_MEMORY_RANGES],
    memory_count: usize,
    distances: Option<[[u8; MAX_NODES]; MAX_NODES]>,
}

const _: () = assert!(MAX_NODES <= u8::MAX as usize);

impl Numa {
    pub fn node_count(&self) -> usize {
        self.node_count
    }

    /// The ACPI proximity domain of a node.
    pub fn proximity_domain(&self, node: usize) -> u32 {
        self.domains[..self.node_count][node]
    }

    /// The node of the processor at this index of `Topology::processors`.
    pub fn processor_node(&self, processor: usize) -> usize {
        usize::from(self.processor_nodes[processor])
    }

    pub fn memory(&self) -> &[MemoryRange] {
        &self.memory[..self.memory_count]
    }

    /// The SLIT distance from one node to another, 10 for the node itself.
    pub fn distance(&self, from: usize, to: usize) -> Option<u8> {
        assert!(from < self.node_count && to < self.node_count);
        self.distances.map(|distances| distances[from][to])
    }

    fn node(&mut self, domain: u32) -> Result<u8, Error> {
        if let Some(node) = self.domains[..self.node_count]
            .iter()
            .position(|&known| known == domain)
        {
            return Ok(node as u8);
        }
        *self
            .domains
            .get_mut(self.node_count)
            .ok_or(Error::TooManyNodes)? = domain;
        self.node_count += 1;
        Ok((self.node_count - 1) as u8)
    }
}

impl Topology {
    pub fn processors(&self) -> &[Processor] {
        &self.processors[..self.count]
    }

    /// The number of enabled processors in each node.
    pub fn node_processors(&self, node: usize) -> usize {
        let Ok(numa) = &self.numa else {
            return 0;
        };
        (0..self.count)
            .filter(|&index| numa.processor_node(index) == node)
            .count()
    }

    /// Compare the loader handoff with the complete enabled inventory.
    pub fn matches_handoff(
        &self,
        bootstrap_id: u32,
        processors: impl IntoIterator<Item = Processor>,
    ) -> bool {
        if self.bootstrap_id != bootstrap_id {
            return false;
        }
        let mut matched = crate::smp::CpuMask::EMPTY;
        for processor in processors {
            let Some(index) = self
                .processors()
                .iter()
                .position(|entry| *entry == processor)
            else {
                return false;
            };
            if !matched.insert(index) {
                return false;
            }
        }
        matched.count() == self.count
    }

    fn add(&mut self, processor: Processor) -> Result<(), Error> {
        if self.processors().iter().any(|existing| {
            existing.apic_id == processor.apic_id || existing.acpi_uid == processor.acpi_uid
        }) {
            return Err(Error::DuplicateProcessor);
        }
        *self
            .processors
            .get_mut(self.count)
            .ok_or(Error::TooManyProcessors)? = processor;
        self.count += 1;
        Ok(())
    }
}

/// The reader must copy the complete requested extent or indicate failure.
pub fn discover(
    rsdp: u64,
    bootstrap_id: u32,
    workspace: &mut [u8; TABLE_BYTES],
    mut read: impl FnMut(u64, &mut [u8]) -> bool,
) -> Result<Topology, Error> {
    let (root, entry_size, signature) = root_pointer(rsdp, workspace, &mut read)?;
    let directory = table(root, signature, workspace, &mut read)?;
    let entries = &directory[SDT_HEADER..];
    let mut madt = None;
    let (mut srat, mut slit): (Option<TableAddress>, Option<TableAddress>) = (None, None);
    if !entries.len().is_multiple_of(entry_size) || entries.len() / entry_size > MAX_ROOT_ENTRIES {
        return Err(Error::InvalidTable);
    }
    for entry in entries.chunks_exact(entry_size) {
        let address = if entry_size == 8 {
            le64(entry)
        } else {
            u64::from(le32(entry))
        };
        let mut kind = [0; 4];
        read_at(address, &mut kind, &mut read)?;
        match &kind {
            b"APIC" if madt.replace(address).is_some() => return Err(Error::DuplicateMadt),
            // A NUMA table seen twice is ambiguous, but only for NUMA.
            b"SRAT" => srat = Some(srat.map_or(Ok(address), |_| Err(Error::DuplicateSrat))),
            b"SLIT" => slit = Some(slit.map_or(Ok(address), |_| Err(Error::DuplicateSlit))),
            _ => {}
        }
    }
    let madt = table(
        madt.ok_or(Error::MissingMadt)?,
        b"APIC",
        workspace,
        &mut read,
    )?;
    let mut topology = parse_madt(madt, bootstrap_id)?;
    topology.numa = numa(&topology, srat, slit, workspace, &mut read);
    Ok(topology)
}

/// A NUMA table's address, or the error that makes it ambiguous.
type TableAddress = Result<u64, Error>;

fn numa(
    topology: &Topology,
    srat: Option<TableAddress>,
    slit: Option<TableAddress>,
    workspace: &mut [u8],
    read: &mut impl FnMut(u64, &mut [u8]) -> bool,
) -> Result<Numa, Error> {
    let srat =
        table(srat.ok_or(Error::MissingSrat)??, b"SRAT", workspace, read).map_err(srat_error)?;
    let mut numa = parse_srat(topology, srat)?;
    if let Some(slit) = slit {
        let slit = slit?;
        let slit = table(slit, b"SLIT", workspace, read).map_err(|error| match error {
            Error::InvalidTable => Error::InvalidSlit,
            other => other,
        })?;
        numa.distances = Some(parse_slit(&numa, slit)?);
    }
    Ok(numa)
}

fn srat_error(error: Error) -> Error {
    match error {
        Error::InvalidTable => Error::InvalidSrat,
        other => other,
    }
}

const SRAT_HEADER: usize = SDT_HEADER + 12;
const NO_NODE: u8 = u8::MAX;

fn parse_srat(topology: &Topology, table: &[u8]) -> Result<Numa, Error> {
    let mut records = table.get(SRAT_HEADER..).ok_or(Error::InvalidSrat)?;
    let mut numa = Numa {
        domains: [0; MAX_NODES],
        node_count: 0,
        processor_nodes: [NO_NODE; MAX_PROCESSORS],
        memory: [MemoryRange::default(); MAX_MEMORY_RANGES],
        memory_count: 0,
        distances: None,
    };
    while !records.is_empty() {
        let length = usize::from(*records.get(1).ok_or(Error::InvalidSrat)?);
        let (record, remaining) = records.split_at_checked(length).ok_or(Error::InvalidSrat)?;
        if length < 2 {
            return Err(Error::InvalidSrat);
        }
        match (record[0], length) {
            (0, 16) => {
                let domain = u32::from(record[2]) | (le32(&record[8..12]) & !0xff);
                processor_affinity(topology, &mut numa, u32::from(record[3]), domain, record[4])?;
            }
            (2, 24) => {
                let domain = le32(&record[4..8]);
                let apic_id = le32(&record[8..12]);
                processor_affinity(topology, &mut numa, apic_id, domain, record[12])?;
            }
            (1, 40) => {
                let flags = le32(&record[28..32]);
                if flags & 1 != 0 {
                    let range = MemoryRange {
                        base: le64(&record[8..16]),
                        length: le64(&record[16..24]),
                        node: usize::from(numa.node(le32(&record[2..6]))?),
                        hot_pluggable: flags & 2 != 0,
                    };
                    let end = range
                        .base
                        .checked_add(range.length)
                        .ok_or(Error::InvalidSrat)?;
                    if range.length == 0
                        || numa
                            .memory()
                            .iter()
                            .any(|other| other.base < end && range.base < other.base + other.length)
                    {
                        return Err(Error::InvalidSrat);
                    }
                    *numa
                        .memory
                        .get_mut(numa.memory_count)
                        .ok_or(Error::TooManyMemoryRanges)? = range;
                    numa.memory_count += 1;
                }
            }
            (0..=2, _) => return Err(Error::InvalidSrat),
            _ => {}
        }
        records = remaining;
    }
    if numa.processor_nodes[..topology.count].contains(&NO_NODE) {
        return Err(Error::UnplacedProcessor);
    }
    Ok(numa)
}

/// Record an enabled SRAT processor entry. Firmware also lists processors
/// it does not enable, so an entry for an APIC ID outside the MADT inventory
/// is skipped.
fn processor_affinity(
    topology: &Topology,
    numa: &mut Numa,
    apic_id: u32,
    domain: u32,
    flags: u8,
) -> Result<(), Error> {
    if flags & 1 == 0 {
        return Ok(());
    }
    let Some(index) = topology
        .processors()
        .iter()
        .position(|processor| processor.apic_id == apic_id)
    else {
        return Ok(());
    };
    if numa.processor_nodes[index] != NO_NODE {
        return Err(Error::InvalidSrat);
    }
    numa.processor_nodes[index] = numa.node(domain)?;
    Ok(())
}

/// Map SLIT localities, which are proximity domains, to dense nodes.
fn parse_slit(numa: &Numa, table: &[u8]) -> Result<[[u8; MAX_NODES]; MAX_NODES], Error> {
    let count = table
        .get(SDT_HEADER..SDT_HEADER + 8)
        .map(le64)
        .ok_or(Error::InvalidSlit)?;
    let count = usize::try_from(count)
        .ok()
        .filter(|&count| count.checked_mul(count) == Some(table.len() - SDT_HEADER - 8))
        .ok_or(Error::InvalidSlit)?;
    let matrix = &table[SDT_HEADER + 8..];
    let mut distances = [[0; MAX_NODES]; MAX_NODES];
    for from in 0..numa.node_count {
        for to in 0..numa.node_count {
            let (row, column) = (numa.domains[from] as usize, numa.domains[to] as usize);
            if row >= count || column >= count {
                return Err(Error::InvalidSlit);
            }
            let distance = matrix[row * count + column];
            if (from == to) != (distance == 10) || distance < 10 {
                return Err(Error::InvalidSlit);
            }
            distances[from][to] = distance;
        }
    }
    Ok(distances)
}

fn root_pointer(
    address: u64,
    workspace: &mut [u8],
    read: &mut impl FnMut(u64, &mut [u8]) -> bool,
) -> Result<(u64, usize, &'static [u8; 4]), Error> {
    let prefix = &mut workspace[..RSDP_V1];
    read_at(address, prefix, read)?;
    if !prefix.starts_with(b"RSD PTR ") || !checksum(prefix) {
        return Err(Error::InvalidRsdp);
    }
    let rsdt = u64::from(le32(&prefix[16..20]));
    if prefix[15] == 0 {
        return Ok((rsdt, 4, b"RSDT"));
    }
    if prefix[15] < 2 {
        return Err(Error::InvalidRsdp);
    }
    let header = &mut workspace[..RSDP_V2];
    read_at(address, header, read)?;
    let length = le32(&header[20..24]) as usize;
    if !(RSDP_V2..=workspace.len()).contains(&length) {
        return Err(Error::InvalidRsdp);
    }
    let root = &mut workspace[..length];
    read_at(address, root, read)?;
    if !checksum(root) {
        return Err(Error::InvalidRsdp);
    }
    let xsdt = le64(&root[24..32]);
    if xsdt != 0 {
        Ok((xsdt, 8, b"XSDT"))
    } else {
        Ok((rsdt, 4, b"RSDT"))
    }
}

fn table<'a>(
    address: u64,
    signature: &[u8; 4],
    workspace: &'a mut [u8],
    read: &mut impl FnMut(u64, &mut [u8]) -> bool,
) -> Result<&'a [u8], Error> {
    let header = &mut workspace[..SDT_HEADER];
    read_at(address, header, read)?;
    let length = le32(&header[4..8]) as usize;
    if !(SDT_HEADER..=workspace.len()).contains(&length) {
        return Err(Error::InvalidTable);
    }
    let table = &mut workspace[..length];
    read_at(address, table, read)?;
    if !table.starts_with(signature) || !checksum(table) {
        return Err(Error::InvalidTable);
    }
    Ok(table)
}

fn parse_madt(table: &[u8], bootstrap_id: u32) -> Result<Topology, Error> {
    let mut records = table.get(MADT_HEADER..).ok_or(Error::InvalidMadt)?;
    let mut topology = Topology {
        bootstrap_id,
        local_apic_address: u64::from(le32(&table[36..40])),
        processors: [Processor::default(); MAX_PROCESSORS],
        count: 0,
        numa: Err(Error::MissingSrat),
    };
    let mut overridden = false;
    while !records.is_empty() {
        let length = usize::from(*records.get(1).ok_or(Error::InvalidMadt)?);
        let (record, remaining) = records.split_at_checked(length).ok_or(Error::InvalidMadt)?;
        if length < 2 {
            return Err(Error::InvalidMadt);
        }
        match record[0] {
            0 if length == 8 => {
                if le32(&record[4..8]) & 1 != 0 {
                    if record[3] == u8::MAX {
                        return Err(Error::InvalidMadt);
                    }
                    topology.add(Processor {
                        acpi_uid: u32::from(record[2]),
                        apic_id: u32::from(record[3]),
                    })?;
                }
            }
            5 if length == 12 && !overridden && record[2..4] == [0; 2] => {
                topology.local_apic_address = le64(&record[4..12]);
                overridden = true;
            }
            9 if length == 16 && record[2..4] == [0; 2] => {
                if le32(&record[8..12]) & 1 != 0 {
                    let apic_id = le32(&record[4..8]);
                    if apic_id == u32::MAX {
                        return Err(Error::InvalidMadt);
                    }
                    topology.add(Processor {
                        acpi_uid: le32(&record[12..16]),
                        apic_id,
                    })?;
                }
            }
            0 | 5 | 9 => return Err(Error::InvalidMadt),
            _ => {}
        }
        records = remaining;
    }
    if topology.local_apic_address == 0
        || topology.local_apic_address >= (1 << 52)
        || !topology
            .local_apic_address
            .is_multiple_of(crate::FRAME_SIZE)
    {
        return Err(Error::InvalidMadt);
    }
    if !topology
        .processors()
        .iter()
        .any(|processor| processor.apic_id == bootstrap_id)
    {
        return Err(Error::MissingBootstrap);
    }
    Ok(topology)
}

fn read_at(
    address: u64,
    bytes: &mut [u8],
    read: &mut impl FnMut(u64, &mut [u8]) -> bool,
) -> Result<(), Error> {
    if address == 0
        || address
            .checked_add(bytes.len() as u64)
            .is_none_or(|end| end > 1 << 52)
        || !read(address, bytes)
    {
        return Err(Error::Unreadable);
    }
    Ok(())
}

fn checksum(bytes: &[u8]) -> bool {
    bytes.iter().copied().fold(0_u8, u8::wrapping_add) == 0
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("four-byte ACPI field"))
}

fn le64(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes.try_into().expect("eight-byte ACPI field"))
}
