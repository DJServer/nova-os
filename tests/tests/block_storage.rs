use nova_abi::storage::{
    CATALOG_SECTORS, SECTOR_BYTES, Sector,
    block::{BlockDevice, Error as BlockError},
    files::{DIRECTORY_SECTORS, DIRECTORY_SLOT_SECTORS, Directory, FileError, MAX_SAVED_FILE_TEXT},
    header,
    listing::{Listing, MAX_LIST_BYTES},
    volume::{Error, Volume},
};

struct Disk {
    sectors: [Sector; (CATALOG_SECTORS[1] + 13) as usize],
    fail_read: Option<u64>,
    writes_before_failure: Option<usize>,
}

impl Disk {
    fn new() -> Self {
        let mut sectors = [[0; SECTOR_BYTES]; (CATALOG_SECTORS[1] + 13) as usize];
        sectors[0] = header();
        Self {
            sectors,
            fail_read: None,
            writes_before_failure: None,
        }
    }
}

impl BlockDevice for &mut Disk {
    fn read(&mut self, sector: u64) -> Result<Sector, BlockError> {
        if self.fail_read == Some(sector) {
            return Err(BlockError::Timeout);
        }
        Ok(self.sectors[sector as usize])
    }

    fn write(&mut self, sector: u64, data: &Sector) -> Result<(), BlockError> {
        if let Some(remaining) = &mut self.writes_before_failure {
            if *remaining == 0 {
                return Err(BlockError::Device);
            }
            *remaining -= 1;
        }
        self.sectors[sector as usize] = *data;
        Ok(())
    }
}

#[test]
fn read_failure_cannot_start_a_directory_write() {
    let mut disk = Disk::new();
    let before = disk.sectors;
    disk.fail_read = Some(u64::from(DIRECTORY_SECTORS[1][DIRECTORY_SLOT_SECTORS - 1]));
    let mut volume = Volume::open(&mut disk).unwrap();
    assert_eq!(
        volume.update_directory(|_| panic!("a failed read must skip the mutation")),
        Err(Error::Block(BlockError::Timeout))
    );
    assert_eq!(disk.sectors, before);
}

#[test]
fn every_interrupted_directory_write_preserves_the_current_file() {
    for successful_writes in 0..=DIRECTORY_SLOT_SECTORS {
        let mut disk = Disk::new();
        Volume::open(&mut disk)
            .unwrap()
            .update_directory(|directory| directory.write("demo.txt", b"older"))
            .unwrap();
        disk.writes_before_failure = Some(successful_writes);
        assert_eq!(
            Volume::open(&mut disk)
                .unwrap()
                .update_directory(|directory| directory.write("demo.txt", &[b'n'; 1200])),
            Err(Error::Block(BlockError::Device))
        );
        let directory = Volume::open(&mut disk).unwrap().read_directory().unwrap();
        assert_eq!(directory.find("demo.txt").unwrap().text(), b"older");

        disk.writes_before_failure = None;
        let mut volume = Volume::open(&mut disk).unwrap();
        volume
            .update_directory(|directory| directory.write("demo.txt", b"retry"))
            .unwrap();
        let directory = volume.read_directory().unwrap();
        assert_eq!(directory.find("demo.txt").unwrap().text(), b"retry");
    }
}

#[test]
fn migrates_fs3_and_preserves_it_if_the_new_payload_is_damaged() {
    let mut disk = Disk::new();
    let mut legacy = Directory::new();
    legacy.write("legacy.txt", b"from FS3").unwrap();
    for (sector, bytes) in DIRECTORY_SECTORS[0]
        .into_iter()
        .zip(legacy.encode(7).unwrap())
    {
        disk.sectors[sector as usize] = bytes;
    }

    let mut volume = Volume::open(&mut disk).unwrap();
    assert_eq!(
        volume
            .read_directory()
            .unwrap()
            .find("legacy.txt")
            .unwrap()
            .text(),
        b"from FS3"
    );
    let full_file = [b'A'; MAX_SAVED_FILE_TEXT];
    volume
        .update_directory(|directory| directory.write("large.txt", &full_file))
        .unwrap();
    assert_eq!(
        volume
            .read_directory()
            .unwrap()
            .find("large.txt")
            .unwrap()
            .text(),
        full_file
    );
    disk.sectors[(CATALOG_SECTORS[0] + 8) as usize][0] ^= 1;
    let recovered = Volume::open(&mut disk).unwrap().read_directory().unwrap();
    assert!(recovered.find("large.txt").is_none());
    assert_eq!(recovered.find("legacy.txt").unwrap().text(), b"from FS3");
}

#[test]
fn full_size_files_are_listed_and_cannot_grow_past_the_limit() {
    let mut disk = Disk::new();
    let mut volume = Volume::open(&mut disk).unwrap();
    let full_file = [b'X'; MAX_SAVED_FILE_TEXT];
    volume
        .update_directory(|directory| directory.write("max.txt", &full_file))
        .unwrap();
    assert_eq!(
        volume.update_directory(|directory| directory.write_at(
            "max.txt",
            MAX_SAVED_FILE_TEXT as u64,
            b"+"
        )),
        Err(Error::File(FileError::TooLong))
    );
    let directory = volume.read_directory().unwrap();
    let listing = Listing::from_directory(&directory);
    let mut bytes = [0; MAX_LIST_BYTES];
    let length = listing.as_bytes().len();
    bytes[..length].copy_from_slice(listing.as_bytes());
    let decoded = Listing::decode(bytes, length).unwrap();
    assert_eq!(decoded.entries().next().unwrap().size, MAX_SAVED_FILE_TEXT);
    assert_eq!(directory.find("max.txt").unwrap().text(), full_file);
}

#[test]
fn stale_fs3_directory_is_not_revived_after_later_fs4_generations() {
    let mut disk = Disk::new();
    let mut legacy = Directory::new();
    legacy.write("legacy.txt", b"from FS3").unwrap();
    for (sector, bytes) in DIRECTORY_SECTORS[0]
        .into_iter()
        .zip(legacy.encode(7).unwrap())
    {
        disk.sectors[sector as usize] = bytes;
    }
    let mut volume = Volume::open(&mut disk).unwrap();
    for text in [&b"first"[..], b"second"] {
        volume
            .update_directory(|directory| directory.write("legacy.txt", text))
            .unwrap();
    }

    // Both FS4 generations are damaged; FS3 is two generations behind.
    for catalog in CATALOG_SECTORS {
        disk.sectors[(catalog + 1) as usize][0] ^= 1;
    }
    assert!(matches!(
        Volume::open(&mut disk).unwrap().read_directory(),
        Err(Error::Invalid)
    ));
}
