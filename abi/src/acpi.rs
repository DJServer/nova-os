//! Bounded ACPI processor inventory from firmware-owned physical memory.

pub const MAX_PROCESSORS: usize = 64;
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
}

impl Topology {
    pub fn processors(&self) -> &[Processor] {
        &self.processors[..self.count]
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
        let mut matched = 0_u64;
        for processor in processors {
            let Some(index) = self
                .processors()
                .iter()
                .position(|entry| *entry == processor)
            else {
                return false;
            };
            let bit = 1_u64 << index;
            if matched & bit != 0 {
                return false;
            }
            matched |= bit;
        }
        matched.count_ones() as usize == self.count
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
        if kind == *b"APIC" && madt.replace(address).is_some() {
            return Err(Error::DuplicateMadt);
        }
    }
    let madt = table(
        madt.ok_or(Error::MissingMadt)?,
        b"APIC",
        workspace,
        &mut read,
    )?;
    parse_madt(madt, bootstrap_id)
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
