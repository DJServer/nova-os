use nova_abi::{
    package::{self, DEPENDENCY_BYTES, MAX_PACKAGE_SIZE, Package, Version},
    ramfs::{MAX_NAME, valid_name},
    storage::{binary::MAX_BINARY_FILES, installed::RepositoryPackage},
    user::{
        MAX_STAGE_CHUNK, STAGE_APPLY, STAGE_BEGIN, STAGE_COMMIT, STAGE_QUERY, STAGE_QUEUE,
        STAGE_REQUIREMENTS_BYTES, STAGE_WRITE, TASK_BAD_ARGUMENT, TASK_BUSY, TASK_DENIED,
        TASK_DIRECTORY_FULL, TASK_INVALID_EXECUTABLE, TASK_INVALID_FILE_NAME,
        TASK_INVALID_OPERATION, UserRange,
    },
};

use super::{with_runtime, with_runtime_mut, with_user_memory};

pub(super) struct Staging {
    owner: Option<usize>,
    incoming: Option<Stage>,
    queued: [Option<Stage>; MAX_BINARY_FILES],
    count: usize,
}

struct Stage {
    length: usize,
    written: usize,
    destination: [u8; MAX_NAME],
    destination_length: usize,
    name: [u8; package::MAX_NAME],
    name_length: usize,
    version: Version,
}

// The BSP owns this buffer. While a task owns a transaction, each queued
// package occupies one slot and incoming chunks can only touch the next slot.
static mut PAYLOADS: [[u8; MAX_PACKAGE_SIZE]; MAX_BINARY_FILES] =
    [[0; MAX_PACKAGE_SIZE]; MAX_BINARY_FILES];

impl Staging {
    pub(super) const fn new() -> Self {
        Self {
            owner: None,
            incoming: None,
            queued: [const { None }; MAX_BINARY_FILES],
            count: 0,
        }
    }

    pub(super) fn retire(&mut self, slot: usize) {
        if self.owner == Some(slot) {
            *self = Self::new();
        }
    }

    fn check_owner(&self, slot: usize) -> Result<(), u64> {
        (self.owner == Some(slot)).then_some(()).ok_or(TASK_DENIED)
    }

    fn begin(&mut self, slot: usize, stage: Stage) -> Result<u64, u64> {
        if self.owner.is_some_and(|owner| owner != slot) || self.incoming.is_some() {
            return Err(TASK_BUSY);
        }
        if self.count == MAX_BINARY_FILES {
            return Err(TASK_DIRECTORY_FULL);
        }
        self.owner = Some(slot);
        self.incoming = Some(stage);
        Ok(0)
    }

    fn write(&mut self, slot: usize, bytes: &[u8]) -> Result<u64, u64> {
        self.check_owner(slot)?;
        let stage = self.incoming.as_mut().ok_or(TASK_DENIED)?;
        let end = stage.written + bytes.len();
        if end > stage.length {
            return Err(TASK_BAD_ARGUMENT);
        }
        let storage = &raw mut PAYLOADS;
        // SAFETY: The gate masks interrupts and this caller owns the incoming slot.
        let buffer = unsafe { &mut (*storage)[self.count] };
        buffer[stage.written..end].copy_from_slice(bytes);
        stage.written = end;
        Ok(0)
    }

    fn complete(&mut self, slot: usize) -> Result<Stage, u64> {
        self.check_owner(slot)?;
        let stage = self.incoming.take().ok_or(TASK_DENIED)?;
        if stage.written != stage.length {
            return Err(TASK_BAD_ARGUMENT);
        }
        Ok(stage)
    }
}

impl Stage {
    fn parse(bytes: &[u8]) -> Result<Self, u64> {
        let fields = core::str::from_utf8(bytes).map_err(|_| TASK_BAD_ARGUMENT)?;
        let mut fields = fields.split(' ');
        let destination = fields
            .next()
            .filter(|name| valid_name(name) && name.ends_with(".npkg"))
            .ok_or(TASK_INVALID_FILE_NAME)?;
        let name = fields
            .next()
            .filter(|name| package::valid_name(name))
            .ok_or(TASK_BAD_ARGUMENT)?;
        let version = fields
            .next()
            .and_then(|value| value.parse().ok())
            .ok_or(TASK_BAD_ARGUMENT)?;
        let length = fields
            .next()
            .and_then(|value| value.parse().ok())
            .filter(|length| (1..=MAX_PACKAGE_SIZE).contains(length) && fields.next().is_none())
            .ok_or(TASK_BAD_ARGUMENT)?;
        let mut stage = Self {
            length,
            written: 0,
            destination: [0; MAX_NAME],
            destination_length: destination.len(),
            name: [0; package::MAX_NAME],
            name_length: name.len(),
            version,
        };
        stage.destination[..destination.len()].copy_from_slice(destination.as_bytes());
        stage.name[..name.len()].copy_from_slice(name.as_bytes());
        Ok(stage)
    }

    fn destination(&self) -> &str {
        core::str::from_utf8(&self.destination[..self.destination_length]).expect("validated name")
    }

    fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_length]).expect("validated package name")
    }
}

pub(super) fn control(
    slot: usize,
    caller_root: u64,
    address: u64,
    size: u64,
    operation: u64,
) -> Result<u64, u64> {
    if operation == STAGE_COMMIT || operation == STAGE_APPLY {
        return publish(slot, operation);
    }
    let size = usize::try_from(size).map_err(|_| TASK_BAD_ARGUMENT)?;
    if !(1..=MAX_STAGE_CHUNK).contains(&size) {
        return Err(TASK_BAD_ARGUMENT);
    }
    let range = UserRange::new(address, size).ok_or(TASK_BAD_ARGUMENT)?;
    if operation == STAGE_QUEUE {
        if size != STAGE_REQUIREMENTS_BYTES {
            return Err(TASK_BAD_ARGUMENT);
        }
        // Queueing changes the staging state, so the destination is checked first.
        with_user_memory(slot, caller_root, |memory| memory.check(range, true))?;
        let requirements = queue(slot)?;
        return with_user_memory(slot, caller_root, |memory| {
            memory.write(range, &requirements)?;
            Ok(0)
        });
    }

    let mut packet = [0; MAX_STAGE_CHUNK];
    let bytes = &mut packet[..size];
    with_user_memory(slot, caller_root, |memory| memory.read(range, bytes))?;
    match operation {
        STAGE_BEGIN => {
            let stage = Stage::parse(bytes)?;
            with_runtime_mut(|runtime| runtime.children.staging.begin(slot, stage))
        }
        STAGE_WRITE => with_runtime_mut(|runtime| runtime.children.staging.write(slot, bytes)),
        STAGE_QUERY => {
            let name = core::str::from_utf8(bytes).map_err(|_| TASK_BAD_ARGUMENT)?;
            if !package::valid_name(name) {
                return Err(TASK_BAD_ARGUMENT);
            }
            // SAFETY: The gate masks interrupts and the BSP owns the disk.
            unsafe { crate::storage::installed_version(name) }.map(Version::to_word)
        }
        _ => Err(TASK_INVALID_OPERATION),
    }
}

fn queue(slot: usize) -> Result<[u8; STAGE_REQUIREMENTS_BYTES], u64> {
    with_runtime_mut(|runtime| {
        let staging = &mut runtime.children.staging;
        let stage = staging.complete(slot)?;
        let storage = &raw const PAYLOADS;
        // SAFETY: The incoming slot is complete and has an exclusive owner.
        let buffer = unsafe { &(*storage)[staging.count] };
        let package =
            Package::parse(&buffer[..stage.length]).map_err(|_| TASK_INVALID_EXECUTABLE)?;
        if package.name() != stage.name() || package.version() != stage.version {
            return Err(TASK_INVALID_EXECUTABLE);
        }
        let mut response = [0; STAGE_REQUIREMENTS_BYTES];
        let (count, records) = response.split_first_mut().expect("requirements count byte");
        for (record, dependency) in records
            .as_chunks_mut::<DEPENDENCY_BYTES>()
            .0
            .iter_mut()
            .zip(package.dependencies().iter())
        {
            *record = dependency.encode();
            *count += 1;
        }
        staging.queued[staging.count] = Some(stage);
        staging.count += 1;
        Ok(response)
    })
}

fn publish(slot: usize, operation: u64) -> Result<u64, u64> {
    let storage = &raw const PAYLOADS;
    if operation == STAGE_COMMIT {
        let stage = with_runtime_mut(|runtime| {
            let staging = &mut runtime.children.staging;
            if staging.count != 0 {
                return Err(TASK_BUSY);
            }
            let stage = staging.complete(slot)?;
            staging.retire(slot);
            Ok(stage)
        })?;
        // SAFETY: The gate masks interrupts and the BSP owns staging and the disk.
        unsafe {
            let buffer = &(*storage)[0];
            crate::storage::stage_package(
                stage.destination(),
                stage.name(),
                stage.version,
                &buffer[..stage.length],
            )?;
        }
    } else {
        let staging = with_runtime_mut(|runtime| {
            let staging = &mut runtime.children.staging;
            staging.check_owner(slot)?;
            if staging.count == 0 || staging.incoming.is_some() {
                return Err(TASK_BAD_ARGUMENT);
            }
            Ok(core::mem::replace(staging, Staging::new()))
        })?;
        let mut items = [const {
            RepositoryPackage {
                source: "",
                bytes: &[],
            }
        }; MAX_BINARY_FILES];
        // SAFETY: The gate masks interrupts and no other task can access the completed slots.
        let buffers = unsafe { &*storage };
        for (index, stage) in staging.queued.iter().flatten().enumerate() {
            items[index] = RepositoryPackage {
                source: stage.destination(),
                bytes: &buffers[index][..stage.length],
            };
        }
        with_runtime(|runtime| {
            let source_open = |id| runtime.tasks.keeps_data_node(id);
            // SAFETY: The gate masks interrupts and the BSP owns the disk and handle table.
            unsafe { crate::storage::install_repository(&items[..staging.count], &source_open) }
        })?;
    }
    Ok(0)
}
