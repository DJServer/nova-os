use nova_abi::storage::{DISK_BYTES, SECTOR_BYTES, Sector};

pub fn sectors() -> Vec<Sector> {
    let mut sectors = vec![[0; SECTOR_BYTES]; DISK_BYTES as usize / SECTOR_BYTES];
    for extent in include_str!("milestone-066.sectors")
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let fields: Vec<_> = extent.split_ascii_whitespace().collect();
        let [sector, offset, hex] = fields.as_slice() else {
            panic!("expected sector, offset and hex bytes");
        };
        let sector: usize = sector.parse().unwrap();
        let offset: usize = offset.parse().unwrap();
        assert_eq!(hex.len() % 2, 0);
        for index in 0..hex.len() / 2 {
            sectors[sector][offset + index] =
                u8::from_str_radix(&hex[2 * index..2 * index + 2], 16).unwrap();
        }
    }
    sectors
}
