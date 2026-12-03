use nova_abi::storage::{
    SECTOR_BYTES, Sector,
    block::{BlockDevice, Error as BlockError},
    files::{DIRECTORY_SECTORS, DIRECTORY_SLOT_SECTORS},
    header,
    volume::{Error, Volume},
};

struct Disk {
    sectors: [Sector; 13],
    fail_read: Option<u32>,
    writes_before_failure: Option<usize>,
}

impl Disk {
    fn new() -> Self {
        let mut sectors = [[0; SECTOR_BYTES]; 13];
        sectors[0] = header();
        Self {
            sectors,
            fail_read: None,
            writes_before_failure: None,
        }
    }
}

impl BlockDevice for &mut Disk {
    fn read(&mut self, sector: u32) -> Result<Sector, BlockError> {
        if self.fail_read == Some(sector) {
            return Err(BlockError::Timeout);
        }
        Ok(self.sectors[sector as usize])
    }

    fn write(&mut self, sector: u32, data: &Sector) -> Result<(), BlockError> {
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
    disk.fail_read = Some(DIRECTORY_SECTORS[1][DIRECTORY_SLOT_SECTORS - 1]);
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
                .update_directory(|directory| directory.write("demo.txt", b"newer")),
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
