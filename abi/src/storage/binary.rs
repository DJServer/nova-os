use crate::{
    package::MAX_PACKAGE_SIZE,
    ramfs::{MAX_NAME, valid_name},
};

use super::{
    CHECKSUM_OFFSET, DISK_BYTES, SECTOR_BYTES, Sector,
    block::{BlockDevice, Error as BlockError},
    checksum, checksum_extend,
    files::FileError,
    record_generation, record_sector, seal,
    volume::{Error, Volume, next_generation},
};

pub const MAX_BINARY_FILES: usize = 4;
pub const MAX_BINARY_BYTES: usize = MAX_PACKAGE_SIZE;
const HEADER_START: u32 = 39;
const DATA_START: u32 = HEADER_START + 2 * MAX_BINARY_FILES as u32;
const BANK_SECTORS: u32 = MAX_BINARY_BYTES.div_ceil(SECTOR_BYTES) as u32;
pub(super) const END_SECTOR: u32 = DATA_START + 2 * MAX_BINARY_FILES as u32 * BANK_SECTORS;
const MAGIC: &[u8; 8] = b"NOVA-BIN";
const NAME_OFFSET: usize = 25;
const _: () = assert!(NAME_OFFSET + MAX_NAME < CHECKSUM_OFFSET);
const _: () =
    assert!(HEADER_START > super::CATALOG_SECTORS[1] + super::catalog::PAYLOAD_SECTORS as u32);
const _: () = assert!(
    (DATA_START + 2 * MAX_BINARY_FILES as u32 * BANK_SECTORS) as u64 * SECTOR_BYTES as u64
        <= DISK_BYTES
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BinaryInfo {
    pub bytes: usize,
    pub checksum: u32,
}

struct Header<'a> {
    generation: u64,
    name: &'a str,
    info: BinaryInfo,
}

impl<'a> Header<'a> {
    fn decode(bytes: &'a Sector) -> Option<Self> {
        let generation = record_generation(bytes, MAGIC)?;
        let length = usize::try_from(u32::from_le_bytes(bytes[16..20].try_into().ok()?)).ok()?;
        let name_len = usize::from(bytes[24]);
        if !(1..=MAX_BINARY_BYTES).contains(&length) || name_len > MAX_NAME {
            return None;
        }
        let name = core::str::from_utf8(&bytes[NAME_OFFSET..NAME_OFFSET + name_len]).ok()?;
        if !valid_name(name) {
            return None;
        }
        let checksum = u32::from_le_bytes(bytes[20..24].try_into().ok()?);
        Some(Self {
            generation,
            name,
            info: BinaryInfo {
                bytes: length,
                checksum,
            },
        })
    }

    fn encode(&self) -> Sector {
        let mut header = record_sector(MAGIC, self.generation);
        header[16..20].copy_from_slice(&(self.info.bytes as u32).to_le_bytes());
        header[20..24].copy_from_slice(&self.info.checksum.to_le_bytes());
        header[24] = self.name.len() as u8;
        header[NAME_OFFSET..NAME_OFFSET + self.name.len()].copy_from_slice(self.name.as_bytes());
        seal(header)
    }
}

pub struct BinaryFile<'a, D> {
    disk: &'a mut D,
    start: u32,
    info: BinaryInfo,
}

impl<D: BlockDevice> BinaryFile<'_, D> {
    pub fn info(&self) -> BinaryInfo {
        self.info
    }

    /// Copy the whole payload into the start of `output` and check the
    /// checksum of exactly the copied bytes. Use this to load an executable:
    /// `open_binary` verified an earlier read, which a changing device need
    /// not repeat.
    pub fn read_verified(&mut self, output: &mut [u8]) -> Result<BinaryInfo, Error> {
        let bytes = output.get_mut(..self.info.bytes).ok_or(Error::Invalid)?;
        if self.read_at(0, bytes)? != bytes.len() || checksum(bytes) != self.info.checksum {
            return Err(Error::Invalid);
        }
        Ok(self.info)
    }

    /// Copy the selected extent into the destination without verification.
    /// A device failure can occur after a prefix was copied.
    pub fn read_at(&mut self, offset: u64, output: &mut [u8]) -> Result<usize, BlockError> {
        let offset = offset.min(self.info.bytes as u64) as usize;
        let length = output.len().min(self.info.bytes - offset);
        let mut copied = 0;
        while copied < length {
            let position = offset + copied;
            let within = position % SECTOR_BYTES;
            let count = (SECTOR_BYTES - within).min(length - copied);
            let sector = self
                .disk
                .read(u64::from(self.start + (position / SECTOR_BYTES) as u32))?;
            output[copied..copied + count].copy_from_slice(&sector[within..within + count]);
            copied += count;
        }
        Ok(length)
    }
}

#[derive(Clone, Copy)]
struct Snapshot {
    generation: u64,
    info: BinaryInfo,
}

enum Location {
    Existing(usize, [Option<Snapshot>; 2]),
    Vacant(usize),
    Full,
}

impl<D: BlockDevice> Volume<D> {
    /// Enumerate one occupied legacy slot without changing the disk.
    pub fn binary_name<'a>(
        &mut self,
        slot: usize,
        output: &'a mut [u8; MAX_NAME],
    ) -> Result<Option<&'a str>, Error> {
        if slot >= MAX_BINARY_FILES {
            return Err(Error::Invalid);
        }
        let sectors = [
            self.disk.read(u64::from(header_sector(slot, 0)))?,
            self.disk.read(u64::from(header_sector(slot, 1)))?,
        ];
        let headers = sectors.each_ref().map(Header::decode);
        if let [Some(first), Some(second)] = &headers
            && first.name != second.name
        {
            return Err(Error::Invalid);
        }
        let Some(header) = headers.iter().flatten().next() else {
            return if sectors == [[0; SECTOR_BYTES]; 2] {
                Ok(None)
            } else {
                Err(Error::Invalid)
            };
        };
        let output = &mut output[..header.name.len()];
        output.copy_from_slice(header.name.as_bytes());
        Ok(Some(
            core::str::from_utf8(output).expect("validated binary name"),
        ))
    }

    pub fn open_binary(&mut self, name: &str) -> Result<BinaryFile<'_, D>, Error> {
        let Location::Existing(slot, snapshots) = self.find_binary(name)? else {
            return Err(Error::File(FileError::Missing));
        };
        let (bank, header) = self.valid_binary(slot, snapshots)?;
        Ok(BinaryFile {
            disk: &mut self.disk,
            start: payload_sector(slot, bank),
            info: header.info,
        })
    }

    pub fn store_binary(&mut self, name: &str, bytes: &[u8]) -> Result<BinaryInfo, Error> {
        if !(1..=MAX_BINARY_BYTES).contains(&bytes.len()) {
            return Err(Error::File(FileError::TooLong));
        }
        if self.package_source_in_use(name)? {
            return Err(Error::BinaryInUse);
        }
        let info = BinaryInfo {
            bytes: bytes.len(),
            checksum: checksum(bytes),
        };
        let (slot, bank, generation) = match self.find_binary(name)? {
            Location::Existing(slot, snapshots) => {
                let (bank, current) = self.valid_binary(slot, snapshots)?;
                (slot, 1 - bank, next_generation(current.generation)?)
            }
            Location::Vacant(slot) => (slot, 0, 1),
            Location::Full => return Err(Error::File(FileError::Full)),
        };
        let start = payload_sector(slot, bank);
        let header_sector = header_sector(slot, bank);
        // Invalidate the alternate record before reusing its extent.
        self.disk
            .write(u64::from(header_sector), &[0; SECTOR_BYTES])?;
        for (index, chunk) in bytes.chunks(SECTOR_BYTES).enumerate() {
            let mut sector = [0; SECTOR_BYTES];
            sector[..chunk.len()].copy_from_slice(chunk);
            self.disk.write(u64::from(start + index as u32), &sector)?;
        }
        self.disk.write(
            u64::from(header_sector),
            &Header {
                generation,
                name,
                info,
            }
            .encode(),
        )?;
        Ok(info)
    }

    pub(super) fn vacant_binary_slots(&mut self) -> Result<usize, Error> {
        let mut count = 0;
        for slot in 0..MAX_BINARY_FILES {
            let first = self.disk.read(u64::from(header_sector(slot, 0)))?;
            let second = self.disk.read(u64::from(header_sector(slot, 1)))?;
            count += usize::from(first == [0; SECTOR_BYTES] && second == [0; SECTOR_BYTES]);
        }
        Ok(count)
    }

    fn find_binary(&mut self, name: &str) -> Result<Location, Error> {
        if !valid_name(name) {
            return Err(Error::File(FileError::InvalidName));
        }
        let mut vacant = None;
        let mut found = None;
        for slot in 0..MAX_BINARY_FILES {
            let sectors = [
                self.disk.read(u64::from(header_sector(slot, 0)))?,
                self.disk.read(u64::from(header_sector(slot, 1)))?,
            ];
            let headers = sectors.each_ref().map(Header::decode);
            if let [Some(first), Some(second)] = &headers
                && first.name != second.name
            {
                return Err(Error::Invalid);
            }
            if headers.iter().flatten().any(|header| header.name == name) {
                let snapshots = headers.map(|header| {
                    header.map(|header| Snapshot {
                        generation: header.generation,
                        info: header.info,
                    })
                });
                if found.replace((slot, snapshots)).is_some() {
                    return Err(Error::Invalid);
                }
            } else if vacant.is_none() && sectors == [[0; SECTOR_BYTES]; 2] {
                vacant = Some(slot);
            }
        }
        Ok(match (found, vacant) {
            (Some((slot, snapshots)), _) => Location::Existing(slot, snapshots),
            (None, Some(slot)) => Location::Vacant(slot),
            (None, None) => Location::Full,
        })
    }

    fn valid_binary(
        &mut self,
        slot: usize,
        [first, second]: [Option<Snapshot>; 2],
    ) -> Result<(usize, Snapshot), Error> {
        let mut headers = [(0, first), (1, second)];
        if headers[1].1.as_ref().map(|header| header.generation)
            >= headers[0].1.as_ref().map(|header| header.generation)
        {
            headers.swap(0, 1);
        }
        for (bank, header) in headers {
            if let Some(header) = header
                && self.verify_binary_payload(payload_sector(slot, bank), header.info)?
            {
                return Ok((bank, header));
            }
        }
        Err(Error::Invalid)
    }

    fn verify_binary_payload(&mut self, start: u32, info: BinaryInfo) -> Result<bool, Error> {
        let mut remaining = info.bytes;
        let mut digest = checksum(&[]);
        for index in 0..remaining.div_ceil(SECTOR_BYTES) {
            let sector = self.disk.read(u64::from(start + index as u32))?;
            let used = remaining.min(SECTOR_BYTES);
            digest = checksum_extend(digest, &sector[..used]);
            remaining -= used;
        }
        Ok(digest == info.checksum)
    }
}

fn header_sector(slot: usize, bank: usize) -> u32 {
    HEADER_START + (2 * slot + bank) as u32
}

fn payload_sector(slot: usize, bank: usize) -> u32 {
    DATA_START + (2 * slot + bank) as u32 * BANK_SECTORS
}
