use core::{
    fmt::{self, Write},
    mem,
    ops::Range,
};

use nova_abi::{
    elf::UserElf,
    package::Package,
    ramfs::{MAX_NAME, valid_name},
    storage::{
        MAX_TEXT, Sector,
        binary::{BinaryInfo, MAX_BINARY_BYTES},
        block::{BlockDevice, Error as BlockError, Extent, Slice},
        cache::{Cached, SectorCache, Stats},
        data,
        data_volume::{DataVolume, Format},
        files::{FileError, MAX_SAVED_FILE_TEXT, SavedDirectory},
        gpt::Tables,
        installed::{Registration, RepositoryPackage},
        media, printable, v2,
        vfs_packages::{self, Installed, Packages},
        volume::{Error, Volume},
    },
    user::{
        FILES_APPEND, FILES_BEGIN, FILES_LIST, FILES_NAME, FILES_READ, FILES_REMOVE, FILES_WRITE,
        STORAGE_APPEND, STORAGE_BEGIN, STORAGE_BYTE, STORAGE_COMMIT, STORAGE_LOAD,
        TASK_BAD_ARGUMENT, TASK_BUFFER_TOO_SMALL, TASK_BUSY, TASK_DIRECTORY_FULL, TASK_DISK_EMPTY,
        TASK_DISK_INVALID, TASK_DISK_IO_ERROR, TASK_DISK_UNAVAILABLE, TASK_FILE_EXISTS,
        TASK_FILE_MISSING, TASK_FILE_TOO_LONG, TASK_INVALID_EXECUTABLE, TASK_INVALID_FILE_NAME,
        TASK_INVALID_FILE_OFFSET, TASK_INVALID_OPERATION, TASK_NOT_FOUND, TASK_OVER_LIMIT,
        TASK_OVERCOMMIT, TASK_PACKAGE_DEPENDENCY_CYCLE, TASK_PACKAGE_DEPENDENCY_UNSATISFIED,
        TASK_PACKAGE_NOT_INSTALLED, TASK_PACKAGE_REQUIRED, TASK_PACKAGE_VERSION_NOT_NEWER,
        TASK_VFS_IS_DIRECTORY, TASK_VFS_NOT_DIRECTORY, TASK_VFS_NOT_EMPTY,
    },
};
use nova_hal::{Serial, ata::DataDisk, virtio_blk};

enum VfsController {
    Absent,
    Ata(DataDisk, Extent),
    Virtio(virtio_blk::Disk, Extent),
    Failed(u64),
}

// All writable-volume I/O uses the BSP with interrupts masked. The DMA region
// stays mapped and reserved for the life of the kernel, including after errors.
static mut VFS_CONTROLLER: VfsController = VfsController::Absent;
static mut VFS_DMA: virtio_blk::DmaMemory = virtio_blk::DmaMemory::ZEROED;
const CACHE_SECTORS: usize = 128;
// The BSP owns the cache alongside the controller, for its one selected extent.
// Keep the cache in kernel data so servicing a request does not use stack space for it.
static mut VFS_CACHE: SectorCache<CACHE_SECTORS> = SectorCache::new();
// The BSP owns a version-2 volume's working memory alongside the cache, and
// lends it to the one volume that a storage callback opens.
static mut VFS_BUFFERS: v2::Buffers = v2::Buffers::new();

pub fn dma_physical(kernel: &Range<u64>) -> Option<u64> {
    crate::paging::kernel_data_physical(
        kernel,
        (&raw mut VFS_DMA).addr() as u64,
        size_of::<virtio_blk::DmaMemory>(),
    )
}

/// # Safety
/// Call once in the boot console path on the BSP before any user task runs.
/// Interrupts are masked and the physical address describes the reserved DMA region.
pub unsafe fn initialize(serial: &mut Serial, physical: Option<u64>) {
    // SAFETY: The BSP owns the controller and passes the permanent DMA reservation.
    let controller = match unsafe { virtio_blk::Disk::probe(&raw mut VFS_DMA, physical) } {
        Ok(Some(mut disk)) => {
            let capacity = disk.capacity();
            writeln!(
                serial,
                "VFS disk: Virtio-blk PCI {}, {} sectors, {}.",
                disk.address(),
                capacity,
                if disk.read_only() {
                    "read-only"
                } else {
                    "flush enabled"
                },
            )
            .unwrap();
            match discover_volume(serial, &mut disk, capacity) {
                Ok(extent) => VfsController::Virtio(disk, extent),
                Err(status) => VfsController::Failed(status),
            }
        }
        Ok(None) => {
            // SAFETY: No Virtio controller claimed the writable-volume role.
            match unsafe { DataDisk::open_vfs() } {
                Ok(mut disk) => match disk.capacity() {
                    Ok(capacity) => match discover_volume(serial, &mut disk, capacity) {
                        Ok(extent) => VfsController::Ata(disk, extent),
                        Err(status) => VfsController::Failed(status),
                    },
                    Err(error) => VfsController::Failed(report_media_error(serial, error.into())),
                },
                Err(BlockError::Absent) => VfsController::Absent,
                Err(error) => VfsController::Failed(report_media_error(serial, error.into())),
            }
        }
        Err(error) => {
            writeln!(serial, "VFS disk: Virtio-blk unavailable ({error:?}).").unwrap();
            VfsController::Failed(TASK_DISK_IO_ERROR)
        }
    };
    // SAFETY: No task or previous controller owner is live during initialization.
    unsafe { (&raw mut VFS_CONTROLLER).write(controller) };
}

fn discover_volume(
    serial: &mut Serial,
    disk: &mut impl BlockDevice,
    capacity: u64,
) -> Result<Extent, u64> {
    let layout =
        media::discover(disk, capacity).map_err(|error| report_media_error(serial, error))?;
    writeln!(
        serial,
        "VFS volume: format {}, sectors {}-{}.",
        match layout.format {
            Format::V1 => 1,
            Format::V2 => 2,
        },
        layout.extent.first(),
        layout.extent.last(),
    )
    .unwrap();
    if let Some(tables) = layout.tables {
        let source = match tables {
            Tables::Both => "both tables",
            Tables::Primary => "primary table",
            Tables::Backup => "backup table",
        };
        writeln!(
            serial,
            "VFS volume: GPT LBAs {}-{} ({source}).",
            layout.extent.first(),
            layout.extent.last(),
        )
        .unwrap();
    }
    Ok(layout.extent)
}

fn report_media_error(serial: &mut Serial, error: media::Error) -> u64 {
    writeln!(serial, "VFS volume rejected: {error:?}.").unwrap();
    match error {
        media::Error::Block(_) => TASK_DISK_IO_ERROR,
        _ => TASK_DISK_INVALID,
    }
}

pub type VolumeDisk<'a> = Cached<'a, Slice<WritableDisk<'a>>, CACHE_SECTORS>;

/// Sectors read from or written to the writable volume's device since boot,
/// for the disk I/O accounting of ADR 0130. Only the BSP adds to it, while
/// it owns the controller; atomics keep the read side simple.
static DEVICE_SECTORS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Sectors transferred by the writable volume's device since boot.
pub fn device_sectors() -> u64 {
    DEVICE_SECTORS.load(core::sync::atomic::Ordering::Relaxed)
}

// Only the BSP issues transfers. The gate installs a reservation before
// entering the filesystem and releases unused sectors even on an error.
// APs can roll a period but cannot dispatch or alter this reservation.
static REMAINING: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);
pub(crate) fn sector_budget(sectors: u64) {
    REMAINING.store(sectors, core::sync::atomic::Ordering::Relaxed);
}

// BSP-only outcome flag. Consume once after the filesystem unwinds.
static EXHAUSTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
pub(crate) fn take_exhausted() -> bool {
    EXHAUSTED.swap(false, core::sync::atomic::Ordering::Relaxed)
}

fn count_sector() -> Result<(), BlockError> {
    let left = REMAINING.load(core::sync::atomic::Ordering::Relaxed);
    if left == 0 {
        EXHAUSTED.store(true, core::sync::atomic::Ordering::Relaxed);
        return Err(BlockError::Device);
    }
    if left != u64::MAX {
        sector_budget(left - 1);
    }
    DEVICE_SECTORS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    Ok(())
}

pub enum WritableDisk<'a> {
    Ata(&'a mut DataDisk),
    Virtio(&'a mut virtio_blk::Disk),
}

impl BlockDevice for WritableDisk<'_> {
    fn read(&mut self, sector: u64) -> Result<Sector, BlockError> {
        count_sector()?;
        match self {
            Self::Ata(disk) => disk.read(sector),
            Self::Virtio(disk) => disk.read(sector),
        }
    }

    fn write(&mut self, sector: u64, bytes: &Sector) -> Result<(), BlockError> {
        count_sector()?;
        match self {
            Self::Ata(disk) => disk.write(sector, bytes),
            Self::Virtio(disk) => disk.write(sector, bytes),
        }
    }
}

/// # Safety
/// The BSP owns storage controllers with interrupts masked. The callback
/// cannot reenter the storage backend while it holds the borrowed device.
pub unsafe fn with_writable_disk<T>(operation: impl FnOnce(Result<VolumeDisk<'_>, u64>) -> T) -> T {
    let controller = &raw mut VFS_CONTROLLER;
    let cache = &raw mut VFS_CACHE;
    // SAFETY: The callback has exclusive ownership of the device and cache
    // for the synchronous operation, and the device view is fixed at boot.
    let (controller, cache) = unsafe { (&mut *controller, &mut *cache) };
    let (disk, extent) = match controller {
        VfsController::Virtio(disk, extent) => (WritableDisk::Virtio(disk), *extent),
        VfsController::Ata(disk, extent) => (WritableDisk::Ata(disk), *extent),
        VfsController::Absent => return operation(Err(TASK_NOT_FOUND)),
        VfsController::Failed(status) => return operation(Err(*status)),
    };
    operation(Ok(cache.bind(Slice::new(disk, extent))))
}

/// Open the writable data volume, in either format, for one synchronous
/// operation.
///
/// # Safety
/// As for [`with_writable_disk`]: the BSP owns the controller, the cache and
/// the version-2 buffers, and the callback cannot reenter storage.
pub unsafe fn with_data_volume<T>(
    operation: impl FnOnce(&mut DataVolume<'_, VolumeDisk<'_>>) -> Result<T, u64>,
) -> Result<T, u64> {
    let buffers = &raw mut VFS_BUFFERS;
    // SAFETY: The caller's ownership covers the buffers too, and the volume
    // that borrows them is dropped before this returns.
    unsafe {
        with_writable_disk(|disk| {
            let disk = disk?;
            let sectors = extent_sectors();
            let mut volume = DataVolume::open(disk, sectors, &mut *buffers).map_err(data_status)?;
            operation(&mut volume)
        })
    }
}

/// The sectors of the selected volume's extent.
///
/// # Safety
/// Call on the BSP while it owns the controller.
unsafe fn extent_sectors() -> u64 {
    let controller = &raw const VFS_CONTROLLER;
    // SAFETY: The controller and its extent are fixed after boot.
    match unsafe { &*controller } {
        VfsController::Virtio(_, extent) | VfsController::Ata(_, extent) => extent.sectors(),
        VfsController::Absent | VfsController::Failed(_) => 0,
    }
}

/// # Safety
/// Call on the BSP with interrupts masked and no active storage callback.
pub unsafe fn cache_stats() -> Option<Stats> {
    let controller = &raw const VFS_CONTROLLER;
    let cache = &raw const VFS_CACHE;
    // SAFETY: No callback holds a mutable borrow of the controller or cache.
    let (controller, cache) = unsafe { (&*controller, &*cache) };
    match controller {
        VfsController::Virtio(..) | VfsController::Ata(..) => Some(cache.stats()),
        VfsController::Absent | VfsController::Failed(_) => None,
    }
}

pub struct Storage {
    transfer: Transfer,
    directory: SavedDirectory,
    buffer: [u8; MAX_SAVED_FILE_TEXT],
}

const MAX_STAGED: usize = MAX_NAME + MAX_TEXT + 1;
const _: () = assert!(MAX_STAGED <= MAX_SAVED_FILE_TEXT);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Staging {
    Note,
    File,
}

enum Transfer {
    Idle,
    Writing {
        length: usize,
        written: usize,
        kind: Staging,
    },
    Reading {
        length: usize,
    },
    Listing,
}

impl Storage {
    pub const fn new() -> Self {
        Self {
            transfer: Transfer::Idle,
            directory: SavedDirectory::new(),
            buffer: [0; MAX_SAVED_FILE_TEXT],
        }
    }

    /// # Safety
    /// The BSP owns the data controller, with interrupts masked and no live child.
    pub unsafe fn call(&mut self, operation: u64, argument: u64) -> Result<u64, u64> {
        match operation {
            STORAGE_BEGIN => self.begin(argument, Staging::Note),
            FILES_BEGIN => self.begin(argument, Staging::File),
            STORAGE_APPEND => self.append(argument),
            STORAGE_COMMIT => {
                let text = self.take_stage(Staging::Note)?;
                // SAFETY: This call owns the controller for the whole commit.
                unsafe { open_volume()? }
                    .write_note(text)
                    .map_err(volume_error)?;
                Ok(0)
            }
            STORAGE_LOAD => {
                self.transfer = Transfer::Idle;
                let mut note = [0; MAX_TEXT];
                // SAFETY: This call owns the controller until both reads finish.
                let text = unsafe { open_volume()? }
                    .read_note(&mut note)
                    .map_err(volume_error)?;
                Ok(self.stage_read(text))
            }
            STORAGE_BYTE => {
                let Transfer::Reading { length } = self.transfer else {
                    return Err(TASK_BAD_ARGUMENT);
                };
                let index = usize::try_from(argument).map_err(|_| TASK_BAD_ARGUMENT)?;
                self.buffer[..length]
                    .get(index)
                    .copied()
                    .map(u64::from)
                    .ok_or(TASK_BAD_ARGUMENT)
            }
            FILES_LIST => {
                self.transfer = Transfer::Idle;
                // SAFETY: The caller granted this operation exclusive disk access.
                let directory = unsafe { read_directory()? };
                let count = directory.count();
                self.directory = directory;
                self.transfer = Transfer::Listing;
                Ok(count as u64)
            }
            FILES_NAME => {
                if !matches!(self.transfer, Transfer::Listing) {
                    return Err(TASK_BAD_ARGUMENT);
                }
                let index = usize::try_from(argument >> 8).map_err(|_| TASK_BAD_ARGUMENT)?;
                let file = self.directory.file(index).ok_or(TASK_FILE_MISSING)?;
                let byte = file.name().as_bytes().get((argument & 0xff) as usize);
                Ok(byte.copied().map_or(0, u64::from))
            }
            FILES_WRITE | FILES_READ | FILES_REMOVE | FILES_APPEND => {
                // SAFETY: The caller granted this operation exclusive disk access.
                unsafe { self.file_operation(operation) }
            }
            _ => Err(TASK_INVALID_OPERATION),
        }
    }

    fn begin(&mut self, length: u64, kind: Staging) -> Result<u64, u64> {
        self.transfer = Transfer::Idle;
        let length = usize::try_from(length).map_err(|_| TASK_BAD_ARGUMENT)?;
        let limit = match kind {
            Staging::Note => MAX_TEXT,
            Staging::File => MAX_STAGED,
        };
        if !(1..=limit).contains(&length) {
            return Err(TASK_BAD_ARGUMENT);
        }
        self.transfer = Transfer::Writing {
            length,
            written: 0,
            kind,
        };
        Ok(0)
    }

    fn append(&mut self, byte: u64) -> Result<u64, u64> {
        let Transfer::Writing {
            length, written, ..
        } = &mut self.transfer
        else {
            return Err(TASK_BAD_ARGUMENT);
        };
        let byte = u8::try_from(byte).map_err(|_| TASK_BAD_ARGUMENT)?;
        if *written == *length || !printable(byte) {
            return Err(TASK_BAD_ARGUMENT);
        }
        self.buffer[*written] = byte;
        *written += 1;
        Ok(0)
    }

    fn take_stage(&mut self, expected: Staging) -> Result<&[u8], u64> {
        match mem::replace(&mut self.transfer, Transfer::Idle) {
            Transfer::Writing {
                length,
                written,
                kind,
            } if written == length && kind == expected => Ok(&self.buffer[..length]),
            _ => Err(TASK_BAD_ARGUMENT),
        }
    }

    fn stage_read(&mut self, text: &[u8]) -> u64 {
        let length = text.len();
        self.buffer[..length].copy_from_slice(text);
        self.transfer = Transfer::Reading { length };
        length as u64
    }

    unsafe fn file_operation(&mut self, operation: u64) -> Result<u64, u64> {
        let input = self.take_stage(Staging::File)?;
        let (name, text) = if matches!(operation, FILES_WRITE | FILES_APPEND) {
            let split = input
                .iter()
                .position(|byte| *byte == b' ')
                .ok_or(TASK_BAD_ARGUMENT)?;
            let (name, text) = input.split_at(split);
            let text = text.trim_ascii_start();
            if !(1..=MAX_TEXT).contains(&text.len()) {
                return Err(TASK_BAD_ARGUMENT);
            }
            (name, text)
        } else {
            (input, &[][..])
        };
        let name = core::str::from_utf8(name)
            .ok()
            .filter(|name| valid_name(name))
            .ok_or(TASK_INVALID_FILE_NAME)?;
        // SAFETY: The caller granted this operation exclusive disk access.
        let mut volume = unsafe { open_volume()? };
        if operation == FILES_READ {
            let directory = volume.read_directory().map_err(volume_error)?;
            let file = directory.find(name).ok_or(TASK_FILE_MISSING)?;
            return Ok(self.stage_read(file.text()));
        }
        volume
            .update_directory(|directory| match operation {
                FILES_WRITE => directory.write(name, text),
                FILES_APPEND => directory.append(name, text),
                FILES_REMOVE => directory.remove(name),
                _ => unreachable!(),
            })
            .map_err(volume_error)?;
        Ok(0)
    }
}

/// # Safety
/// The BSP must have exclusive use of the initialized data controller.
pub unsafe fn read_directory() -> Result<SavedDirectory, u64> {
    // SAFETY: The caller owns the controller with interrupts masked.
    unsafe { open_volume()? }
        .read_directory()
        .map_err(volume_error)
}

/// # Safety
/// The BSP must have exclusive use of the data controller with interrupts masked.
pub unsafe fn update_saved_directory(
    update: impl FnOnce(&mut SavedDirectory) -> Result<(), FileError>,
) -> Result<(), u64> {
    // SAFETY: The caller owns the controller with interrupts masked.
    unsafe { open_volume()? }
        .update_directory(update)
        .map_err(volume_error)
}

/// # Safety
/// The BSP must own the data controller with interrupts masked.
pub unsafe fn verify_binary(name: &str) -> Result<BinaryInfo, u64> {
    // SAFETY: The caller has exclusive controller access for the verification.
    unsafe {
        with_package_volume(|volume| match volume {
            PackageVolume::Legacy(volume) => volume
                .open_binary(name)
                .map(|file| file.info())
                .map_err(volume_error),
            PackageVolume::Writable(volume) => Packages::open(volume)
                .and_then(|mut packages| packages.binary_info(name))
                .map_err(package_error),
        })
    }
}

// The BSP fills this scratch only during a synchronous disk launch. The
// callback copies segment data into task frames before returning.
static mut DISK_EXECUTABLE: [u8; MAX_BINARY_BYTES] = [0; MAX_BINARY_BYTES];

/// # Safety
/// The BSP must own the data controller with interrupts masked.
pub unsafe fn stage_package(
    destination: &str,
    name: &str,
    version: nova_abi::package::Version,
    bytes: &[u8],
) -> Result<(), u64> {
    let package = Package::parse(bytes).map_err(|_| TASK_INVALID_EXECUTABLE)?;
    if package.name() != name || package.version() != version {
        return Err(TASK_INVALID_EXECUTABLE);
    }
    // SAFETY: The caller owns the controller for this operation.
    unsafe {
        with_package_volume(|volume| match volume {
            PackageVolume::Legacy(volume) => volume
                .store_binary(destination, bytes)
                .map(|_| ())
                .map_err(volume_error),
            PackageVolume::Writable(volume) => Packages::open(volume)
                .and_then(|mut packages| packages.store(destination, bytes))
                .map(|_| ())
                .map_err(package_error),
        })
    }
}

/// # Safety
/// The BSP must own the data controller with interrupts masked.
pub unsafe fn installed_version(name: &str) -> Result<nova_abi::package::Version, u64> {
    // SAFETY: The caller owns the controller for this operation.
    let registry = unsafe { with_package_volume(|mut volume| volume.installed())? };
    registry
        .find(name)
        .map(|entry| entry.version)
        .ok_or(TASK_PACKAGE_NOT_INSTALLED)
}

/// # Safety
/// The BSP must own the data controller with interrupts masked.
pub unsafe fn install_repository(
    items: &[RepositoryPackage<'_>],
    source_open: &dyn Fn(u64) -> bool,
) -> Result<(), u64> {
    // SAFETY: The caller owns the controller for this operation.
    unsafe {
        with_package_volume(|volume| match volume {
            PackageVolume::Legacy(volume) => volume.install_repository(items).map_err(volume_error),
            PackageVolume::Writable(volume) => Packages::open(volume)
                .and_then(|packages| {
                    packages
                        .with_source_guard(source_open)
                        .install_repository(items)
                })
                .map_err(package_error),
        })
    }
}

/// # Safety
/// The BSP has exclusive controller access, interrupts are masked and no
/// other disk launch can use the scratch buffer during the callback.
pub unsafe fn with_binary_executable<T>(
    name: &str,
    installed: bool,
    launch: impl FnOnce(UserElf<'_>) -> Result<T, u64>,
) -> Result<T, u64> {
    let scratch = &raw mut DISK_EXECUTABLE;
    // SAFETY: The caller owns both controllers and the launch scratch for this transfer.
    unsafe {
        with_package_volume(|volume| launch_binary(volume, name, installed, &mut *scratch, launch))
    }
}

fn launch_binary<T>(
    mut volume: PackageVolume<'_, '_, '_>,
    name: &str,
    installed: bool,
    scratch: &mut [u8; MAX_BINARY_BYTES],
    launch: impl FnOnce(UserElf<'_>) -> Result<T, u64>,
) -> Result<T, u64> {
    let registry = if installed {
        Some(volume.installed()?)
    } else {
        None
    };
    let entry = match &registry {
        Some(registry) => Some(registry.find(name).ok_or(TASK_FILE_MISSING)?),
        None => None,
    };
    let filename = entry.map_or(name, Registration::source);
    let packaged = if filename.ends_with(".npkg") {
        true
    } else if filename.ends_with(".elf") {
        false
    } else {
        return Err(TASK_INVALID_EXECUTABLE);
    };
    let info = volume.read_binary(filename, scratch)?;
    let bytes = &scratch[..info.bytes];
    let executable = if packaged {
        let package = Package::parse(bytes).map_err(|_| TASK_INVALID_EXECUTABLE)?;
        let dependencies = package.dependencies();
        if entry.is_some_and(|entry| {
            entry.binary != info
                || entry.name() != package.name()
                || entry.version != package.version()
                || entry.dependencies != dependencies
        }) {
            return Err(TASK_INVALID_EXECUTABLE);
        }
        if !installed
            && dependencies.iter().next().is_some()
            && !volume.installed()?.satisfies(dependencies)
        {
            return Err(TASK_PACKAGE_DEPENDENCY_UNSATISFIED);
        }
        package.executable()
    } else {
        bytes
    };
    let elf = UserElf::parse(executable).map_err(|_| TASK_INVALID_EXECUTABLE)?;
    launch(elf)
}

/// # Safety
/// The BSP must own the controller and disk scratch with interrupts masked.
pub unsafe fn register_package(
    source: &str,
    update: bool,
    source_open: &dyn Fn(u64) -> bool,
) -> Result<(), u64> {
    if !source.ends_with(".npkg") {
        return Err(TASK_INVALID_EXECUTABLE);
    }
    let scratch = &raw mut DISK_EXECUTABLE;
    // SAFETY: The caller owns both controllers and the scratch for this operation.
    unsafe {
        with_package_volume(|mut volume| {
            let scratch = &mut *scratch;
            let info = volume.read_binary(source, scratch)?;
            let package =
                Package::parse(&scratch[..info.bytes]).map_err(|_| TASK_INVALID_EXECUTABLE)?;
            let mut registration =
                Registration::new(package.name(), source, package.version(), info)
                    .map_err(file_error)?;
            registration.dependencies = package.dependencies();
            match volume {
                PackageVolume::Legacy(volume) if update => {
                    volume.update_package(registration).map_err(volume_error)
                }
                PackageVolume::Legacy(volume) => volume
                    .update_packages(|registry| registry.install(registration))
                    .map_err(volume_error),
                PackageVolume::Writable(volume) => Packages::open(volume)
                    .and_then(|packages| {
                        packages
                            .with_source_guard(source_open)
                            .register(registration, update)
                    })
                    .map_err(package_error),
            }
        })
    }
}

/// # Safety
/// The BSP must own the controller with interrupts masked.
pub unsafe fn remove_package(name: &str, source_open: &dyn Fn(u64) -> bool) -> Result<(), u64> {
    // SAFETY: The caller owns the controller for this operation.
    let removed = unsafe {
        with_package_volume(|volume| match volume {
            PackageVolume::Legacy(volume) => volume
                .update_packages(|registry| registry.remove(name))
                .map_err(volume_error),
            PackageVolume::Writable(volume) => Packages::open(volume)
                .and_then(|packages| packages.with_source_guard(source_open).remove(name))
                .map_err(package_error),
        })
    };
    removed.map_err(|error| {
        if error == TASK_PACKAGE_DEPENDENCY_UNSATISFIED {
            TASK_PACKAGE_REQUIRED
        } else {
            error
        }
    })
}

struct PackageListing<'a> {
    bytes: &'a mut [u8],
    length: usize,
}

impl Write for PackageListing<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.length + text.len();
        let output = self.bytes.get_mut(self.length..end).ok_or(fmt::Error)?;
        output.copy_from_slice(text.as_bytes());
        self.length = end;
        Ok(())
    }
}

/// # Safety
/// The BSP must own the controller with interrupts masked.
pub unsafe fn list_packages(output: &mut [u8]) -> Result<usize, u64> {
    // SAFETY: The caller owns the controller while the registry is read.
    let registry = unsafe { with_package_volume(|mut volume| volume.installed())? };
    let mut listing = PackageListing {
        bytes: output,
        length: 0,
    };
    for entry in registry.entries() {
        writeln!(listing, "{} {}", entry.name(), entry.version)
            .map_err(|_| TASK_BUFFER_TOO_SMALL)?;
    }
    *listing
        .bytes
        .get_mut(listing.length)
        .ok_or(TASK_BUFFER_TOO_SMALL)? = 0;
    Ok(listing.length)
}

enum PackageVolume<'a, 'b, 'disk> {
    Legacy(&'a mut Volume<DataDisk>),
    Writable(&'a mut DataVolume<'b, VolumeDisk<'disk>>),
}

impl PackageVolume<'_, '_, '_> {
    fn installed(&mut self) -> Result<Installed, u64> {
        match self {
            Self::Legacy(volume) => volume
                .installed_packages()
                .map(|registry| vfs_packages::expand(&registry))
                .map_err(volume_error),
            Self::Writable(volume) => Packages::open(volume)
                .and_then(|mut packages| packages.installed())
                .map_err(package_error),
        }
    }

    fn read_binary(
        &mut self,
        name: &str,
        scratch: &mut [u8; MAX_BINARY_BYTES],
    ) -> Result<BinaryInfo, u64> {
        match self {
            Self::Legacy(volume) => {
                let mut file = volume.open_binary(name).map_err(volume_error)?;
                file.read_verified(scratch).map_err(volume_error)
            }
            Self::Writable(volume) => Packages::open(volume)
                .and_then(|mut packages| packages.read_binary(name, scratch))
                .map_err(package_error),
        }
    }
}

unsafe fn with_package_volume<T>(
    operation: impl FnOnce(PackageVolume<'_, '_, '_>) -> Result<T, u64>,
) -> Result<T, u64> {
    // SAFETY: The caller owns both polled disk controllers on the BSP.
    unsafe {
        let mut operation = Some(operation);
        let writable = with_data_volume(|volume| {
            let operation = operation.take().expect("one writable operation");
            Ok(operation(PackageVolume::Writable(volume)))
        });
        match (writable, operation) {
            (Ok(result), _) => result,
            // Without a writable volume, the legacy disk holds packages.
            (Err(TASK_NOT_FOUND), Some(operation)) => {
                let mut volume = open_volume()?;
                operation(PackageVolume::Legacy(&mut volume))
            }
            (Err(status), _) => Err(status),
        }
    }
}

unsafe fn open_volume() -> Result<Volume<DataDisk>, u64> {
    // SAFETY: The caller holds exclusive controller ownership on the BSP.
    let disk = unsafe { DataDisk::open() }.map_err(|error| volume_error(error.into()))?;
    Volume::open(disk).map_err(volume_error)
}

fn file_error(error: FileError) -> u64 {
    match error {
        FileError::Full => TASK_DIRECTORY_FULL,
        FileError::Missing => TASK_FILE_MISSING,
        FileError::Exists => TASK_FILE_EXISTS,
        FileError::InvalidOffset => TASK_INVALID_FILE_OFFSET,
        FileError::InvalidName => TASK_INVALID_FILE_NAME,
        FileError::InvalidText => TASK_BAD_ARGUMENT,
        FileError::TooLong => TASK_FILE_TOO_LONG,
    }
}

fn volume_error(error: Error) -> u64 {
    match error {
        Error::Block(BlockError::Absent) => TASK_DISK_UNAVAILABLE,
        Error::Block(BlockError::Device | BlockError::Timeout) => TASK_DISK_IO_ERROR,
        Error::Invalid => TASK_DISK_INVALID,
        Error::Empty => TASK_DISK_EMPTY,
        Error::InvalidNote => TASK_BAD_ARGUMENT,
        Error::BinaryInUse => TASK_BUSY,
        Error::PackageNotInstalled => TASK_PACKAGE_NOT_INSTALLED,
        Error::PackageVersionNotNewer => TASK_PACKAGE_VERSION_NOT_NEWER,
        Error::PackageDependencyUnsatisfied => TASK_PACKAGE_DEPENDENCY_UNSATISFIED,
        Error::PackageDependencyCycle => TASK_PACKAGE_DEPENDENCY_CYCLE,
        Error::File(error) => file_error(error),
    }
}

fn package_error(error: vfs_packages::Error) -> u64 {
    match error {
        vfs_packages::Error::Data(data::Error::NotFound) => TASK_DISK_INVALID,
        vfs_packages::Error::Data(error) => data_status(error),
        vfs_packages::Error::Package(error) => volume_error(error),
    }
}

pub fn data_status(error: data::Error) -> u64 {
    match error {
        data::Error::Block(BlockError::Absent) | data::Error::NotFound => TASK_NOT_FOUND,
        data::Error::Block(_) => TASK_DISK_IO_ERROR,
        data::Error::Invalid | data::Error::Unformatted | data::Error::OldRevision => {
            TASK_DISK_INVALID
        }
        data::Error::NotDirectory => TASK_VFS_NOT_DIRECTORY,
        data::Error::IsDirectory => TASK_VFS_IS_DIRECTORY,
        data::Error::InvalidName => TASK_INVALID_FILE_NAME,
        data::Error::InvalidOffset => TASK_INVALID_FILE_OFFSET,
        data::Error::Exists => TASK_FILE_EXISTS,
        data::Error::NotEmpty => TASK_VFS_NOT_EMPTY,
        data::Error::Full => TASK_DIRECTORY_FULL,
        data::Error::TooLong => TASK_FILE_TOO_LONG,
        data::Error::BufferTooSmall => TASK_BUFFER_TOO_SMALL,
        data::Error::OverQuota => TASK_OVER_LIMIT,
        data::Error::Overcommit => TASK_OVERCOMMIT,
    }
}
