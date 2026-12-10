#![no_std]
use core::{mem, ops::Range, ptr, slice};
use nova_abi::Region;

mod framebuffer;
pub mod mp;
pub use framebuffer::{BootFramebuffer, framebuffer};

core::arch::global_asm!(
    include_str!("requests.S"),
    request_rsdp = const !cfg!(feature = "omit-rsdp-probe") as u8,
);

pub const MAX_MEMORY_ENTRIES: usize = 4096;

#[repr(C)]
struct MemoryResponse {
    _revision: u64,
    count: u64,
    entries: *const *const Region,
}

#[repr(C)]
struct ExecutableAddressResponse {
    _revision: u64,
    physical_base: u64,
    virtual_base: u64,
}

#[repr(C)]
struct HhdmResponse {
    _revision: u64,
    offset: u64,
}

#[repr(C)]
struct RsdpResponse {
    _revision: u64,
    address: u64,
}

#[repr(C)]
struct ModuleResponse {
    _revision: u64,
    count: u64,
    files: *const *const ModuleFile,
}

#[repr(C)]
struct ExecutableFileResponse {
    _revision: u64,
    file: *const ExecutableFile,
}

/// The revision-zero prefix of `struct limine_file` up to its string.
#[repr(C)]
struct ExecutableFile {
    _revision: u64,
    _address: *const u8,
    _size: u64,
    _path: *const u8,
    string: *const u8,
}

/// The longest command line the kernel reads.
pub const COMMAND_LINE_BYTES: usize = 128;

#[repr(C)]
struct ModuleFile {
    _revision: u64,
    address: *const u8,
    size: u64,
}

unsafe extern "C" {
    static nova_base_revision: u64;
    static nova_memory_response: *const MemoryResponse;
    static nova_executable_address_response: *const ExecutableAddressResponse;
    static nova_hhdm_response: *const HhdmResponse;
    static nova_rsdp_response: *const RsdpResponse;
    static nova_module_response: *const ModuleResponse;
    static nova_executable_file_response: *const ExecutableFileResponse;
    static __nova_kernel_start: u8;
    static __nova_kernel_end: u8;
}

/// # Safety
/// The trusted Limine response must still be mapped through the loader root.
pub unsafe fn rsdp_physical() -> Option<u64> {
    // SAFETY: The loader finished initializing this retained slot before entry.
    let response = unsafe { (&raw const nova_rsdp_response).read_volatile() };
    if !valid(response, 1) {
        return None;
    }
    // SAFETY: The loader supplies an initialized revision-zero prefix.
    let address = unsafe { (*response).address };
    (address != 0).then_some(address)
}

/// Copy the boot entry's command line into `buffer` and return its length.
/// A missing response or line yields zero; a longer line is cut at the
/// buffer's end.
///
/// # Safety
/// The trusted Limine response and its NUL-terminated string must still be
/// mapped through the loader root.
pub unsafe fn command_line(buffer: &mut [u8; COMMAND_LINE_BYTES]) -> usize {
    // SAFETY: The loader finished initializing this retained slot before entry.
    let response = unsafe { (&raw const nova_executable_file_response).read_volatile() };
    if !valid(response, 1) {
        return 0;
    }
    // SAFETY: The loader supplies an initialized revision-zero prefix.
    let file = unsafe { (*response).file };
    if !valid(file, 1) {
        return 0;
    }
    // SAFETY: As above, for the file descriptor the response names.
    let string = unsafe { (*file).string };
    if string.is_null() {
        return 0;
    }
    for (index, slot) in buffer.iter_mut().enumerate() {
        // SAFETY: The string is NUL-terminated, and reading stops at the
        // terminator or the buffer's end, whichever comes first.
        let byte = unsafe { string.add(index).read() };
        if byte == 0 {
            return index;
        }
        *slot = byte;
    }
    COMMAND_LINE_BYTES
}

/// Return the end of the reserved RAM extent supplying ACPI bytes.
pub fn acpi_extent(regions: &[Region], address: u64) -> Option<u64> {
    const ACPI_RECLAIMABLE: u64 = 2;
    const ACPI_NVS: u64 = 3;
    regions.iter().find_map(|region| {
        let end = region.base.checked_add(region.length)?;
        (matches!(
            region.kind,
            ACPI_RECLAIMABLE | ACPI_NVS | nova_abi::BOOTLOADER_RECLAIMABLE
        ) && (region.base..end).contains(&address))
        .then_some(end)
    })
}

/// Copy a configured file while Limine's mappings are still active.
///
/// # Safety
/// Limine must supply immutable, initialized objects and module bytes for the
/// claimed extent. The destination must belong to the kernel and be disjoint.
pub unsafe fn copy_user_module(
    storage: &mut [u8],
    index: usize,
    count: usize,
) -> Result<&[u8], &'static str> {
    if !(1..=3).contains(&count) || index >= count {
        return Err("unsupported boot module selection");
    }
    // SAFETY: Limine finished writing the retained request slot before entry.
    let response = unsafe { (&raw const nova_module_response).read_volatile() };
    if !valid(response, 1) {
        return Err("missing Limine module response");
    }
    // SAFETY: The trusted loader initialized the checked response prefix.
    let response = unsafe { &*response };
    if response.count != count as u64 || !valid(response.files, count) {
        return Err("unexpected Limine module table");
    }
    // SAFETY: The loader supplies the checked table and index is within count.
    let file = unsafe { response.files.add(index).read() };
    if !valid(file, 1) {
        return Err("invalid Limine module descriptor");
    }
    // SAFETY: The loader supplies the checked revision-zero descriptor prefix.
    let file = unsafe { &*file };
    let size = usize::try_from(file.size).map_err(|_| "Limine module too large")?;
    let destination = storage
        .get_mut(..size)
        .filter(|bytes| !bytes.is_empty())
        .ok_or("invalid Limine module size")?;
    if !valid(file.address, size) {
        return Err("invalid Limine module address");
    }
    // SAFETY: The loader supplies initialized bytes, bounded by the kernel's storage.
    destination.copy_from_slice(unsafe { slice::from_raw_parts(file.address, size) });
    Ok(destination)
}

fn valid<T>(p: *const T, n: usize) -> bool {
    !p.is_null()
        && p.is_aligned()
        && n.checked_mul(mem::size_of::<T>()).is_some_and(|bytes| {
            bytes <= isize::MAX as usize && p.addr().checked_add(bytes).is_some()
        })
}

pub struct BootInfo<'a> {
    pub regions: &'a [Region],
    pub kernel: Range<u64>,
    pub direct_map_offset: u64,
}

/// # Safety
/// The trusted Limine handoff must supply mapped, initialized, immutable
/// response objects and, for the full claimed count, a pointer array and descriptors.
pub unsafe fn boot_info(storage: &mut [Region]) -> Result<BootInfo<'_>, &'static str> {
    // SAFETY: The linker retains the aligned slots; Limine finished writing them before entry.
    let (revision, memory, address, hhdm) = unsafe {
        (
            ptr::read_volatile(&raw const nova_base_revision),
            ptr::read_volatile(&raw const nova_memory_response),
            ptr::read_volatile(&raw const nova_executable_address_response),
            ptr::read_volatile(&raw const nova_hhdm_response),
        )
    };
    if revision != 0 || !valid(memory, 1) || !valid(address, 1) || !valid(hhdm, 1) {
        return Err("missing Limine handoff");
    }
    // SAFETY: The trusted handoff supplies the mapped, initialized response prefixes.
    // Newer feature responses preserve the revision-zero fields used here.
    let (memory, address, hhdm) = unsafe { (&*memory, &*address, &*hhdm) };
    let count = usize::try_from(memory.count).map_err(|_| "unsupported memory map")?;
    if !(1..=storage.len().min(MAX_MEMORY_ENTRIES)).contains(&count) {
        return Err("unsupported memory map");
    }
    if !valid(memory.entries, count) {
        return Err("invalid descriptor array");
    }
    // SAFETY: The handoff supplies an immutable array of count pointers, bounded above to 4096.
    let entries = unsafe { slice::from_raw_parts(memory.entries, count) };
    let regions = &mut storage[..count];
    for (region, &p) in regions.iter_mut().zip(entries) {
        if !valid(p, 1) {
            return Err("invalid descriptor pointer");
        }
        // SAFETY: Limine supplies a mapped initialized descriptor for each checked pointer.
        *region = unsafe { p.read() };
    }

    let start = (&raw const __nova_kernel_start).addr() as u64;
    let end = (&raw const __nova_kernel_end).addr() as u64;
    if address.virtual_base != start {
        return Err("Limine executable base differs from the linked kernel base");
    }
    let length = end
        .checked_sub(start)
        .ok_or("invalid linked kernel range")?;
    let physical_end = address
        .physical_base
        .checked_add(length)
        .ok_or("physical kernel range overflow")?;
    Ok(BootInfo {
        regions,
        kernel: address.physical_base..physical_end,
        direct_map_offset: hhdm.offset,
    })
}
