use core::{ops::Range, ptr};
use nova_abi::{FRAME_SIZE, FrameAllocator};

const PRESENT: u64 = 1;
const WRITE: u64 = 1 << 1;
const NO_EXECUTE: u64 = 1 << 63;
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;

unsafe extern "C" {
    static __nova_kernel_start: u8;
    static __nova_text_start: u8;
    static __nova_rodata_start: u8;
    static __nova_data_start: u8;
    static __nova_kernel_end: u8;
}

pub struct KernelPageTables {
    pub root: u64,
    pub loader_alias: u64,
    pub used_frames: u64,
}

impl KernelPageTables {
    /// # Safety
    /// Limine's writable direct map must still cover each usable frame returned
    /// by the sole bootstrap allocator. The caller owns these frames exclusively.
    pub unsafe fn build(
        allocator: &mut FrameAllocator<'_>,
        kernel: &Range<u64>,
        direct_map: u64,
    ) -> Result<Self, &'static str> {
        let start = (&raw const __nova_kernel_start).addr() as u64;
        let text = (&raw const __nova_text_start).addr() as u64;
        let rodata = (&raw const __nova_rodata_start).addr() as u64;
        let data = (&raw const __nova_data_start).addr() as u64;
        let end = (&raw const __nova_kernel_end).addr() as u64;
        let length = end
            .checked_sub(start)
            .ok_or("invalid linked kernel range")?;
        if start >> 47 != 0x1ffff
            || kernel.end.checked_sub(kernel.start) != Some(length)
            || !direct_map.is_multiple_of(FRAME_SIZE)
            || direct_map >> 47 != 0x1ffff
        {
            return Err("invalid kernel or direct-map layout");
        }

        let mut builder = Builder {
            allocator,
            direct_map,
            used_frames: 0,
        };
        let root = builder.new_table()?;
        for (first, end, flags) in [
            (start, text, NO_EXECUTE),
            (text, rodata, 0),
            (rodata, data, NO_EXECUTE),
            (data, end, WRITE | NO_EXECUTE),
        ] {
            if first >= end || !(first | end).is_multiple_of(FRAME_SIZE) {
                return Err("unusable linked section bounds");
            }
            for address in (first..end).step_by(FRAME_SIZE as usize) {
                builder.map(root, address, kernel.start + (address - start), flags)?;
            }
        }
        Ok(Self {
            root: root.physical,
            loader_alias: root.entries.addr() as u64,
            used_frames: builder.used_frames,
        })
    }
}

#[derive(Clone, Copy)]
struct Table {
    physical: u64,
    entries: *mut u64,
}

impl Table {
    fn slot(self, address: u64, shift: u32) -> *mut u64 {
        self.entries
            .wrapping_add(((address >> shift) & 511) as usize)
    }
}

// Only KernelPageTables::build can construct this builder. Its direct-map
// precondition covers the exclusive frames stored in entries.
struct Builder<'a, 'map> {
    allocator: &'a mut FrameAllocator<'map>,
    direct_map: u64,
    used_frames: u64,
}

impl Builder<'_, '_> {
    fn table(&self, physical: u64) -> Result<Table, &'static str> {
        if physical & !ADDRESS_MASK != 0 {
            return Err("unsupported page-table physical address");
        }
        let address = self
            .direct_map
            .checked_add(physical)
            .filter(|addr| addr.checked_add(FRAME_SIZE - 1).is_some())
            .ok_or("page-table address crosses the end of the direct map")?;
        Ok(Table {
            physical,
            entries: ptr::with_exposed_provenance_mut(address as usize),
        })
    }

    fn new_table(&mut self) -> Result<Table, &'static str> {
        let frame = self
            .allocator
            .allocate()
            .ok_or("out of page-table frames")?;
        let table = self.table(frame.start())?;
        // SAFETY: The allocator just assigned this entire mapped frame to the builder.
        unsafe { table.entries.write_bytes(0, 512) };
        self.used_frames += 1;
        Ok(table)
    }

    fn map(
        &mut self,
        root: Table,
        address: u64,
        physical: u64,
        flags: u64,
    ) -> Result<(), &'static str> {
        if physical & !ADDRESS_MASK != 0 {
            return Err("unsupported kernel page physical address");
        }
        let mut table = root;
        for shift in [39, 30, 21] {
            let slot = table.slot(address, shift);
            // SAFETY: The table is initialized and slot() masks the index to 512 entries.
            let entry = unsafe { slot.read() };
            table = if entry & PRESENT == 0 {
                let child = self.new_table()?;
                // SAFETY: This initialized parent slot is exclusively owned by the builder.
                unsafe { slot.write(child.physical | PRESENT | WRITE) };
                child
            } else {
                // The builder only installs pointers to its own child tables at these levels.
                self.table(entry & ADDRESS_MASK)?
            };
        }
        let leaf = table.slot(address, 12);
        // SAFETY: The initialized leaf slot belongs to the builder and is in bounds.
        unsafe {
            if leaf.read() & PRESENT != 0 {
                return Err("overlapping kernel virtual pages");
            }
            leaf.write(physical | PRESENT | flags);
        }
        Ok(())
    }
}
