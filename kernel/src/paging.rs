use core::{marker::PhantomData, mem::size_of, ops::Range, ptr};
use nova_abi::{FRAME_SIZE, FrameAllocator, PhysicalFrame};
use nova_hal::x86;

const PRESENT: u64 = 1;
const WRITE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const NO_EXECUTE: u64 = 1 << 63;
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
const WINDOW_TABLE_ADDRESS: u64 = 0xffff_ff00_0000_0000;
pub const FRAME_WINDOW_ADDRESS: u64 = WINDOW_TABLE_ADDRESS + FRAME_SIZE;
pub const FRAME_WORDS: usize = FRAME_SIZE as usize / size_of::<u64>();
pub const USER_ENTRY: u64 = 0x40_0000;
const USER_STACK: u64 = USER_ENTRY + 2 * FRAME_SIZE;
pub const USER_STACK_TOP: u64 = USER_STACK + FRAME_SIZE;
pub const TASK_COUNT: usize = 2;
const TASK_TABLE_FRAMES: usize = 4;
pub const TASK_OWNED_FRAMES: usize = TASK_TABLE_FRAMES + 1;
const _: () = assert!(USER_ENTRY >> 21 == USER_STACK >> 21);

unsafe extern "C" {
    static __nova_kernel_start: u8;
    static __nova_text_start: u8;
    static __nova_rodata_start: u8;
    static __nova_data_start: u8;
    static __nova_double_fault_stack_bottom: u8;
    static __nova_user_image: u8;
    static __nova_kernel_end: u8;
}

pub fn double_fault_stack() -> Range<u64> {
    let bottom = (&raw const __nova_double_fault_stack_bottom).addr() as u64;
    let top = (&raw const __nova_user_image).addr() as u64;
    bottom..top
}

pub struct KernelPageTables {
    root: u64,
    tasks: [TaskAddressSpace; TASK_COUNT],
    template: TaskTemplate,
    pub loader_alias: u64,
    pub used_frames: u64,
}

pub struct TaskAddressSpace {
    tables: [PhysicalFrame; TASK_TABLE_FRAMES],
    stack: PhysicalFrame,
}

impl TaskAddressSpace {
    pub fn root(&self) -> u64 {
        self.tables[0].start()
    }

    pub fn stack_frame(&self) -> u64 {
        self.stack.start()
    }

    pub fn into_frames(self) -> [PhysicalFrame; TASK_OWNED_FRAMES] {
        let [root, pdpt, directory, leaf] = self.tables;
        [root, pdpt, directory, leaf, self.stack]
    }
}

pub struct TaskTemplate {
    upper: [u64; 256],
    user_code: u64,
}

impl TaskTemplate {
    fn build(
        &self,
        frames: [PhysicalFrame; TASK_OWNED_FRAMES],
        mut write: impl FnMut(PhysicalFrame, &[u64; FRAME_WORDS]) -> Result<PhysicalFrame, &'static str>,
    ) -> Result<TaskAddressSpace, &'static str> {
        let [root, pdpt, directory, leaf, stack] = frames;
        let branch = PRESENT | WRITE | USER;
        let mut words = [0; FRAME_WORDS];
        words[256..].copy_from_slice(&self.upper);
        words[table_index(USER_ENTRY, 39)] = pdpt.start() | branch;
        let root = write(root, &words)?;
        words.fill(0);
        words[table_index(USER_ENTRY, 30)] = directory.start() | branch;
        let pdpt = write(pdpt, &words)?;
        words.fill(0);
        words[table_index(USER_ENTRY, 21)] = leaf.start() | branch;
        let directory = write(directory, &words)?;
        words.fill(0);
        words[table_index(USER_ENTRY, 12)] = self.user_code | PRESENT | USER;
        words[table_index(USER_STACK, 12)] = stack.start() | branch | NO_EXECUTE;
        let leaf = write(leaf, &words)?;
        words.fill(0);
        let stack = write(stack, &words)?;
        Ok(TaskAddressSpace {
            tables: [root, pdpt, directory, leaf],
            stack,
        })
    }

    pub fn rebuild(
        &self,
        window: &mut FrameWindow,
        frames: [PhysicalFrame; TASK_OWNED_FRAMES],
    ) -> Result<TaskAddressSpace, &'static str> {
        self.build(frames, |frame, words| {
            let mut mapped = WindowFrame::new(frame);
            window.with_frame(&mut mapped, |page| {
                for (index, &word) in words.iter().enumerate().filter(|(_, word)| **word != 0) {
                    page.write_word(index, word)?;
                }
                Ok(())
            })??;
            Ok(mapped.into_physical())
        })
    }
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
        let emergency = double_fault_stack();
        let end = (&raw const __nova_kernel_end).addr() as u64;
        let guard = emergency
            .start
            .checked_sub(FRAME_SIZE)
            .ok_or("invalid double-fault guard address")?;
        let length = end
            .checked_sub(start)
            .ok_or("invalid linked kernel range")?;
        if start >> 47 != 0x1ffff
            || end.checked_sub(emergency.end) != Some(FRAME_SIZE)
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
            (data, guard, WRITE | NO_EXECUTE),
            (emergency.start, emergency.end, WRITE | NO_EXECUTE),
        ] {
            if first >= end || !(first | end).is_multiple_of(FRAME_SIZE) {
                return Err("unusable linked section bounds");
            }
            for address in (first..end).step_by(FRAME_SIZE as usize) {
                builder.map(root, address, kernel.start + (address - start), flags)?;
            }
        }
        let window_table = builder.leaf_table(root, WINDOW_TABLE_ADDRESS, 0)?;
        builder.map(
            root,
            WINDOW_TABLE_ADDRESS,
            window_table.physical,
            WRITE | NO_EXECUTE,
        )?;
        let user_image = kernel.start + (emergency.end - start);
        if user_image & !ADDRESS_MASK != 0 {
            return Err("unsupported linked user physical address");
        }
        let mut template = TaskTemplate {
            upper: [0; 256],
            user_code: user_image,
        };
        // SAFETY: The initialized bootstrap root has 512 words and is still directly mapped.
        unsafe {
            ptr::copy_nonoverlapping(root.entries.add(256), template.upper.as_mut_ptr(), 256);
        }
        let tasks = [
            builder.task_address_space(&template)?,
            builder.task_address_space(&template)?,
        ];
        Ok(Self {
            root: root.physical,
            tasks,
            template,
            loader_alias: root.entries.addr() as u64,
            used_frames: builder.used_frames,
        })
    }

    pub fn root(&self) -> u64 {
        self.root
    }

    /// # Safety
    /// Call on the BSP after switching to this root. Keep interrupts masked
    /// and the root active through each frame-window operation.
    pub unsafe fn activate(
        self,
    ) -> Result<(FrameWindow, [TaskAddressSpace; TASK_COUNT], TaskTemplate), &'static str> {
        // SAFETY: The BSP is at ring zero with PCID disabled.
        if unsafe { x86::active_root() } != self.root {
            return Err("frame window belongs to a different address space");
        }
        Ok((
            FrameWindow {
                root: self.root,
                _local: PhantomData,
            },
            self.tasks,
            self.template,
        ))
    }
}

/// The owning handle for a frame accessed through the kernel's scratch page.
pub struct WindowFrame {
    physical: PhysicalFrame,
    initialized: bool,
}

impl WindowFrame {
    pub fn new(physical: PhysicalFrame) -> Self {
        Self {
            physical,
            initialized: false,
        }
    }

    pub fn start(&self) -> u64 {
        self.physical.start()
    }

    pub fn into_physical(self) -> PhysicalFrame {
        self.physical
    }

    /// # Safety
    /// Every word of the frame must already be initialized and safe to read.
    pub unsafe fn from_initialized(physical: PhysicalFrame) -> Self {
        Self {
            physical,
            initialized: true,
        }
    }
}

/// Exclusive access to the single supervisor-only, writable, NX scratch page.
pub struct FrameWindow {
    root: u64,
    _local: PhantomData<*mut ()>,
}

impl FrameWindow {
    pub fn with_frame<T>(
        &mut self,
        frame: &mut WindowFrame,
        operation: impl FnOnce(&mut MappedFrame<'_>) -> T,
    ) -> Result<T, &'static str> {
        // SAFETY: The BSP is at ring zero with PCID disabled.
        if unsafe { x86::active_root() } != self.root {
            return Err("scratch page requires the bootstrap kernel root");
        }
        let physical = frame.start();
        if physical & !ADDRESS_MASK != 0 {
            return Err("unsupported scratch-frame physical address");
        }
        // SAFETY: Activation verified this root and self owns its scratch PTE.
        if unsafe { window_entry().read_volatile() } & PRESENT != 0 {
            return Err("scratch page is already mapped");
        }
        self.set_entry(physical | PRESENT | WRITE | NO_EXECUTE);
        let mut mapped = MappedFrame { window: self };
        if !frame.initialized {
            let words = ptr::with_exposed_provenance_mut::<u64>(FRAME_WINDOW_ADDRESS as usize);
            // SAFETY: This mapping covers the entire owned frame, and the scratch PTE is writable.
            unsafe { words.write_bytes(0, FRAME_WORDS) };
            frame.initialized = true;
        }
        Ok(operation(&mut mapped))
    }

    fn set_entry(&mut self, value: u64) {
        // SAFETY: The active control page maps its own leaf table. This aligned PTE
        // is only updated by the BSP, and the flush covers the scratch address.
        unsafe {
            window_entry().write_volatile(value);
            x86::invalidate_page(FRAME_WINDOW_ADDRESS);
        }
    }
}

fn window_entry() -> *mut u64 {
    let table = ptr::with_exposed_provenance_mut::<u64>(WINDOW_TABLE_ADDRESS as usize);
    table.wrapping_add(1)
}

pub struct MappedFrame<'a> {
    window: &'a mut FrameWindow,
}

impl MappedFrame<'_> {
    fn word(index: usize) -> Result<*mut u64, &'static str> {
        if index >= FRAME_WORDS {
            return Err("word is outside the scratch page");
        }
        let start = ptr::with_exposed_provenance_mut::<u64>(FRAME_WINDOW_ADDRESS as usize);
        Ok(start.wrapping_add(index))
    }

    pub fn read_word(&self, index: usize) -> Result<u64, &'static str> {
        // SAFETY: The frame was initialized before the callback and this word is in bounds.
        Ok(unsafe { Self::word(index)?.read_volatile() })
    }

    pub fn write_word(&mut self, index: usize, value: u64) -> Result<(), &'static str> {
        // SAFETY: This live exclusive mapping is writable and the word is in bounds.
        unsafe { Self::word(index)?.write_volatile(value) };
        Ok(())
    }
}

impl Drop for MappedFrame<'_> {
    fn drop(&mut self) {
        self.window.set_entry(0);
    }
}

#[derive(Clone, Copy)]
struct Table {
    physical: u64,
    entries: *mut u64,
}

impl Table {
    fn slot(self, address: u64, shift: u32) -> *mut u64 {
        self.entries.wrapping_add(table_index(address, shift))
    }

    fn install(
        self,
        address: u64,
        shift: u32,
        physical: u64,
        flags: u64,
    ) -> Result<(), &'static str> {
        if physical & !ADDRESS_MASK != 0 {
            return Err("unsupported mapped physical address");
        }
        let slot = self.slot(address, shift);
        // SAFETY: The initialized slot belongs to the bootstrap builder and is in bounds.
        unsafe {
            if slot.read() & PRESENT != 0 {
                return Err("overlapping virtual pages");
            }
            slot.write(physical | PRESENT | flags);
        }
        Ok(())
    }
}

fn table_index(address: u64, shift: u32) -> usize {
    ((address >> shift) & 511) as usize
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

    fn new_zeroed_frame(&mut self) -> Result<PhysicalFrame, &'static str> {
        let frame = self.allocate_frame()?;
        let backing = self.table(frame.start())?;
        // SAFETY: The allocator just assigned this entire mapped frame to the builder.
        unsafe { backing.entries.write_bytes(0, 512) };
        Ok(frame)
    }

    fn new_table(&mut self) -> Result<Table, &'static str> {
        let frame = self.new_zeroed_frame()?;
        self.used_frames += 1;
        self.table(frame.start())
    }

    fn task_address_space(
        &mut self,
        template: &TaskTemplate,
    ) -> Result<TaskAddressSpace, &'static str> {
        let frames = [
            self.allocate_frame()?,
            self.allocate_frame()?,
            self.allocate_frame()?,
            self.allocate_frame()?,
            self.allocate_frame()?,
        ];
        self.used_frames += TASK_TABLE_FRAMES as u64;
        template.build(frames, |frame, words| {
            let mapped = self.table(frame.start())?;
            // SAFETY: Each unique allocated frame is directly mapped and has FRAME_WORDS slots.
            unsafe { ptr::copy_nonoverlapping(words.as_ptr(), mapped.entries, FRAME_WORDS) };
            Ok(frame)
        })
    }

    fn allocate_frame(&mut self) -> Result<PhysicalFrame, &'static str> {
        self.allocator
            .allocate()
            .ok_or("out of address-space frames")
    }

    fn map(
        &mut self,
        root: Table,
        address: u64,
        physical: u64,
        flags: u64,
    ) -> Result<(), &'static str> {
        self.leaf_table(root, address, flags & USER)?
            .install(address, 12, physical, flags)
    }

    fn leaf_table(
        &mut self,
        mut table: Table,
        address: u64,
        user: u64,
    ) -> Result<Table, &'static str> {
        for shift in [39, 30, 21] {
            let slot = table.slot(address, shift);
            // SAFETY: The table is initialized and slot() masks the index to 512 entries.
            let entry = unsafe { slot.read() };
            table = if entry & PRESENT == 0 {
                let child = self.new_table()?;
                // SAFETY: This initialized parent slot is exclusively owned by the builder.
                unsafe { slot.write(child.physical | PRESENT | WRITE | user) };
                child
            } else {
                if entry & USER != user {
                    return Err("user and supervisor mapping branches overlap");
                }
                // The builder only installs pointers to its own child tables at these levels.
                self.table(entry & ADDRESS_MASK)?
            };
        }
        Ok(table)
    }
}
