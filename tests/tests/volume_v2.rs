//! Volume format version 2 (ADR 0126).

use std::collections::{BTreeMap, HashMap, HashSet};

use nova_abi::storage::{
    SECTOR_BYTES, Sector,
    block::{BlockDevice, Error as BlockError},
    data,
    v2::{
        BLOCK_BYTES, Block, Buffers, CHUNK_BYTES, Error, Kind, MAX_WRITE, MigrateError, Quota,
        SYSTEM_OWNER, Sectors, Store, Use, Volume, migrate,
    },
};

/// Run `body` on a thread with room for volumes, which keep their buffers
/// inline.
fn big_stack(body: fn()) {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(body)
        .unwrap()
        .join()
        .unwrap();
}

/// A store in memory that can fail at a chosen write, tearing it: only the
/// first `torn` sectors of the failing block reach the medium.
#[derive(Clone)]
struct Memory {
    blocks: Vec<Block>,
    writes: u64,
    fail_at: Option<u64>,
    torn: usize,
}

impl Memory {
    fn new(blocks: usize) -> Self {
        Self {
            blocks: vec![[0; BLOCK_BYTES]; blocks],
            writes: 0,
            fail_at: None,
            torn: 0,
        }
    }
}

impl Store for &mut Memory {
    fn blocks(&self) -> u64 {
        self.blocks.len() as u64
    }

    fn read(&mut self, block: u64, output: &mut Block) -> Result<(), BlockError> {
        *output = *self.blocks.get(block as usize).ok_or(BlockError::Device)?;
        Ok(())
    }

    fn write(&mut self, block: u64, input: &Block) -> Result<(), BlockError> {
        let target = self
            .blocks
            .get_mut(block as usize)
            .ok_or(BlockError::Device)?;
        if self.fail_at.is_some_and(|fail| self.writes >= fail) {
            if self.fail_at == Some(self.writes) {
                let torn = self.torn * SECTOR_BYTES;
                target[..torn].copy_from_slice(&input[..torn]);
            }
            self.writes += 1;
            return Err(BlockError::Device);
        }
        *target = *input;
        self.writes += 1;
        Ok(())
    }
}

/// A sparse store: blocks never written read as zeros.
struct Sparse {
    blocks: u64,
    written: HashMap<u64, Box<Block>>,
}

impl Store for &mut Sparse {
    fn blocks(&self) -> u64 {
        self.blocks
    }

    fn read(&mut self, block: u64, output: &mut Block) -> Result<(), BlockError> {
        if block >= self.blocks {
            return Err(BlockError::Device);
        }
        *output = self
            .written
            .get(&block)
            .map_or([0; BLOCK_BYTES], |block| **block);
        Ok(())
    }

    fn write(&mut self, block: u64, input: &Block) -> Result<(), BlockError> {
        if block >= self.blocks {
            return Err(BlockError::Device);
        }
        if *input == [0; BLOCK_BYTES] {
            self.written.remove(&block);
        } else {
            self.written.insert(block, Box::new(*input));
        }
        Ok(())
    }
}

/// Check the volume and that no block is referenced twice and every
/// referenced block is marked used.
fn check<S: Store>(volume: &mut Volume<S>) -> nova_abi::storage::v2::Stats {
    let mut seen = HashSet::new();
    let mut duplicate = None;
    let stats = volume
        .check(|block, _| {
            if !seen.insert(block) {
                duplicate = Some(block);
            }
        })
        .expect("the volume checks");
    assert_eq!(duplicate, None, "a block is referenced twice");
    for &block in &seen {
        assert!(
            volume.is_used(block).unwrap(),
            "block {block} is not marked"
        );
    }
    stats
}

/// Every path below the root with its kind and contents.
fn tree<S: Store>(volume: &mut Volume<S>) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![(0_u64, String::new())];
    while let Some((directory, prefix)) = pending.pop() {
        let mut cursor = None;
        let mut name = [0; 64];
        while let Some((next, child, length)) = volume.next(directory, cursor, &mut name).unwrap() {
            cursor = Some(next);
            let path = format!("{prefix}/{}", std::str::from_utf8(&name[..length]).unwrap());
            let node = volume.node(child).unwrap();
            match node.kind {
                Kind::Directory => {
                    found.insert(path.clone(), None);
                    pending.push((child, path));
                }
                Kind::File => {
                    let mut bytes = vec![0; node.len as usize];
                    assert_eq!(volume.read_at(child, 0, &mut bytes).unwrap(), bytes.len());
                    found.insert(path, Some(bytes));
                }
            }
        }
    }
    found
}

fn pattern(seed: u64, length: usize) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

#[test]
fn files_and_directories_round_trip() {
    big_stack(files_and_directories_round_trip_body);
}

fn files_and_directories_round_trip_body() {
    let mut buffers = Box::new(Buffers::new());
    let mut memory = Memory::new(2048);
    let mut volume = Volume::format(&mut memory, &mut buffers).unwrap();
    assert_eq!(volume.generation(), 1);
    let docs = volume
        .create(0, "docs", Kind::Directory, SYSTEM_OWNER)
        .unwrap();
    let file = volume.create(docs, "a.txt", Kind::File, 7).unwrap();
    assert_eq!(
        volume.create(docs, "a.txt", Kind::File, 7),
        Err(Error::Exists)
    );
    assert_eq!(
        volume.create(0, "bad/name", Kind::File, 7),
        Err(Error::InvalidName)
    );
    assert_eq!(
        volume.create(file, "x", Kind::File, 7),
        Err(Error::NotDirectory)
    );
    // Writes extend without gaps, across chunk boundaries, and overwrite.
    let first = pattern(1, 100_000);
    let mut written = 0;
    while written < first.len() {
        let piece = (first.len() - written).min(MAX_WRITE);
        assert_eq!(
            volume.write_at(file, written as u64, &first[written..written + piece]),
            Ok(piece)
        );
        written += piece;
    }
    assert_eq!(
        volume.write_at(file, 100_001, b"x"),
        Err(Error::InvalidOffset)
    );
    assert_eq!(
        volume.write_at(file, 0, &vec![0; MAX_WRITE + 1]),
        Err(Error::TooLong)
    );
    let patch = pattern(2, 9000);
    volume.write_at(file, 60_000, &patch).unwrap();
    let mut expected = first.clone();
    expected[60_000..69_000].copy_from_slice(&patch);
    let mut read = vec![0; 120_000];
    assert_eq!(volume.read_at(file, 0, &mut read), Ok(100_000));
    assert_eq!(&read[..100_000], &expected[..]);
    let mut middle = [0; 10];
    assert_eq!(volume.read_at(file, 65_530, &mut middle), Ok(10));
    assert_eq!(&middle, &expected[65_530..65_540]);
    let node = volume.lookup(["docs", "a.txt"]).unwrap();
    assert_eq!(
        (node.id, node.kind, node.len, node.owner),
        (file, Kind::File, 100_000, 7)
    );
    assert_eq!(node.charged, 25);
    assert_eq!(volume.quota(7).unwrap().used, 25);
    // Rename within and across directories, never below itself.
    let other = volume
        .create(0, "other", Kind::Directory, SYSTEM_OWNER)
        .unwrap();
    volume.rename(file, other, "b.txt").unwrap();
    assert_eq!(volume.lookup(["docs", "a.txt"]), Err(Error::NotFound));
    assert_eq!(volume.lookup(["other", "b.txt"]).unwrap().id, file);
    let inner = volume
        .create(docs, "inner", Kind::Directory, SYSTEM_OWNER)
        .unwrap();
    assert_eq!(volume.rename(docs, inner, "loop"), Err(Error::InvalidName));
    assert_eq!(volume.remove(other), Err(Error::NotEmpty));
    check(&mut volume);
    // Reopen and find the same tree.
    let before = tree(&mut volume);
    volume.into_store();
    let mut volume = Volume::open(&mut memory, &mut buffers).unwrap();
    assert_eq!(tree(&mut volume), before);
    let free = volume.free_blocks();
    volume.remove(file).unwrap();
    assert_eq!(volume.quota(7).unwrap(), Quota::default());
    assert!(volume.free_blocks() >= free + 25);
    volume.remove(other).unwrap();
    volume.set_quota(9, 100, 200).unwrap();
    assert_eq!(
        volume.quota(9).unwrap(),
        Quota {
            guarantee: 100,
            limit: 200,
            ..Quota::default()
        }
    );
    let stats = check(&mut volume);
    assert_eq!((stats.files, stats.directories, stats.orphans), (0, 3, 0));
}

/// A tiny deterministic generator for the model test.
struct Random(u64);

impl Random {
    fn next(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }
}

#[test]
fn random_operations_match_a_model() {
    big_stack(random_operations_match_a_model_body);
}

fn random_operations_match_a_model_body() {
    let mut buffers = Box::new(Buffers::new());
    let mut memory = Memory::new(4096);
    let mut volume = Volume::format(&mut memory, &mut buffers).unwrap();
    let mut random = Random(0x1234_5678_9abc_def1);
    // The model: file name to contents, in one directory and a subdirectory.
    let sub = volume
        .create(0, "sub", Kind::Directory, SYSTEM_OWNER)
        .unwrap();
    let mut model: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut ids: HashMap<String, u64> = HashMap::new();
    for step in 0..1500 {
        let name = format!("f{}", random.next(40));
        let parent = if name.len() % 2 == 0 { 0 } else { sub };
        let path = if parent == 0 {
            format!("/{name}")
        } else {
            format!("/sub/{name}")
        };
        match random.next(4) {
            0 if !model.contains_key(&path) => {
                let id = volume.create(parent, &name, Kind::File, step % 3).unwrap();
                model.insert(path.clone(), Vec::new());
                ids.insert(path, id);
            }
            1 | 2 if model.contains_key(&path) => {
                let contents = model.get_mut(&path).unwrap();
                let offset = random.next(contents.len() as u64 + 1) as usize;
                let length = random.next(20_000) as usize + 1;
                let bytes = pattern(step, length);
                volume.write_at(ids[&path], offset as u64, &bytes).unwrap();
                if contents.len() < offset + length {
                    contents.resize(offset + length, 0);
                }
                contents[offset..offset + length].copy_from_slice(&bytes);
            }
            3 if model.contains_key(&path) => {
                volume.remove(ids[&path]).unwrap();
                model.remove(&path);
                ids.remove(&path);
            }
            _ => {}
        }
        if step % 250 == 0 {
            check(&mut volume);
        }
    }
    let mut expected: BTreeMap<String, Option<Vec<u8>>> = model
        .into_iter()
        .map(|(path, bytes)| (path, Some(bytes)))
        .collect();
    expected.insert("/sub".into(), None);
    assert_eq!(tree(&mut volume), expected);
    check(&mut volume);
    volume.into_store();
    let mut volume = Volume::open(&mut memory, &mut buffers).unwrap();
    assert_eq!(tree(&mut volume), expected);
}

/// The operations of the crash test, each one transaction or a removal.
/// Identities start at one after the root.
fn crash_workload<S: Store>(volume: &mut Volume<S>, step: usize) -> Result<(), Error> {
    match step {
        0 => volume.create(0, "dir", Kind::Directory, 1).map(drop),
        1 => volume.create(1, "a", Kind::File, 1).map(drop),
        2 => volume.write_at(2, 0, &pattern(1, MAX_WRITE)).map(drop),
        3 => volume
            .write_at(2, MAX_WRITE as u64, &pattern(2, 5000))
            .map(drop),
        4 => volume.write_at(2, 1000, &pattern(3, 3000)).map(drop),
        5 => volume.create(0, "b", Kind::File, 2).map(drop),
        6 => volume.write_at(3, 0, &pattern(4, 12_345)).map(drop),
        7 => volume.rename(3, 1, "moved"),
        8 => volume.remove(2),
        9 => volume.remove(3),
        10 => volume.remove(1),
        _ => unreachable!(),
    }
}

const CRASH_STEPS: usize = 11;

fn writes(volume: &Volume<&mut Memory>) -> u64 {
    volume.store_ref().writes
}

#[test]
fn an_interrupted_write_leaves_the_state_before_or_after() {
    big_stack(an_interrupted_write_leaves_the_state_before_or_after_body);
}

fn an_interrupted_write_leaves_the_state_before_or_after_body() {
    let mut buffers = Box::new(Buffers::new());
    // The state after each step, and the writes of the whole workload.
    let mut clean = Memory::new(1024);
    let mut volume = Volume::format(&mut clean, &mut buffers).unwrap();
    let start = writes(&volume);
    let mut states = vec![tree(&mut volume)];
    for step in 0..CRASH_STEPS {
        crash_workload(&mut volume, step).unwrap();
        states.push(tree(&mut volume));
    }
    let total = writes(&volume) - start;
    volume.into_store();
    let mut tried = 0;
    for fail in 0..total {
        for torn in [0, 4] {
            let mut memory = Memory::new(1024);
            Volume::format(&mut memory, &mut buffers)
                .unwrap()
                .into_store();
            memory.fail_at = Some(memory.writes + fail);
            memory.torn = torn;
            let mut failed = None;
            {
                let mut volume = Volume::open(&mut memory, &mut buffers).unwrap();
                for step in 0..CRASH_STEPS {
                    if crash_workload(&mut volume, step).is_err() {
                        failed = Some(step);
                        break;
                    }
                }
            }
            let step = failed.expect("the injected failure stopped the workload");
            memory.fail_at = None;
            let mut volume = Volume::open(&mut memory, &mut buffers).unwrap();
            let state = tree(&mut volume);
            assert!(
                state == states[step] || state == states[step + 1],
                "write {fail} (torn {torn}) in step {step} left another state: {:?}",
                state.keys().collect::<Vec<_>>()
            );
            check(&mut volume);
            // The volume keeps working and finishes an interrupted removal.
            let id = volume.create(0, "after", Kind::File, 3).unwrap();
            volume.write_at(id, 0, b"recovered").unwrap();
            let stats = check(&mut volume);
            assert_eq!(stats.orphans, 0);
            tried += 1;
        }
    }
    assert!(tried >= 200, "only {tried} interruptions were tried");
}

#[test]
fn a_volume_fills_its_device_with_many_files_and_empties_again() {
    big_stack(a_volume_fills_its_device_with_many_files_and_empties_again_body);
}

fn a_volume_fills_its_device_with_many_files_and_empties_again_body() {
    let mut buffers = Box::new(Buffers::new());
    let mut memory = Memory::new(8192);
    let mut volume = Volume::format(&mut memory, &mut buffers).unwrap();
    let empty_free = volume.free_blocks();
    let mut files = Vec::new();
    let mut directory = 0;
    'fill: for group in 0.. {
        directory = match volume.create(0, &format!("d{group}"), Kind::Directory, 1) {
            Ok(id) => id,
            Err(Error::Full) => break,
            Err(other) => panic!("{other:?}"),
        };
        for index in 0..200 {
            let id = match volume.create(directory, &format!("f{index}"), Kind::File, 1) {
                Ok(id) => id,
                Err(Error::Full) => break 'fill,
                Err(other) => panic!("{other:?}"),
            };
            let bytes = pattern(id, 3000);
            match volume.write_at(id, 0, &bytes) {
                Ok(_) => files.push((id, bytes)),
                Err(Error::Full) => {
                    files.push((id, Vec::new()));
                    break 'fill;
                }
                Err(other) => panic!("{other:?}"),
            }
        }
    }
    let _ = directory;
    // Only the reserve for removals remains.
    assert!(volume.free_blocks() <= 2 * nova_abi::storage::v2::RESERVED_BLOCKS);
    assert!(files.len() > 6000, "only {} files fit", files.len());
    let stats = check(&mut volume);
    assert_eq!(stats.files as usize, files.len());
    for (id, bytes) in &files {
        let mut read = vec![0; bytes.len()];
        assert_eq!(volume.read_at(*id, 0, &mut read).unwrap(), bytes.len());
        assert_eq!(&read, bytes);
    }
    // A full volume still removes everything.
    for (id, _) in &files {
        volume.remove(*id).unwrap();
    }
    let mut name = [0; 64];
    while let Some((_, child, _)) = volume.next(0, None, &mut name).unwrap() {
        volume.remove(child).unwrap();
    }
    assert_eq!(volume.free_blocks(), empty_free);
    assert_eq!(volume.quota(1).unwrap(), Quota::default());
    let stats = check(&mut volume);
    assert_eq!((stats.files, stats.directories), (0, 1));
}

#[test]
fn a_64_tib_volume_uses_its_last_blocks() {
    big_stack(a_64_tib_volume_uses_its_last_blocks_body);
}

fn a_64_tib_volume_uses_its_last_blocks_body() {
    let mut buffers = Box::new(Buffers::new());
    // 64 TiB of 4 KiB blocks, the ceiling of ADR 0098.
    let mut sparse = Sparse {
        blocks: 1 << 34,
        written: HashMap::new(),
    };
    let mut volume = Volume::format(&mut sparse, &mut buffers).unwrap();
    let file = volume.create(0, "far", Kind::File, 5).unwrap();
    // The last data blocks of the volume.
    volume.set_allocation_hint((1 << 34) - 1000);
    let bytes = pattern(9, 3 * CHUNK_BYTES as usize / 2);
    volume.write_at(file, 0, &bytes[..MAX_WRITE]).unwrap();
    volume
        .write_at(file, MAX_WRITE as u64, &bytes[MAX_WRITE..])
        .unwrap();
    let mut data = Vec::new();
    volume
        .check(|block, kind| {
            if kind == Use::Data {
                data.push(block);
            }
        })
        .unwrap();
    assert_eq!(data.len(), 24);
    assert!(data.iter().all(|&block| block >= (1 << 34) - 32_640));
    volume.into_store();
    let mut volume = Volume::open(&mut sparse, &mut buffers).unwrap();
    let mut read = vec![0; bytes.len()];
    assert_eq!(volume.read_at(file, 0, &mut read).unwrap(), bytes.len());
    assert_eq!(read, bytes);
}

#[test]
fn a_large_removal_takes_several_transactions_and_survives_an_interruption() {
    big_stack(a_large_removal_takes_several_transactions_and_survives_an_interruption_body);
}

fn a_large_removal_takes_several_transactions_and_survives_an_interruption_body() {
    let mut buffers = Box::new(Buffers::new());
    let mut sparse = Sparse {
        blocks: 48 * 32_640 + 100_000,
        written: HashMap::new(),
    };
    let mut volume = Volume::format(&mut sparse, &mut buffers).unwrap();
    let file = volume.create(0, "spread", Kind::File, 4).unwrap();
    // Each chunk in a bitmap block of its own.
    let data_start = volume_data_start(&mut volume);
    for chunk in 0..40_u64 {
        volume.set_allocation_hint(data_start + chunk * 32_640);
        volume
            .write_at(file, chunk * CHUNK_BYTES, &pattern(chunk, MAX_WRITE))
            .unwrap();
    }
    assert_eq!(volume.quota(4).unwrap().used, 640);
    let before = volume.generation();
    volume.remove(file).unwrap();
    // The name went in one transaction and the data in at least two more.
    assert!(volume.generation() >= before + 3);
    assert_eq!(volume.quota(4).unwrap(), Quota::default());
    let stats = check(&mut volume);
    assert_eq!((stats.files, stats.orphans), (0, 0));
}

fn volume_data_start<S: Store>(volume: &mut Volume<S>) -> u64 {
    // The first data block follows the regions; the root leaf is there.
    let mut first = u64::MAX;
    volume.check(|block, _| first = first.min(block)).unwrap();
    first
}

#[test]
fn an_orphan_left_by_an_interruption_is_reaped() {
    big_stack(an_orphan_left_by_an_interruption_is_reaped_body);
}

fn an_orphan_left_by_an_interruption_is_reaped_body() {
    let mut buffers = Box::new(Buffers::new());
    let mut memory = Memory::new(1024);
    let mut volume = Volume::format(&mut memory, &mut buffers).unwrap();
    let file = volume.create(0, "big", Kind::File, 6).unwrap();
    volume.write_at(file, 0, &pattern(1, MAX_WRITE)).unwrap();
    volume.into_store();
    // Fail each write of the removal in turn until one leaves the name
    // gone and the data not yet freed.
    let mut found = false;
    for fail in 0..200 {
        let mut copy = memory.clone();
        copy.fail_at = Some(copy.writes + fail);
        if Volume::open(&mut copy, &mut buffers)
            .unwrap()
            .remove(file)
            .is_ok()
        {
            break;
        }
        copy.fail_at = None;
        let mut volume = Volume::open(&mut copy, &mut buffers).unwrap();
        if volume.lookup(["big"]) == Err(Error::NotFound) && check(&mut volume).orphans == 1 {
            assert_eq!(volume.quota(6).unwrap().used, 16);
            volume.create(0, "next", Kind::File, 6).unwrap();
            assert_eq!(check(&mut volume).orphans, 0);
            // Only the new file is left, as one record.
            assert_eq!(
                volume.quota(6).unwrap(),
                Quota {
                    records: 1,
                    ..Quota::default()
                }
            );
            found = true;
            break;
        }
    }
    assert!(found, "no interruption left an orphan");
}

/// A version-1 disk in memory.
struct Sectors1 {
    sectors: Vec<Sector>,
}

impl BlockDevice for &mut Sectors1 {
    fn read(&mut self, sector: u64) -> Result<Sector, BlockError> {
        self.sectors
            .get(sector as usize)
            .copied()
            .ok_or(BlockError::Device)
    }

    fn write(&mut self, sector: u64, input: &Sector) -> Result<(), BlockError> {
        *self
            .sectors
            .get_mut(sector as usize)
            .ok_or(BlockError::Device)? = *input;
        Ok(())
    }
}

#[test]
fn a_version_one_volume_migrates() {
    big_stack(a_version_one_volume_migrates_body);
}

fn a_version_one_volume_migrates_body() {
    let mut buffers = Box::new(Buffers::new());
    let mut old = Sectors1 {
        sectors: vec![[0; SECTOR_BYTES]; data::IMAGE_BYTES as usize / SECTOR_BYTES],
    };
    let mut expected = BTreeMap::new();
    {
        let mut from = data::Volume::format(&mut old).unwrap();
        let system = from.create(0, "system", data::Kind::Directory).unwrap();
        let sources = from
            .create(system, "sources", data::Kind::Directory)
            .unwrap();
        let note = from.create(0, "note.txt", data::Kind::File).unwrap();
        from.write_at(note, 0, b"hello").unwrap();
        let package = from.create(sources, "pkg.bin", data::Kind::File).unwrap();
        let bytes = pattern(5, 40_000);
        for (index, piece) in bytes.chunks(4000).enumerate() {
            from.write_at(package, (index * 4000) as u64, piece)
                .unwrap();
        }
        from.create(0, "empty", data::Kind::Directory).unwrap();
        expected.insert("/system".to_string(), None);
        expected.insert("/system/sources".to_string(), None);
        expected.insert("/note.txt".to_string(), Some(b"hello".to_vec()));
        expected.insert("/system/sources/pkg.bin".to_string(), Some(bytes));
        expected.insert("/empty".to_string(), None);
    }
    let mut from = data::Volume::open(&mut old).unwrap();
    let mut memory = Memory::new(2048);
    let mut to = Volume::format(&mut memory, &mut buffers).unwrap();
    assert_eq!(migrate(&mut from, &mut to), Ok(5));
    assert_eq!(tree(&mut to), expected);
    check(&mut to);
    // A second migration into the same volume is refused.
    assert_eq!(
        migrate(&mut from, &mut to),
        Err(MigrateError::Target(Error::Exists))
    );
}

#[test]
fn sector_devices_address_blocks_within_32_bits() {
    big_stack(sector_devices_address_blocks_within_32_bits_body);
}

fn sector_devices_address_blocks_within_32_bits_body() {
    let mut buffers = Box::new(Buffers::new());
    let mut old = Sectors1 {
        sectors: vec![[0; SECTOR_BYTES]; 4096 * 8],
    };
    let mut store = Sectors::new(&mut old, 4096 * 8);
    assert_eq!(store.blocks(), 4096);
    let block = [7; BLOCK_BYTES];
    store.write(4095, &block).unwrap();
    let mut read = [0; BLOCK_BYTES];
    store.read(4095, &mut read).unwrap();
    assert_eq!(read, block);
    assert_eq!(store.read(4096, &mut read), Err(BlockError::Device));
    // Beyond 32-bit sector addresses the adapter fails instead of wrapping.
    assert_eq!(store.read(1 << 29, &mut read), Err(BlockError::Device));
    let mut volume = Volume::format(store, &mut buffers).unwrap();
    volume.create(0, "x", Kind::File, SYSTEM_OWNER).unwrap();
    check(&mut volume);
}

#[test]
fn a_torn_superblock_falls_back_to_the_previous_generation() {
    big_stack(a_torn_superblock_falls_back_to_the_previous_generation_body);
}

fn a_torn_superblock_falls_back_to_the_previous_generation_body() {
    let mut buffers = Box::new(Buffers::new());
    let mut memory = Memory::new(512);
    let mut volume = Volume::format(&mut memory, &mut buffers).unwrap();
    volume.create(0, "kept", Kind::File, SYSTEM_OWNER).unwrap();
    let generation = volume.generation();
    volume.into_store();
    // Damage the newest superblock: the older one is still valid.
    let newest = (1..=2)
        .max_by_key(|&slot| u64::from_le_bytes(memory.blocks[slot][8..16].try_into().unwrap()))
        .unwrap();
    memory.blocks[newest][100] ^= 1;
    let mut volume = Volume::open(&mut memory, &mut buffers).unwrap();
    assert_eq!(volume.generation(), generation - 1);
    assert_eq!(volume.lookup(["kept"]), Err(Error::NotFound));
    check(&mut volume);
    // And an unformatted store is refused.
    let mut blank = Memory::new(512);
    assert!(matches!(
        Volume::open(&mut blank, &mut buffers),
        Err(Error::Unformatted)
    ));
}

#[test]
fn damaged_data_and_nodes_are_refused() {
    big_stack(damaged_data_and_nodes_are_refused_body);
}

fn damaged_data_and_nodes_are_refused_body() {
    let mut buffers = Box::new(Buffers::new());
    let mut memory = Memory::new(512);
    let mut volume = Volume::format(&mut memory, &mut buffers).unwrap();
    let file = volume.create(0, "f", Kind::File, SYSTEM_OWNER).unwrap();
    volume.write_at(file, 0, &pattern(7, 5000)).unwrap();
    let mut blocks = Vec::new();
    volume
        .check(|block, kind| blocks.push((block, kind)))
        .unwrap();
    volume.into_store();
    let data = blocks
        .iter()
        .find(|(_, kind)| *kind == Use::Data)
        .unwrap()
        .0;
    memory.blocks[data as usize][10] ^= 0x40;
    let mut volume = Volume::open(&mut memory, &mut buffers).unwrap();
    let generation = volume.generation();
    let mut read = [0; 100];
    assert_eq!(volume.read_at(file, 0, &mut read), Err(Error::Invalid));
    assert_eq!(volume.check(|_, _| {}), Err(Error::Invalid));
    volume.into_store();
    memory.blocks[data as usize][10] ^= 0x40;
    let node = blocks
        .iter()
        .find(|(_, kind)| *kind == Use::Node)
        .unwrap()
        .0;
    memory.blocks[node as usize][40] ^= 1;
    // The only node is the root: its generation is refused and the older
    // one opens, or nothing does.
    match Volume::open(&mut memory, &mut buffers) {
        Ok(volume) => assert!(volume.generation() < generation),
        Err(error) => assert_eq!(error, Error::Invalid),
    }
}

#[test]
fn paths_stay_within_the_vfs_limit() {
    big_stack(paths_stay_within_the_vfs_limit_body);
}

fn paths_stay_within_the_vfs_limit_body() {
    use nova_abi::storage::v2::MAX_PATH_BYTES;
    let mut buffers = Box::new(Buffers::new());
    let mut memory = Memory::new(1024);
    let mut volume = Volume::format(&mut memory, &mut buffers).unwrap();
    // A chain of directories whose path uses the whole budget.
    let name = "d".repeat(9);
    let mut parent = 0;
    let mut length = 0;
    while length + 1 + name.len() <= MAX_PATH_BYTES {
        parent = volume
            .create(parent, &name, Kind::Directory, SYSTEM_OWNER)
            .unwrap();
        length += 1 + name.len();
    }
    let room = MAX_PATH_BYTES - length;
    assert!(room < 1 + name.len());
    if room >= 2 {
        let fits = "f".repeat(room - 1);
        volume
            .create(parent, &fits, Kind::File, SYSTEM_OWNER)
            .unwrap();
    }
    let long = "g".repeat(room);
    assert_eq!(
        volume.create(parent, &long, Kind::File, SYSTEM_OWNER),
        Err(Error::InvalidName)
    );
    // A directory with a child cannot move where the child's path would be
    // too long, though the directory's own would fit.
    let moved = volume
        .create(0, "m", Kind::Directory, SYSTEM_OWNER)
        .unwrap();
    volume
        .create(moved, &"c".repeat(20), Kind::File, SYSTEM_OWNER)
        .unwrap();
    let shallow = volume
        .lookup(std::iter::repeat_n(name.as_str(), 11))
        .unwrap();
    let shallow_length = 11 * (1 + name.len());
    assert!(shallow_length + 2 <= MAX_PATH_BYTES);
    assert!(shallow_length + 2 + 21 > MAX_PATH_BYTES);
    assert_eq!(
        volume.rename(moved, shallow.id, "m"),
        Err(Error::InvalidName)
    );
    volume.rename(moved, 0, "n").unwrap();
    check(&mut volume);
}

#[test]
fn a_write_and_removals_commit_together() {
    big_stack(a_write_and_removals_commit_together_body);
}

fn a_write_and_removals_commit_together_body() {
    let mut buffers = Box::new(Buffers::new());
    let mut memory = Memory::new(1024);
    let mut volume = Volume::format(&mut memory, &mut buffers).unwrap();
    let registry = volume
        .create(0, "registry", Kind::File, SYSTEM_OWNER)
        .unwrap();
    volume.write_at(registry, 0, &[1; 2048]).unwrap();
    let old = volume.create(0, "old", Kind::File, 3).unwrap();
    volume.write_at(old, 0, &pattern(1, 20_000)).unwrap();
    let empty = volume.create(0, "empty", Kind::File, 3).unwrap();
    assert_eq!(
        volume.write_and_remove(registry, 0, &[2; 100], &[registry]),
        Err(Error::Invalid)
    );
    assert_eq!(
        volume.write_and_remove(registry, 0, &[], &[old]),
        Err(Error::Invalid)
    );
    // Each failing write of the operation leaves all of it or none.
    let writes = volume.store_ref().writes;
    volume.into_store();
    let mut finished = false;
    for fail in 0..100 {
        let mut copy = memory.clone();
        copy.fail_at = Some(writes + fail);
        let mut copy_buffers = Box::new(Buffers::new());
        let result = Volume::open(&mut copy, &mut copy_buffers)
            .unwrap()
            .write_and_remove(registry, 1024, &[2; 100], &[old, empty]);
        copy.fail_at = None;
        let mut reopened = Volume::open(&mut copy, &mut copy_buffers).unwrap();
        let mut bytes = [0; 100];
        reopened.read_at(registry, 1024, &mut bytes).unwrap();
        let written = bytes == [2; 100];
        assert_eq!(reopened.lookup(["old"]).is_err(), written, "write {fail}");
        assert_eq!(reopened.lookup(["empty"]).is_err(), written, "write {fail}");
        check(&mut reopened);
        if result.is_ok() {
            assert!(written);
            assert_eq!(reopened.quota(3).unwrap(), Quota::default());
            finished = true;
            break;
        }
    }
    assert!(finished);
}

#[test]
fn quotas_limit_blocks_and_records() {
    big_stack(quotas_limit_blocks_and_records_body);
}

fn quotas_limit_blocks_and_records_body() {
    let mut buffers = Box::new(Buffers::new());
    let mut memory = Memory::new(1024);
    let mut volume = Volume::format(&mut memory, &mut buffers).unwrap();
    assert_eq!(volume.revision(), nova_abi::storage::v2::REVISION);
    // The root directory is the system's record.
    assert_eq!(volume.quota(SYSTEM_OWNER).unwrap().records, 1);
    assert_eq!(volume.set_quota(5, 20, 10), Err(Error::Invalid));
    volume.set_quota(5, 0, 10).unwrap();
    volume.set_record_limit(5, 3).unwrap();
    let file = volume.create(0, "file", Kind::File, 5).unwrap();
    // Ten blocks fit, the eleventh does not, and the failed write changes
    // nothing.
    let block = [7; BLOCK_BYTES];
    for index in 0..10 {
        volume
            .write_at(file, (index * BLOCK_BYTES) as u64, &block)
            .unwrap();
    }
    let generation = volume.generation();
    assert_eq!(
        volume.write_at(file, (10 * BLOCK_BYTES) as u64, &block),
        Err(Error::OverQuota)
    );
    assert_eq!(volume.generation(), generation);
    assert_eq!(volume.node(file).unwrap().len, (10 * BLOCK_BYTES) as u64);
    // Overwriting holds the charge.
    volume.write_at(file, 0, &[9; 100]).unwrap();
    assert_eq!(volume.quota(5).unwrap().used, 10);
    // Records: the file and two more.
    volume.create(0, "a", Kind::File, 5).unwrap();
    volume.create(0, "b", Kind::Directory, 5).unwrap();
    assert_eq!(volume.create(0, "c", Kind::File, 5), Err(Error::OverQuota));
    assert_eq!(volume.quota(5).unwrap().records, 3);
    // Limits below what the owner holds are refused.
    assert_eq!(volume.set_quota(5, 0, 9), Err(Error::Overcommit));
    assert_eq!(volume.set_record_limit(5, 2), Err(Error::Overcommit));
    // Removal returns blocks and records.
    volume.remove(file).unwrap();
    let quota = volume.quota(5).unwrap();
    assert_eq!((quota.used, quota.records), (0, 2));
    volume.create(0, "c", Kind::File, 5).unwrap();
    check(&mut volume);
}

#[test]
fn a_guarantee_survives_an_owner_that_fills_the_volume() {
    big_stack(a_guarantee_survives_an_owner_that_fills_the_volume_body);
}

fn a_guarantee_survives_an_owner_that_fills_the_volume_body() {
    use nova_abi::storage::v2::{RESERVED_BLOCKS, TREE_RESERVE};
    let mut buffers = Box::new(Buffers::new());
    let mut memory = Memory::new(1024);
    let mut volume = Volume::format(&mut memory, &mut buffers).unwrap();
    const GUARANTEE: u64 = 100;
    volume.set_quota(1, GUARANTEE, 0).unwrap();
    assert_eq!(volume.reserved_blocks(), GUARANTEE + TREE_RESERVE);
    // A guarantee larger than what is left is refused.
    let left = volume.free_blocks() - RESERVED_BLOCKS - volume.reserved_blocks();
    assert_eq!(
        volume.set_quota(3, left - TREE_RESERVE + 1, 0),
        Err(Error::Overcommit)
    );
    let victim = volume.create(0, "victim", Kind::File, 1).unwrap();
    let adversary = volume.create(0, "adversary", Kind::File, 2).unwrap();
    let block = [5; BLOCK_BYTES];
    let mut taken = 0_u64;
    loop {
        match volume.write_at(adversary, taken * BLOCK_BYTES as u64, &block) {
            Ok(_) => taken += 1,
            Err(Error::Full) => break,
            Err(error) => panic!("adversary: {error:?}"),
        }
    }
    assert!(taken > 600, "the adversary took {taken} blocks");
    // Everything the reserve and the guarantee do not keep is gone, but
    // for the few blocks the adversary's last write needed for the tree.
    let free = volume.free_blocks();
    assert!(
        free >= RESERVED_BLOCKS + GUARANTEE + TREE_RESERVE,
        "free {free}"
    );
    assert!(
        free <= RESERVED_BLOCKS + GUARANTEE + TREE_RESERVE + 8,
        "free {free}"
    );
    assert_eq!(volume.set_quota(3, 1, 0), Err(Error::Overcommit));
    // A write that fails at any of its device writes, before or after its
    // charge, leaves the reservations as they were.
    let reserved = volume.reserved_blocks();
    for step in 0..40 {
        let writes = volume.store_ref().writes;
        volume.store_mut().fail_at = Some(writes + step);
        let result = volume.write_at(victim, 0, &[6; MAX_WRITE]);
        volume.store_mut().fail_at = None;
        if result.is_ok() {
            assert!(
                step > 16,
                "a write of sixteen blocks took {step} device writes"
            );
            volume.remove(victim).unwrap();
            break;
        }
        assert_eq!(
            volume.reserved_blocks(),
            reserved,
            "failure at write {step}"
        );
        assert_eq!(volume.quota(1).unwrap().used, 0);
    }
    let victim = volume.create(0, "victim2", Kind::File, 1).unwrap();
    // The victim writes its whole guarantee, sixteen blocks a transaction,
    // which allocates them all before it charges them.
    let chunk = [5; MAX_WRITE];
    let mut written = 0;
    while written < GUARANTEE * BLOCK_BYTES as u64 {
        let length = (GUARANTEE * BLOCK_BYTES as u64 - written).min(MAX_WRITE as u64) as usize;
        volume
            .write_at(victim, written, &chunk[..length])
            .unwrap_or_else(|error| panic!("victim at {written}: {error:?}"));
        written += length as u64;
    }
    assert_eq!(volume.quota(1).unwrap().used, GUARANTEE);
    assert_eq!(volume.reserved_blocks(), TREE_RESERVE);
    check(&mut volume);
    // Removing the adversary's file frees its blocks for both.
    volume.remove(adversary).unwrap();
    assert!(volume.set_quota(3, 100, 0).is_ok());
    check(&mut volume);
}

#[test]
fn accounting_refusal_preserves_disk_state() {
    big_stack(|| {
        let mut buffers = Box::new(Buffers::new());
        let mut disk = Memory::new(2048);
        let mut volume = Volume::format(&mut disk, &mut buffers).unwrap();
        assert_eq!(volume.set_quota(1000, u64::MAX, 0), Err(Error::Overcommit));
        volume.set_quota(1, 100, 0).unwrap();
        volume.set_quota(2, 10, 0).unwrap();
        let snapshot = (
            volume.generation(),
            volume.free_blocks(),
            volume.reserved_blocks(),
            volume.quota(2).unwrap(),
        );
        for value in [
            u64::MAX,
            u64::MAX - 32,
            u64::MAX - 100,
            volume.data_blocks(),
        ] {
            assert_eq!(volume.set_quota(2, value, 0), Err(Error::Overcommit));
        }
        let mut volume = Volume::open(volume.into_store(), &mut buffers).unwrap();
        assert_eq!(
            (
                volume.generation(),
                volume.free_blocks(),
                volume.reserved_blocks(),
                volume.quota(2).unwrap()
            ),
            snapshot
        );
        check(&mut volume);
    });
}

#[test]
fn accounting_disk_updates_match_wide_model() {
    big_stack(|| {
        use nova_abi::storage::v2::{RESERVED_BLOCKS, TREE_RESERVE};
        let mut disk = Memory::new(512);
        let mut buffers = Box::new(Buffers::new());
        let mut volume = Volume::format(&mut disk, &mut buffers).unwrap();
        let mut random = Random(0x7531_ae90_4bca_f112);
        let mut model = [0_u64; 3];
        let reserve = |value: u64| {
            if value == 0 {
                0
            } else {
                u128::from(value) + u128::from(TREE_RESERVE)
            }
        };
        // These records fit in one leaf, so a replacement costs no net blocks.
        let budget = u128::from(volume.free_blocks() - RESERVED_BLOCKS);
        for step in 0..256 {
            let index = random.next(3) as usize;
            let owner = index as u64 + 1;
            let others = model.iter().copied().map(reserve).sum::<u128>() - reserve(model[index]);
            let remaining = (budget - others).saturating_sub(u128::from(TREE_RESERVE)) as u64;
            let value = match step % 7 {
                0 => remaining,
                1 => remaining + 1,
                2 => u64::MAX - random.next(128),
                3 => 0,
                _ => random.next(450),
            };
            let generation = volume.generation();
            let result = volume.set_quota(owner, value, 0);
            if others + reserve(value) <= budget {
                result.unwrap();
                model[index] = value;
            } else {
                assert_eq!(result, Err(Error::Overcommit));
                assert_eq!(volume.generation(), generation);
            }
            assert_eq!(volume.quota(owner).unwrap().guarantee, model[index]);
            assert_eq!(
                u128::from(volume.reserved_blocks()),
                model.iter().copied().map(reserve).sum::<u128>()
            );
        }
        check(&mut volume);
    });
}

#[test]
fn accounting_refuses_sealed_wrapped_quota_without_rewriting_it() {
    big_stack(|| {
        use nova_abi::storage::v2::crc32c;
        let mut buffers = Box::new(Buffers::new());
        let mut disk = Memory::new(512);
        let mut volume = Volume::format(&mut disk, &mut buffers).unwrap();
        volume.set_quota(7, 123, 456).unwrap();
        let generation = volume.generation();
        volume.into_store();
        // Recreate the old release writer's wrapped reservation. Both the
        // superblock and its single leaf have valid checksums.
        let seal = |block: &mut Block| {
            let crc = crc32c(&block[..BLOCK_BYTES - 4]);
            block[BLOCK_BYTES - 4..].copy_from_slice(&crc.to_le_bytes());
        };
        let sb = disk.blocks[1..=2]
            .iter_mut()
            .find(|block| block[8..16] == generation.to_le_bytes())
            .unwrap();
        let root = u64::from_le_bytes(sb[16..24].try_into().unwrap()) as usize;
        sb[336..344].copy_from_slice(&31_u64.to_le_bytes());
        seal(sb);
        let leaf = &mut disk.blocks[root];
        let marker = [123_u64.to_le_bytes(), 456_u64.to_le_bytes()].concat();
        let offset = leaf
            .windows(marker.len())
            .position(|bytes| bytes == marker)
            .unwrap();
        leaf[offset..offset + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        leaf[offset + 8..offset + 16].fill(0);
        seal(leaf);
        let original = disk.blocks.clone();
        let mut volume = Volume::open(&mut disk, &mut buffers).unwrap();
        assert_eq!(volume.generation(), generation);
        assert_eq!(volume.quota(7), Err(Error::Invalid));
        assert_eq!(volume.check(|_, _| {}), Err(Error::Invalid));
        assert_eq!(volume.set_quota(7, 0, 0), Err(Error::Invalid));
        assert_eq!(volume.set_record_limit(7, 1), Err(Error::Invalid));
        assert!(
            disk.blocks == original,
            "an invalid quota caused a disk write"
        );

        // A sealed aggregate larger than the device must not select the
        // older fallback generation, even if the fallback is readable.
        let sb = disk.blocks[1..=2]
            .iter_mut()
            .find(|block| block[8..16] == generation.to_le_bytes())
            .unwrap();
        sb[336..344].copy_from_slice(&u64::MAX.to_le_bytes());
        seal(sb);
        let writes = disk.writes;
        assert!(matches!(
            Volume::open(&mut disk, &mut buffers),
            Err(Error::Invalid)
        ));
        assert_eq!(disk.writes, writes);
    });
}

#[test]
fn manager_short_writes_and_failures() {
    use nova_abi::vfs::write_all;
    let config = b"nova-tenants 1\nowners 1001\n";
    for cut in 0..config.len() {
        let mut staged = Vec::new();
        let result = write_all(
            config,
            |bytes| {
                let n = bytes.len().min(3).min(cut - staged.len());
                staged.extend_from_slice(&bytes[..n]);
                Ok(n)
            },
            "stalled",
        );
        assert_eq!(result, Err("stalled"));
        assert_eq!(staged, &config[..cut]);
    }
    let mut staged = Vec::new();
    write_all(
        config,
        |bytes| {
            staged.push(bytes[0]);
            Ok(1)
        },
        (),
    )
    .unwrap();
    assert_eq!(staged, config);
    assert_eq!(
        write_all(config, |_| Err("device"), "stalled"),
        Err("device")
    );
    assert_eq!(
        write_all(config, |b| Ok(b.len() + 1), "invalid"),
        Err("invalid")
    );
}

#[test]
fn manager_publication_survives_repeated_interruptions() {
    big_stack(|| {
        let mut buffers = Box::new(Buffers::new());
        let mut initial = Memory::new(256);
        let mut v = Volume::format(&mut initial, &mut buffers).unwrap();
        let manager = v.create(0, "manager", Kind::Directory, 0).unwrap();
        let tenants = v.create(0, "tenants", Kind::Directory, 0).unwrap();
        let old = v.create(manager, "tenants.new", Kind::File, 0).unwrap();
        v.write_at(old, 0, b"old").unwrap();
        v.into_store();
        let save = |v: &mut Volume<&mut Memory>| -> Result<(), Error> {
            if v.lookup(["manager", "tenants.conf"]) == Err(Error::NotFound) {
                v.rename(old, manager, "tenants.conf")?;
            }
            for name in ["pending", "tenants.tmp", "tenants.new"] {
                match v.lookup(["manager", name]) {
                    Ok(node) => v.remove(node.id)?,
                    Err(Error::NotFound) => {}
                    Err(e) => return Err(e),
                }
            }
            let stage = v.create(manager, "tenants.tmp", Kind::File, 0)?;
            v.write_at(stage, 0, b"ne")?;
            v.write_at(stage, 2, b"w")?;
            let dir = v.create(manager, "pending", Kind::Directory, 1000)?;
            v.publish(
                &[
                    (old, manager, "tenants.new"),
                    (stage, manager, "tenants.conf"),
                    (dir, tenants, "web"),
                ],
                Some((1000, 8, 16, 4)),
            )
        };
        let mut clean = initial.clone();
        save(&mut Volume::open(&mut clean, &mut buffers).unwrap()).unwrap();
        let total = clean.writes - initial.writes;
        for fail in 0..total {
            for torn in [0, 4] {
                let mut disk = initial.clone();
                for attempt in 0..=2 {
                    disk.fail_at = (attempt < 2).then_some(disk.writes + fail);
                    disk.torn = torn;
                    let result = save(&mut Volume::open(&mut disk, &mut buffers).unwrap());
                    if attempt == 0 {
                        assert!(result.is_err());
                    }
                    disk.fail_at = None;
                    let mut v = Volume::open(&mut disk, &mut buffers).unwrap();
                    let entries = tree(&mut v);
                    let current = entries
                        .get("/manager/tenants.conf")
                        .or_else(|| entries.get("/manager/tenants.new"))
                        .unwrap()
                        .as_deref()
                        .unwrap();
                    let q = v.quota(1000).unwrap();
                    check(&mut v);
                    if current == b"new" {
                        assert_eq!(
                            (q.guarantee, q.limit, q.record_limit, q.records),
                            (8, 16, 4, 1)
                        );
                        assert!(entries.contains_key("/tenants/web"));
                        assert!(!entries.contains_key("/manager/pending"));
                        break;
                    }
                    assert!(result.is_err() && attempt < 2);
                    assert_eq!(current, b"old");
                    assert!(!entries.contains_key("/tenants/web"));
                    assert_eq!(
                        (q.guarantee, q.limit, q.record_limit, v.reserved_blocks()),
                        (0, 0, 0, 0)
                    );
                }
            }
        }
    });
}

#[test]
fn manager_full_media_preserves_configuration() {
    big_stack(|| {
        let mut b = Box::new(Buffers::new());
        let mut disk = Memory::new(256);
        let mut v = Volume::format(&mut disk, &mut b).unwrap();
        let old = v.create(0, "tenants.conf", Kind::File, 0).unwrap();
        v.write_at(old, 0, b"original").unwrap();
        let tmp = v.create(0, "tenants.tmp", Kind::File, 0).unwrap();
        let fill = v.create(0, "fill", Kind::File, 1).unwrap();
        let mut offset = 0;
        loop {
            match v.write_at(fill, offset, &[7; BLOCK_BYTES]) {
                Ok(n) => offset += n as u64,
                Err(Error::Full) => break,
                Err(e) => panic!("{e:?}"),
            }
        }
        assert_eq!(v.write_at(tmp, 0, &[1; BLOCK_BYTES]), Err(Error::Full));
        v.into_store();
        let mut v = Volume::open(&mut disk, &mut b).unwrap();
        assert_eq!(
            tree(&mut v)["/tenants.conf"].as_deref(),
            Some(b"original".as_slice())
        );
        check(&mut v);
    });
}

#[test]
fn cleanup_checks_ownership_and_releases_only_empty_quotas() {
    big_stack(|| {
        let mut b = Box::new(Buffers::new());
        let mut disk = Memory::new(512);
        let mut v = Volume::format(&mut disk, &mut b).unwrap();
        let tenants = v.create(0, "tenants", Kind::Directory, 0).unwrap();
        let root = v.create(tenants, "db", Kind::Directory, 1001).unwrap();
        v.set_quota(1001, 8, 32).unwrap();
        v.set_record_limit(1001, 7).unwrap();
        let foreign = v.create(root, "foreign", Kind::File, 1000).unwrap();
        let old = v.quota(1001).unwrap();
        assert!(v.release_empty_owner(1001).is_err());
        assert!(v.reclaim_tenant("db", 1001, |_| false).is_err());
        assert!(v.reclaim_tenant("db", 1000, |_| false).is_err());
        assert_eq!(v.node(foreign).unwrap().owner, 1000);
        v.rename(foreign, 0, "saved").unwrap();
        assert!(v.reclaim_tenant("db", 1001, |_| true).is_err());
        assert_eq!(v.quota(1001).unwrap(), old);
        let extra = v.create(0, "unrelated", Kind::File, 1001).unwrap();
        assert!(v.reclaim_tenant("db", 1001, |_| false).is_err());
        assert_eq!(v.lookup(["tenants", "db"]).unwrap().id, root);
        v.remove(extra).unwrap();
        assert_eq!(v.reclaim_tenant("db", 1001, |_| false), Ok(0));
        assert_eq!(v.reclaim_tenant("db", 1001, |_| false), Ok(3));
        assert_eq!(v.quota(1001).unwrap(), Quota::default());
        assert_eq!(v.reserved_blocks(), 0);
        v.set_quota(1002, 8, 32).unwrap();
        assert_eq!(v.reserved_blocks(), 40);
        v.release_empty_owner(1002).unwrap();
        v.release_empty_owner(1002).unwrap();
        assert_eq!(v.reserved_blocks(), 0);
        check(&mut v);
    })
}

#[test]
fn cleanup_reopens_each_step_and_survives_torn_root_removal() {
    big_stack(|| {
        let mut b = Box::new(Buffers::new());
        let mut disk = Memory::new(512);
        let mut v = Volume::format(&mut disk, &mut b).unwrap();
        let tenants = v.create(0, "tenants", Kind::Directory, 0).unwrap();
        let mut dir = v.create(tenants, "db", Kind::Directory, 1001).unwrap();
        let mut length = "/data/tenants/db".len();
        while length + 4 <= nova_abi::vfs::MAX_PATH {
            dir = v.create(dir, "d", Kind::Directory, 1001).unwrap();
            length += 2;
        }
        let file = v.create(dir, "x", Kind::File, 1001).unwrap();
        assert_eq!(length + 2, nova_abi::vfs::MAX_PATH);
        for i in 0..3 {
            v.write_at(file, i * CHUNK_BYTES, &[1; MAX_WRITE]).unwrap();
        }
        v.set_quota(1001, 64, 128).unwrap();
        v.set_record_limit(1001, 100).unwrap();
        v.into_store();
        for step in 0..100 {
            let mut v = Volume::open(&mut disk, &mut b).unwrap();
            let q = v.quota(1001).unwrap();
            if q.records == 1 {
                break;
            }
            let result = v.reclaim_tenant("db", 1001, |_| false).unwrap();
            let after = v.quota(1001).unwrap();
            if step < 3 {
                assert_eq!(result, 2);
                assert_eq!(q.used - after.used, CHUNK_BYTES / BLOCK_BYTES as u64);
            } else {
                assert_eq!(result, 1);
                assert_eq!(after.records + 1, q.records);
            }
            check(&mut v);
        }
        let mut clean = disk.clone();
        let mut v = Volume::open(&mut clean, &mut b).unwrap();
        assert_eq!(v.reclaim_tenant("db", 1001, |_| false), Ok(0));
        v.into_store();
        for fail in disk.writes..clean.writes {
            let mut copy = disk.clone();
            copy.fail_at = Some(fail);
            copy.torn = 4;
            let mut v = Volume::open(&mut copy, &mut b).unwrap();
            assert!(v.reclaim_tenant("db", 1001, |_| false).is_err());
            v.into_store();
            copy.fail_at = None;
            let mut v = Volume::open(&mut copy, &mut b).unwrap();
            let q = v.quota(1001).unwrap();
            if v.lookup(["tenants", "db"]).is_ok() {
                assert_eq!(
                    (q.records, q.guarantee, q.limit, q.record_limit),
                    (1, 64, 128, 100)
                );
            } else {
                assert_eq!(q, Quota::default());
            }
            assert_eq!(
                v.reclaim_tenant("db", 1001, |_| false),
                Ok(if q.records == 0 { 3 } else { 0 })
            );
            assert_eq!(v.reserved_blocks(), 0);
            check(&mut v);
        }
    })
}
