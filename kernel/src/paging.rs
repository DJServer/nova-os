use core::{
    marker::PhantomData,
    mem::size_of,
    ops::Range,
    ptr,
    sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering},
};
#[cfg(feature = "serial-console")]
use nova_abi::buffers;
#[cfg(feature = "serial-console")]
use nova_abi::display;
use nova_abi::{
    FRAME_SIZE, FrameAllocator, PhysicalFrame,
    args::InitialStack,
    elf::{MAX_IMAGE_PAGES, MAX_SEGMENTS, Permission, USER_END, UserElf},
    smp::Residency,
    user,
};
use nova_boot::BootFramebuffer;
use nova_hal::x86;

const PRESENT: u64 = 1;
const WRITE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
// PAT index 3 selects uncacheable memory in the Limine x86 handoff.
const UNCACHEABLE: u64 = (1 << 3) | (1 << 4);
const ACCESSED: u64 = 1 << 5;
const DIRTY: u64 = 1 << 6;
const NO_EXECUTE: u64 = 1 << 63;
/// A directory or PDPT entry that maps a large page instead of a table.
#[cfg(feature = "serial-console")]
const LARGE_PAGE: u64 = 1 << 7;
/// A 4 KiB leaf's cache-type bits: PWT, PCD and PAT.
#[cfg(feature = "serial-console")]
const CACHE_TYPE: u64 = (1 << 3) | (1 << 4) | (1 << 7);
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
const FRAMEBUFFER_ADDRESS: u64 = 0xffff_fe80_0000_0000;
pub const LOCAL_APIC_ADDRESS: usize = 0xffff_fe00_0000_0000;
const WINDOW_TABLE_ADDRESS: u64 = 0xffff_ff00_0000_0000;
pub const FRAME_WINDOW_ADDRESS: u64 = WINDOW_TABLE_ADDRESS + FRAME_SIZE;
pub(crate) const SHARED_PROBE_ADDRESS: u64 = WINDOW_TABLE_ADDRESS + 2 * FRAME_SIZE;
/// Kernel object memory: one page per object slot (ADR 0099). The region has
/// its own top-level entry, which every task root copies with the rest of
/// the kernel half, so a page mapped later is visible in every address space.
// Set once by the BSP before any object is reachable, to the units of the
// immutable layout. Every record address starts here, dozens of times in
// one system call, so readers must not derive it from the frame count again.
static OBJECT_UNITS: AtomicU64 = AtomicU64::new(0);
#[inline]
pub fn object_layout() -> nova_abi::objects::Layout {
    nova_abi::objects::Layout::from_units(OBJECT_UNITS.load(Ordering::Acquire))
}
const OBJECT_REGION_ADDRESS: u64 = 0xffff_fd00_0000_0000;
/// Storage that extends the allocator's recycled-frame stack, one address
/// word per usable frame (ADR 0102). It has its own top-level entry, so
/// every task root shares it through the copied kernel half.
const RECYCLED_STORAGE_ADDRESS: u64 = 0xffff_fc00_0000_0000;
/// AP kernel stacks (ADR 0108). The private root maps the stack pages of
/// each AP the loader reported, from frames it allocates for them, and
/// leaves every guard page absent. Task roots share the region through the
/// copied kernel half.
pub const AP_STACK_ADDRESS: u64 = 0xffff_fc80_0000_0000;

/// The region's leaf tables, mapped after the window's own entries so that
/// the BSP writes object entries directly.
const OBJECT_TABLES_ADDRESS: u64 = WINDOW_TABLE_ADDRESS + 3 * FRAME_SIZE;
pub fn framebuffer_virtual(physical: u64) -> u64 {
    FRAMEBUFFER_ADDRESS + (physical & (FRAME_SIZE - 1))
}

pub const FRAME_WORDS: usize = FRAME_SIZE as usize / size_of::<u64>();
const PAGE_BYTES: usize = FRAME_SIZE as usize;
const LEAF_SPAN: u64 = user::SMALL_PAGE_TABLE_SPAN;
const DIRECTORY_SPAN: u64 = 1 << 30;
const MAX_DIRECTORIES: usize = (USER_END / DIRECTORY_SPAN) as usize;
// A segment's image pages are shorter than one leaf span, so they touch at
// most two leaves: those of its first and last image page. Its last page's
// leaf is the third. The leaves between hold only zero-filled pages and
// belong to the segment's zero tail (ADR 0107).
const MAX_LEAVES: usize = 3 * MAX_SEGMENTS + 1;
const _: () = assert!(MAX_IMAGE_PAGES as u64 * FRAME_SIZE < LEAF_SPAN);
/// The frames of a task's image, tables and stack. The heap's and the zero
/// tails' pages and tables are not among them: only their page table
/// entries record them (ADR 0106, ADR 0107).
pub const MAX_TASK_FRAMES: usize = 2 + MAX_DIRECTORIES + MAX_LEAVES + MAX_IMAGE_PAGES + 1;
/// A leaf entry bit, ignored by the CPU, that marks a leaf table a zero
/// tail allocated and owns, as opposed to one of the listed tables.
const OWNED_TABLE: u64 = 1 << 9;
/// The heap region's entry in a task's PDPT.
const HEAP_DIRECTORY_INDEX: usize = (user::HEAP_BASE / DIRECTORY_SPAN) as usize;
const _: () = assert!(
    user::HEAP_BASE.is_multiple_of(DIRECTORY_SPAN)
        && user::HEAP_REGION_PAGES as u64 * FRAME_SIZE == DIRECTORY_SPAN
        && user::HEAP_BASE + DIRECTORY_SPAN <= USER_END
);

/// The directory and leaf tables a heap of `pages` pages needs.
const fn heap_tables(pages: usize) -> usize {
    if pages == 0 {
        0
    } else {
        1 + pages.div_ceil(512)
    }
}
pub type TaskFrames = [Option<PhysicalFrame>; MAX_TASK_FRAMES];

unsafe extern "C" {
    static __nova_kernel_start: u8;
    static __nova_text_start: u8;
    static __nova_rodata_start: u8;
    static __nova_data_start: u8;
    static __nova_kernel_stack_guard: u8;
    static __nova_kernel_stack_bottom: u8;
    static __nova_kernel_stack_top: u8;
    static __nova_double_fault_stack_bottom: u8;
    static __nova_double_fault_stack_top: u8;
    static __nova_kernel_end: u8;
}

/// The BSP's kernel stack. The page below it is an unmapped guard.
pub fn kernel_stack() -> Range<u64> {
    let bottom = (&raw const __nova_kernel_stack_bottom).addr() as u64;
    let top = (&raw const __nova_kernel_stack_top).addr() as u64;
    bottom..top
}

pub fn double_fault_stack() -> Range<u64> {
    let bottom = (&raw const __nova_double_fault_stack_bottom).addr() as u64;
    let top = (&raw const __nova_double_fault_stack_top).addr() as u64;
    bottom..top
}

#[cfg(feature = "serial-console")]
pub fn kernel_data_physical(kernel: &Range<u64>, address: u64, size: usize) -> Option<u64> {
    let start = (&raw const __nova_kernel_start).addr() as u64;
    let data = (&raw const __nova_data_start).addr() as u64;
    let guard = double_fault_stack().start.checked_sub(FRAME_SIZE)?;
    if address < data || address.checked_add(size as u64)? > guard {
        return None;
    }
    let physical = kernel.start.checked_add(address.checked_sub(start)?)?;
    (physical.checked_add(size as u64)? <= kernel.end).then_some(physical)
}

pub struct KernelPageTables {
    root: u64,
    upper: [u64; 256],
    pub loader_alias: u64,
    pub used_frames: u64,
    /// Zeroed pages mapped at the recycled-frame storage address, issued by
    /// the allocator during the build after or among the table frames.
    pub recycled_pages: u64,
    /// User-accessible tables that map the framebuffer for a display grant.
    #[cfg(feature = "serial-console")]
    pub display: Option<DisplayMapping>,
}

/// The framebuffer as a display-granted task sees it. The kernel builds the
/// tables once at boot and owns them for the kernel's lifetime: a grant only
/// copies `entry` into one slot of the task's root, and retirement scrubs the
/// root, so no task frame refers to them and no grant allocates. See ADR 0085.
#[cfg(feature = "serial-console")]
#[derive(Clone, Copy)]
pub struct DisplayMapping {
    /// The top-level entry that points to the user framebuffer tables.
    entry: u64,
    /// User address of the first pixel.
    pub address: u64,
    /// The packed framebuffer layout.
    pub description: u64,
}

enum Clock {
    Private(ExecutionClock),
    Published(&'static ExecutionClock),
}

impl Clock {
    fn get(&self) -> &ExecutionClock {
        match self {
            Self::Private(clock) => clock,
            Self::Published(clock) => clock,
        }
    }
}

pub(crate) struct ExecutionClock {
    /// Scheduling hint only. The execution owner records a timer or
    /// voluntary yield. Parking and slot reuse clear it under lifecycle
    /// ownership. Never used to infer authority, accounting or liveness.
    preempted: AtomicBool,
    /// The TSC when the execution owner claimed the task, zero if the claim
    /// was not timed. Only the owner writes it, between its claim and its
    /// release (ADR 0121).
    claimed: AtomicU64,
    /// TSC cycles charged to the task at its releases. Only the owner adds
    /// to it; the residency's release publishes each add.
    cycles: AtomicU64,
    /// The task's domain slot for the period counters, or
    /// `cputime::NO_DOMAIN`. Set under the kernel lock when the task is
    /// queued, read at releases (ADR 0122).
    domain: AtomicU16,
}

impl ExecutionClock {
    pub(crate) const fn new() -> Self {
        Self {
            preempted: AtomicBool::new(false),
            claimed: AtomicU64::new(0),
            cycles: AtomicU64::new(0),
            domain: AtomicU16::new(crate::cputime::NO_DOMAIN),
        }
    }

    fn charge(&self, cpu: usize) {
        let claimed = self.claimed.load(Ordering::Relaxed);
        if claimed == 0 {
            return;
        }
        let now = crate::cputime::now();
        let cycles = now.saturating_sub(claimed);
        self.claimed.store(now, Ordering::Relaxed);
        self.cycles.fetch_add(cycles, Ordering::Relaxed);
        crate::cputime::charge(cpu, cycles);
        crate::cputime::charge_domain(cpu, self.domain.load(Ordering::Relaxed), cycles);
    }
}

/// Only for the current user trap or a newly parked slot.
pub(crate) fn note_preemption(slot: usize, timer: bool) {
    crate::scheduler_storage::clock(slot)
        .preempted
        .store(timer, Ordering::Relaxed);
}

pub(crate) fn was_preempted(slot: usize) -> bool {
    crate::scheduler_storage::clock(slot)
        .preempted
        .load(Ordering::Relaxed)
}

/// The domain slot of queued task `slot`, as its address space reports it.
/// The permanent clock row spares the scheduler a visit to the page of every
/// task it compares. The slot's queue membership keeps its occupant live.
pub(crate) fn queued_domain(slot: usize) -> u16 {
    crate::scheduler_storage::clock(slot)
        .domain
        .load(Ordering::Relaxed)
}

/// The current BSP execution claim stabilizes the clock and its payer.
#[cfg(feature = "serial-console")]
pub(crate) fn ordinary_bsp(slot: usize) -> bool {
    let clock = crate::scheduler_storage::clock(slot);
    crate::cputime::ordinary_path(clock.domain.load(Ordering::Relaxed))
}

/// Called only for the active BSP user trap with IF masked. Its claim
/// keeps the domain live. A period closing concurrently is serialized
/// with the charge by the same ledger used for AP execution.
pub(crate) fn renew_bsp(slot: usize) -> bool {
    let clock = crate::scheduler_storage::clock(slot);
    let domain = clock.domain.load(Ordering::Relaxed);
    if !crate::cputime::can_renew(domain, true) {
        return false;
    }
    assert_ne!(clock.claimed.load(Ordering::Relaxed), 0);
    clock.charge(crate::tasks::BOOTSTRAP_CPU_SLOT);
    // Recheck the deadline after charging, including across ledger waits.
    crate::cputime::can_renew(domain, true) && !crate::cputime::over_limit(domain, 0)
}

pub struct TaskAddressSpace {
    frames: TaskFrames,
    residency: Residency,
    clock: Clock,
    stack: usize,
    data: Option<usize>,
    heap: Heap,
    zero: ZeroTails,
    /// The stack's leaf table, which also holds the shared-buffer window.
    #[cfg(feature = "serial-console")]
    stack_leaf: usize,
    /// The shared-buffer window, in the heap's leaf table, if the image left room.
    #[cfg(feature = "serial-console")]
    shared_base: Option<u64>,
    #[cfg(feature = "serial-console")]
    shared: buffers::Window,
    pub entry: u64,
}

impl TaskAddressSpace {
    /// Attach before publication, after any previous occupant retired.
    pub(crate) fn in_slot(mut self, slot: usize) -> Self {
        let clock = crate::scheduler_storage::clock(slot);
        assert_eq!(clock.claimed.load(Ordering::Relaxed), 0);
        clock.preempted.store(false, Ordering::Relaxed);
        clock.cycles.store(0, Ordering::Relaxed);
        clock
            .domain
            .store(crate::cputime::NO_DOMAIN, Ordering::Relaxed);
        self.clock = Clock::Published(clock);
        self
    }

    pub fn root(&self) -> u64 {
        frame_address(&self.frames, 0)
    }

    /// Claim the task's execution for CPU `cpu`, the caller, and start
    /// timing it (ADR 0121).
    pub(crate) fn claim_execution(&self, cpu: usize) -> bool {
        self.claim_at(cpu, crate::cputime::now())
    }

    /// A BSP replacement uses this same boundary for the outgoing charge.
    pub(crate) fn claim_at(&self, cpu: usize, boundary: u64) -> bool {
        let claimed = self.residency.claim_execution(cpu);
        if claimed {
            self.clock.get().claimed.store(boundary, Ordering::Relaxed);
        }
        claimed
    }

    /// Release CPU `cpu`'s execution of the task and charge the task and
    /// the CPU the cycles since the claim.
    pub(crate) fn release_execution(&self, cpu: usize) -> bool {
        self.release_at(cpu, crate::cputime::now())
    }

    /// Delay publication until after unpin, but stop billing at the handoff.
    pub(crate) fn release_at(&self, cpu: usize, boundary: u64) -> bool {
        if self.residency.execution_cpu() == Some(cpu) {
            let claimed = self.clock.get().claimed.swap(0, Ordering::Relaxed);
            if claimed != 0 {
                let cycles = boundary.saturating_sub(claimed);
                self.clock.get().cycles.fetch_add(cycles, Ordering::Relaxed);
                crate::cputime::charge(cpu, cycles);
                crate::cputime::charge_domain(
                    cpu,
                    self.clock.get().domain.load(Ordering::Relaxed),
                    cycles,
                );
            }
        }
        self.residency.release_execution(cpu)
    }

    /// Charge the task the cycles since CPU `cpu`, the caller and its
    /// execution owner, claimed it or last charged it, and keep the claim:
    /// the period counters then hold its time at every tick (ADR 0122).
    pub(crate) fn charge_running(&self, cpu: usize) {
        if self.residency.execution_cpu() != Some(cpu) {
            return;
        }
        self.clock.get().charge(cpu);
    }

    /// Exclude only time halted in a synchronous console gate. Execution
    /// ownership stays on the BSP. No user timer handler can switch this
    /// claim while the CPU is in the ring-zero interrupt return path.
    #[cfg(feature = "serial-console")]
    pub(crate) fn exclude_halt(&self, cpu: usize, cycles: u64) {
        assert_eq!(self.residency.execution_cpu(), Some(cpu));
        let start = self.clock.get().claimed.load(Ordering::Relaxed);
        if start != 0 {
            self.clock
                .get()
                .claimed
                .store(start.saturating_add(cycles), Ordering::Relaxed);
        }
    }

    /// The TSC cycles the task was charged up to its last release.
    pub(crate) fn cycles(&self) -> u64 {
        self.clock.get().cycles.load(Ordering::Relaxed)
    }

    #[cfg(feature = "serial-console")]
    /// Record the task's domain slot for the period counters.
    pub(crate) fn set_domain(&self, domain: u16) {
        self.clock.get().domain.store(domain, Ordering::Relaxed);
    }

    /// Whether the task's domain or one above it reached its CPU limit,
    /// counting the cycles since a claim that was not released yet.
    pub(crate) fn over_cpu_limit(&self) -> bool {
        let claimed = self.clock.get().claimed.load(Ordering::Relaxed);
        let running = if claimed == 0 {
            0
        } else {
            crate::cputime::now().saturating_sub(claimed)
        };
        crate::cputime::over_limit(self.clock.get().domain.load(Ordering::Relaxed), running)
    }

    /// The task's domain slot for the period counters, or
    /// `cputime::NO_DOMAIN` before it was first queued.
    pub(crate) fn cpu_domain(&self) -> u16 {
        self.clock.get().domain.load(Ordering::Relaxed)
    }

    /// Whether the task's domain or one above it has guaranteed CPU time
    /// left this period (ADR 0123).
    pub(crate) fn cpu_entitled(&self) -> bool {
        crate::cputime::entitled(self.clock.get().domain.load(Ordering::Relaxed))
    }

    pub(crate) fn execution_cpu(&self) -> Option<usize> {
        self.residency.execution_cpu()
    }

    pub(crate) fn pin_on(&self, cpu: usize) -> bool {
        self.residency.pin(cpu)
    }

    /// # Safety
    /// This CPU has switched away from the root and invalidated its local
    /// translations, or it held a reservation that never reached CR3.
    pub(crate) unsafe fn unpin_after_switch(&self, cpu: usize) -> bool {
        self.residency.unpin(cpu)
    }

    pub(crate) fn resident_cpus(&self) -> nova_abi::smp::CpuMask {
        self.residency.cpus()
    }

    /// Permanently close this root after its execution owner and pins leave.
    pub(crate) fn retire(&self) -> bool {
        self.residency.retire()
    }

    pub fn stack_frame(&self) -> u64 {
        frame_address(&self.frames, self.stack)
    }

    pub fn data_frame(&self) -> u64 {
        self.data
            .map_or(0, |index| frame_address(&self.frames, index))
    }

    pub fn initial_frame_count(&self) -> usize {
        self.stack + 1
    }

    /// The frames that growing the heap by `count` pages takes: the pages
    /// and the tables they add. None if the heap would leave its region.
    pub fn heap_growth(&self, count: u64) -> Option<u64> {
        let pages = self.heap.pages;
        let end = pages
            .checked_add(usize::try_from(count).ok()?)
            .filter(|&end| end <= user::HEAP_REGION_PAGES)?;
        Some((end - pages + heap_tables(end) - heap_tables(pages)) as u64)
    }

    /// Grow the heap by `count` zeroed pages and return the address of the
    /// first. Only the region bounds the heap; the caller admits the frames
    /// against the task's domain (ADR 0106).
    pub fn grow_heap(
        &mut self,
        count: u64,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
    ) -> Result<u64, u64> {
        self.heap_growth(count).ok_or(user::TASK_BAD_ARGUMENT)?;
        let start = self.heap.pages;
        let end = start + count as usize;
        let base = user::HEAP_BASE + start as u64 * FRAME_SIZE;
        if count == 0 {
            return Ok(base);
        }

        let _exclusive = self.residency.edit().ok_or(user::TASK_BUSY)?;
        let pdpt = self.frames[1].as_ref().expect("task PDPT");
        while self.heap.pages < end {
            if self.heap.map_page(pdpt, allocator, window).is_none() {
                // Return what this call mapped, so the heap is unchanged.
                self.heap.release(pdpt, start, allocator, window);
                return Err(user::TASK_NO_MEMORY);
            }
        }
        Ok(base)
    }

    pub fn shrink_heap(
        &mut self,
        count: u64,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
    ) -> Result<u64, u64> {
        let count = usize::try_from(count).map_err(|_| user::TASK_BAD_ARGUMENT)?;
        let end = self
            .heap
            .pages
            .checked_sub(count)
            .ok_or(user::TASK_BAD_ARGUMENT)?;
        let base = user::HEAP_BASE + end as u64 * FRAME_SIZE;
        if count == 0 {
            return Ok(base);
        }

        let _exclusive = self.residency.edit().ok_or(user::TASK_BUSY)?;
        let pdpt = self.frames[1].as_ref().expect("task PDPT");
        self.heap.release(pdpt, end, allocator, window);
        Ok(base)
    }

    /// Map frames that a shared buffer owns into this task's shared window and
    /// return their address. The task must not be resident on any CPU.
    #[cfg(feature = "serial-console")]
    pub fn map_shared(
        &mut self,
        window: &mut FrameWindow,
        frames: &[u64],
        writable: bool,
    ) -> Result<u64, u64> {
        let base = self.shared_base.ok_or(user::TASK_NO_MEMORY)?;
        let _exclusive = self.residency.edit().ok_or(user::TASK_BUSY)?;
        let first = self
            .shared
            .reserve(frames.len())
            .ok_or(user::TASK_NO_MEMORY)?;
        let address = base + first as u64 * FRAME_SIZE;
        let table = &mut self.frames[self.stack_leaf];
        if edit_leaf(
            window,
            table,
            address,
            frames,
            shared_flags(writable),
            LeafEdit::Map,
        )
        .is_err()
        {
            assert!(self.shared.release(first, frames.len()));
            return Err(user::TASK_INVALID_OPERATION);
        }
        Ok(address)
    }

    /// Install the display mapping in this inactive root. The root must not
    /// map anything at that slot yet. See ADR 0085.
    #[cfg(feature = "serial-console")]
    pub fn attach_display(
        &mut self,
        window: &mut FrameWindow,
        display: &DisplayMapping,
    ) -> Result<u64, u64> {
        let _exclusive = self.residency.edit().ok_or(user::TASK_BUSY)?;
        let frame = self.frames[0].take().expect("missing task root");
        // SAFETY: This frame is the initialized, owned root of the inactive
        // task. The scratch mapping must keep its other entries intact.
        let mut root = unsafe { WindowFrame::from_initialized(frame) };
        let result = window.with_frame(&mut root, |mapped| {
            let slot = display::DISPLAY_ROOT_INDEX;
            if mapped.read_word(slot)? != 0 {
                return Err("display slot already used");
            }
            mapped.write_word(slot, display.entry)
        });
        self.frames[0] = Some(root.into_physical());
        result
            .ok()
            .and_then(Result::ok)
            .map(|()| display.address)
            .ok_or(user::TASK_BUSY)
    }

    /// Remove a mapping that `map_shared` installed. Every entry must still
    /// map the same frame with the same rights. The caller reloads or
    /// abandons this root before the task runs again, which drops the old
    /// translations, and must keep the frames until then.
    #[cfg(feature = "serial-console")]
    pub fn unmap_shared(
        &mut self,
        window: &mut FrameWindow,
        address: u64,
        frames: &[u64],
        writable: bool,
    ) -> Result<(), u64> {
        let base = self.shared_base.ok_or(user::TASK_INVALID_OPERATION)?;
        let offset = address
            .checked_sub(base)
            .filter(|offset| offset.is_multiple_of(FRAME_SIZE))
            .ok_or(user::TASK_INVALID_OPERATION)?;
        let first =
            usize::try_from(offset / FRAME_SIZE).map_err(|_| user::TASK_INVALID_OPERATION)?;
        let _exclusive = self.residency.edit().ok_or(user::TASK_BUSY)?;
        let table = &mut self.frames[self.stack_leaf];
        edit_leaf(
            window,
            table,
            address,
            frames,
            shared_flags(writable),
            LeafEdit::Unmap,
        )
        .map_err(|_| user::TASK_INVALID_OPERATION)?;
        assert!(self.shared.release(first, frames.len()));
        Ok(())
    }

    /// Copy a spawn's argument line from anywhere in this task's memory, as
    /// any other system call packet (docs/adr/kernel-user-buffers.md). It
    /// once had to lie in the stack's top page, which a stack of more pages
    /// no longer keeps it in (docs/adr/kernel-task-pool.md).
    #[cfg(feature = "serial-console")]
    pub fn read_argument_line(
        &self,
        window: &mut FrameWindow,
        address: u64,
        bytes: &mut [u8],
    ) -> Result<(), u64> {
        if bytes.len() > nova_abi::args::MAX_ARGUMENT_BYTES {
            return Err(user::TASK_BAD_ARGUMENT);
        }
        if bytes.is_empty() {
            return Ok(());
        }
        let range = user::UserRange::new(address, bytes.len()).ok_or(user::TASK_BAD_ARGUMENT)?;
        self.read_user(window, range, bytes)
    }

    /// The physical frame that maps the user page at `page` in this task,
    /// if every level of the walk is present and user-accessible, and with
    /// `write` also writable. Large pages and leaves with a cache type other
    /// than write-back are refused: ordinary task memory has neither, and a
    /// copy through the write-back scratch window must not alias them.
    ///
    /// The caller holds the kernel lock under the bootstrap root, and this
    /// task is suspended in a system call or not running. The lock serializes
    /// every other change to these tables, so the frames found here stay
    /// mapped and allocated until the caller releases the lock.
    #[cfg(feature = "serial-console")]
    fn user_frame(&self, window: &mut FrameWindow, page: u64, write: bool) -> Result<u64, u64> {
        let required = PRESENT | USER | if write { WRITE } else { 0 };
        let mut table = self.root();
        for shift in [39, 30, 21, 12] {
            let index = ((page >> shift) & 511) as usize;
            let entry = window
                .map_frame(table, 0)
                .and_then(|frame| frame.read_word(index))
                .map_err(|_| user::TASK_BAD_ARGUMENT)?;
            let refused = if shift == 12 { CACHE_TYPE } else { LARGE_PAGE };
            if entry & required != required || entry & refused != 0 {
                return Err(user::TASK_BAD_ARGUMENT);
            }
            table = entry & ADDRESS_MASK;
        }
        Ok(table)
    }

    /// Check that the task could access every byte of `range` itself, and
    /// with `write` also store to it.
    #[cfg(feature = "serial-console")]
    pub fn check_user(
        &self,
        window: &mut FrameWindow,
        range: user::UserRange,
        write: bool,
    ) -> Result<(), u64> {
        range
            .pages()
            .try_for_each(|(page, _, _)| self.user_frame(window, page, write).map(drop))
    }

    /// Copy the task's bytes in `range` into `bytes`, which must be as long.
    #[cfg(feature = "serial-console")]
    pub fn read_user(
        &self,
        window: &mut FrameWindow,
        range: user::UserRange,
        bytes: &mut [u8],
    ) -> Result<(), u64> {
        if bytes.len() != range.len() {
            return Err(user::TASK_BAD_ARGUMENT);
        }
        let mut copied = 0;
        for (page, offset, length) in range.pages() {
            let frame = self.user_frame(window, page, false)?;
            window
                .map_frame(frame, 0)
                .and_then(|mapped| mapped.read_bytes(offset, &mut bytes[copied..copied + length]))
                .map_err(|_| user::TASK_BAD_ARGUMENT)?;
            copied += length;
        }
        Ok(())
    }

    /// Copy `bytes` into the task's `range`, which must be as long. The
    /// whole range is checked first, so a refusal writes nothing.
    #[cfg(feature = "serial-console")]
    pub fn write_user(
        &self,
        window: &mut FrameWindow,
        range: user::UserRange,
        bytes: &[u8],
    ) -> Result<(), u64> {
        if bytes.len() != range.len() {
            return Err(user::TASK_BAD_ARGUMENT);
        }
        self.check_user(window, range, true)?;
        let mut copied = 0;
        for (page, offset, length) in range.pages() {
            let frame = self.user_frame(window, page, true)?;
            window
                .map_frame(frame, WRITE)
                .and_then(|mut mapped| mapped.write_bytes(offset, &bytes[copied..copied + length]))
                .map_err(|_| user::TASK_BAD_ARGUMENT)?;
            copied += length;
        }
        Ok(())
    }

    #[cfg(feature = "serial-console")]
    pub fn allocated_frames(&self) -> usize {
        self.frames.iter().flatten().count() + self.unlisted_frames()
    }

    /// The heap's and the zero tails' pages and the tables that map them,
    /// which [`Self::reclaim_frames`] returns before the frames it lists.
    pub fn unlisted_frames(&self) -> usize {
        self.heap.pages + heap_tables(self.heap.pages) + self.zero.frames
    }

    pub(crate) fn reclaim_frames(
        mut self,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
    ) -> [Option<u64>; MAX_TASK_FRAMES] {
        assert!(self.residency.is_retired());
        // The heap goes first, so that the image, table and stack frames are
        // the last returned, as the reuse checks expect.
        let pdpt = self.frames[1].as_ref().expect("task PDPT");
        self.heap.release(pdpt, 0, allocator, window);
        self.zero.release(pdpt, allocator, window);
        let addresses = self
            .frames
            .each_ref()
            .map(|frame| frame.as_ref().map(PhysicalFrame::start));
        for frame in self.frames.into_iter().flatten() {
            let mut mapped = WindowFrame::new(frame);
            window
                .with_frame(&mut mapped, |_| ())
                .expect("scrub retired frame");
            // SAFETY: Retirement excluded every CPU pin, and the BSP's scratch
            // guard has removed its last alias before the frame returns.
            unsafe { allocator.release(mapped.into_physical()) }.expect("retired frame pool full");
        }
        addresses
    }
}

/// A task's heap: its pages from `user::HEAP_BASE` on and the tables that
/// map them. Only the page table entries record which frames these are
/// (ADR 0106).
struct Heap {
    /// The heap region's directory table, linked into the PDPT while the
    /// heap has a page. Its entries name the leaves, and theirs the pages.
    directory: Option<PhysicalFrame>,
    pages: usize,
}

impl Heap {
    /// Map one zeroed page at the heap's end, with the directory and leaf
    /// it needs. None if a frame is missing; nothing is then left half
    /// mapped. The caller holds the root's edit guard or retired it.
    fn map_page(
        &mut self,
        pdpt: &PhysicalFrame,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
    ) -> Option<()> {
        let page = self.pages;
        if self.directory.is_none() {
            let directory = zeroed_frame(allocator, window)?;
            write_entry(
                window,
                pdpt,
                HEAP_DIRECTORY_INDEX,
                0,
                directory.start() | BRANCH,
            );
            self.directory = Some(directory);
        }
        let directory = self.directory.as_ref().expect("linked heap directory");
        let new_leaf = page.is_multiple_of(512);
        let leaf = if new_leaf {
            let Some(leaf) = zeroed_frame(allocator, window) else {
                self.unlink_empty_directory(pdpt, allocator, window);
                return None;
            };
            write_entry(window, directory, page / 512, 0, leaf.start() | BRANCH);
            leaf
        } else {
            // SAFETY: The directory entry owns this leaf; the value is only
            // a name for it and is dropped without being released.
            unsafe { PhysicalFrame::from_owned(read_entry(window, directory, page / 512)) }
        };
        let Some(frame) = zeroed_frame(allocator, window) else {
            if new_leaf {
                write_entry(window, directory, page / 512, leaf.start() | BRANCH, 0);
                release_scrubbed_frame(allocator, window, leaf);
                self.unlink_empty_directory(pdpt, allocator, window);
            }
            return None;
        };
        // From here the leaf entry owns the page, and the directory the leaf.
        write_entry(window, &leaf, page % 512, 0, frame.start() | HEAP_FLAGS);
        self.pages += 1;
        Some(())
    }

    /// Unmap, scrub and return the heap's pages from page `end` on, last
    /// first, with every table they leave empty.
    fn release(
        &mut self,
        pdpt: &PhysicalFrame,
        end: usize,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
    ) {
        while self.pages > end {
            let page = self.pages - 1;
            let directory = self.directory.as_ref().expect("linked heap directory");
            // SAFETY: The directory entry owns this leaf. The value names it
            // until the leaf is released below or dropped unreleased.
            let leaf =
                unsafe { PhysicalFrame::from_owned(read_entry(window, directory, page / 512)) };
            let address = read_entry(window, &leaf, page % 512);
            write_entry(window, &leaf, page % 512, address | HEAP_FLAGS, 0);
            // SAFETY: The leaf entry that owned this page was just cleared.
            release_scrubbed_frame(allocator, window, unsafe {
                PhysicalFrame::from_owned(address)
            });
            if page.is_multiple_of(512) {
                write_entry(window, directory, page / 512, leaf.start() | BRANCH, 0);
                release_scrubbed_frame(allocator, window, leaf);
            }
            self.pages = page;
        }
        self.unlink_empty_directory(pdpt, allocator, window);
    }

    /// Unlink and return the heap directory once the heap has no page.
    fn unlink_empty_directory(
        &mut self,
        pdpt: &PhysicalFrame,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
    ) {
        if self.pages != 0 {
            return;
        }
        if let Some(directory) = self.directory.take() {
            write_entry(
                window,
                pdpt,
                HEAP_DIRECTORY_INDEX,
                directory.start() | BRANCH,
                0,
            );
            release_scrubbed_frame(allocator, window, directory);
        }
    }
}

/// The zero-filled tails of a task's writable segments: frames of the task's
/// own, mapped when the address space is built and recorded only in page
/// table entries, with every leaf that holds nothing else (ADR 0107).
struct ZeroTails {
    /// The first page of each tail and the pages mapped from it. The stack
    /// pages below its listed top page are the last tail
    /// (docs/adr/kernel-user-stack.md).
    tails: [(u64, usize); MAX_SEGMENTS + 1],
    count: usize,
    /// The pages and owned leaves mapped.
    frames: usize,
}

impl ZeroTails {
    const fn new() -> Self {
        Self {
            tails: [(0, 0); MAX_SEGMENTS + 1],
            count: 0,
            frames: 0,
        }
    }

    /// Map every zero-filled page of `elf`'s writable segments. None if a
    /// frame is missing; what was mapped stays recorded for [`Self::release`].
    /// The address space is not yet live.
    fn map(
        &mut self,
        elf: &UserElf<'_>,
        pdpt: &PhysicalFrame,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
    ) -> Option<()> {
        for segment in elf.segments().filter(|segment| segment.zero_pages() != 0) {
            let index = self.count;
            self.tails[index] = (segment.zero_base(), 0);
            self.count += 1;
            for _ in 0..segment.zero_pages() {
                self.map_page(index, pdpt, allocator, window)?;
            }
        }
        if let Some(extra) = elf.stack_pages.checked_sub(1).filter(|&extra| extra != 0) {
            let index = self.count;
            self.tails[index] = (user::stack_bottom(elf.stack_pages), 0);
            self.count += 1;
            for _ in 0..extra {
                self.map_page(index, pdpt, allocator, window)?;
            }
        }
        Some(())
    }

    /// Map the next page of tail `index`, with a new leaf if its leaf
    /// entry is empty. Nothing is left half mapped if a frame is missing.
    fn map_page(
        &mut self,
        index: usize,
        pdpt: &PhysicalFrame,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
    ) -> Option<()> {
        let (base, pages) = self.tails[index];
        let address = base + pages as u64 * FRAME_SIZE;
        let directory = tail_directory(window, pdpt, address);
        let slot = table_index(address, 21);
        let entry = read_raw_entry(window, &directory, slot);
        let new_leaf = entry == 0;
        let leaf = if new_leaf {
            let leaf = zeroed_frame(allocator, window)?;
            write_entry(
                window,
                &directory,
                slot,
                0,
                leaf.start() | BRANCH | OWNED_TABLE,
            );
            self.frames += 1;
            leaf
        } else {
            // SAFETY: The directory entry owns this leaf, a listed or an
            // owned one; the value is only a name and is never released.
            unsafe { PhysicalFrame::from_owned(entry & ADDRESS_MASK) }
        };
        let Some(frame) = zeroed_frame(allocator, window) else {
            if new_leaf {
                write_entry(
                    window,
                    &directory,
                    slot,
                    leaf.start() | BRANCH | OWNED_TABLE,
                    0,
                );
                release_scrubbed_frame(allocator, window, leaf);
                self.frames -= 1;
            }
            return None;
        };
        // From here the leaf entry owns the page.
        write_entry(
            window,
            &leaf,
            table_index(address, 12),
            0,
            frame.start() | HEAP_FLAGS,
        );
        self.tails[index].1 += 1;
        self.frames += 1;
        Some(())
    }

    /// Unmap, scrub and return every tail page, last first, with the leaves
    /// the tails own.
    fn release(
        &mut self,
        pdpt: &PhysicalFrame,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
    ) {
        while let Some(index) = self.count.checked_sub(1) {
            while let Some(page) = self.tails[index].1.checked_sub(1) {
                let address = self.tails[index].0 + page as u64 * FRAME_SIZE;
                let directory = tail_directory(window, pdpt, address);
                let slot = table_index(address, 21);
                let entry = read_raw_entry(window, &directory, slot) & !ACCESSED;
                // SAFETY: The directory entry owns this leaf. The value names
                // it until it is released below or dropped unreleased.
                let leaf = unsafe { PhysicalFrame::from_owned(entry & ADDRESS_MASK) };
                let page_slot = table_index(address, 12);
                let frame = read_entry(window, &leaf, page_slot);
                write_entry(window, &leaf, page_slot, frame | HEAP_FLAGS, 0);
                // SAFETY: The leaf entry that owned this page was just cleared.
                release_scrubbed_frame(allocator, window, unsafe {
                    PhysicalFrame::from_owned(frame)
                });
                self.frames -= 1;
                // An owned leaf holds pages of this tail alone and begins
                // at a leaf boundary, so it is empty once that page goes.
                if entry & OWNED_TABLE != 0 && address.is_multiple_of(LEAF_SPAN) {
                    write_entry(window, &directory, slot, entry, 0);
                    release_scrubbed_frame(allocator, window, leaf);
                    self.frames -= 1;
                }
                self.tails[index].1 = page;
            }
            self.count = index;
        }
        assert_eq!(self.frames, 0, "zero tail frames left mapped");
    }
}

/// The listed directory that maps `address` of a zero tail. A segment
/// lies in the lowest two directories or in the fourth, since it may not
/// overlap the heap's, so each directory it spans holds one of its listed
/// leaves.
fn tail_directory(window: &mut FrameWindow, pdpt: &PhysicalFrame, address: u64) -> PhysicalFrame {
    let directory = read_entry(window, pdpt, table_index(address, 30));
    assert_ne!(directory, 0, "a zero tail lies in a listed directory");
    // SAFETY: The PDPT entry owns this listed directory; the value is only a
    // name and is never released.
    unsafe { PhysicalFrame::from_owned(directory) }
}

/// Entry `index` of the initialized table `table`, flags included.
fn read_raw_entry(window: &mut FrameWindow, table: &PhysicalFrame, index: usize) -> u64 {
    // SAFETY: As in `read_entry`.
    let mut mapped =
        unsafe { WindowFrame::from_initialized(PhysicalFrame::from_owned(table.start())) };
    window
        .with_frame(&mut mapped, |page| page.read_word(index))
        .and_then(|word| word)
        .expect("readable table entry")
}

struct UserTables {
    directories: [u64; MAX_DIRECTORIES],
    directory_count: usize,
    leaves: [u64; MAX_LEAVES],
    leaf_count: usize,
}

impl UserTables {
    fn for_elf(elf: &UserElf<'_>) -> Self {
        let mut tables = Self {
            directories: [0; MAX_DIRECTORIES],
            directory_count: 0,
            leaves: [0; MAX_LEAVES],
            leaf_count: 0,
        };
        tables.add(user::STACK_BASE);
        // The whole stack region shares the top page's listed leaf.
        tables.add(user::stack_bottom(elf.stack_pages));
        for segment in elf.segments() {
            tables.add(segment.base);
            if let Some(last) = segment.image_pages().checked_sub(1) {
                tables.add(segment.base + last as u64 * FRAME_SIZE);
            }
            tables.add(segment.page_end() - FRAME_SIZE);
        }
        tables
    }

    /// The frames the zero tails of `elf` take: their pages, and every leaf
    /// their pages cover that is not listed.
    fn zero_frames(&self, elf: &UserElf<'_>) -> usize {
        let leaves = &self.leaves[..self.leaf_count];
        elf.segments()
            .filter(|segment| segment.zero_pages() != 0)
            .map(|segment| {
                let first = segment.zero_base() & !(LEAF_SPAN - 1);
                let owned = (first..segment.page_end())
                    .step_by(LEAF_SPAN as usize)
                    .filter(|leaf| !leaves.contains(leaf))
                    .count();
                segment.zero_pages() + owned
            })
            .sum::<usize>()
            // The stack pages below the listed top page, in a listed leaf.
            + (elf.stack_pages - 1)
    }

    fn add(&mut self, address: u64) {
        let directory = address & !(DIRECTORY_SPAN - 1);
        if !self.directories[..self.directory_count].contains(&directory) {
            self.directories[self.directory_count] = directory;
            self.directory_count += 1;
        }
        let leaf = address & !(LEAF_SPAN - 1);
        if !self.leaves[..self.leaf_count].contains(&leaf) {
            self.leaves[self.leaf_count] = leaf;
            self.leaf_count += 1;
        }
    }

    fn data_start(&self) -> usize {
        2 + self.directory_count + self.leaf_count
    }
}

pub struct TaskTemplate<'a> {
    upper: [u64; 256],
    shared: [Option<PhysicalFrame>; MAX_IMAGE_PAGES],
    elf: UserElf<'a>,
    tables: UserTables,
    writable_pages: usize,
    zero_frames: usize,
}

impl<'a> TaskTemplate<'a> {
    fn load(
        upper: [u64; 256],
        window: &mut FrameWindow,
        allocator: &mut FrameAllocator<'_>,
        elf: UserElf<'a>,
    ) -> Result<Self, &'static str> {
        let tables = UserTables::for_elf(&elf);
        let zero_frames = tables.zero_frames(&elf);
        let writable_pages = elf
            .segments()
            .filter(|s| s.permission == Permission::Write)
            .map(|segment| segment.image_pages())
            .sum::<usize>();
        let shared_pages = elf
            .segments()
            .map(|segment| segment.image_pages())
            .sum::<usize>()
            - writable_pages;
        let mut shared = [const { None }; MAX_IMAGE_PAGES];
        allocator
            .allocate_into(&mut shared[..shared_pages])
            .ok_or("out of shared ELF frames")?;
        let mut index = 0;
        for segment in elf.segments().filter(|s| s.permission != Permission::Write) {
            for page in 0..segment.pages() {
                if let Err(error) =
                    initialize_bytes(window, &mut shared[index], page_bytes(segment.bytes, page))
                {
                    release_unmapped(allocator, shared);
                    return Err(error);
                }
                index += 1;
            }
        }
        Ok(Self {
            upper,
            shared,
            elf,
            tables,
            writable_pages,
            zero_frames,
        })
    }

    #[cfg(feature = "serial-console")]
    pub fn allocate_disk(
        &self,
        window: &mut FrameWindow,
        allocator: &mut FrameAllocator<'_>,
        elf: UserElf<'_>,
        arguments: &InitialStack,
    ) -> Result<TaskAddressSpace, &'static str> {
        let mut template = TaskTemplate::load(self.upper, window, allocator, elf)?;
        match template.allocate_with_stack(allocator, window, Some(arguments)) {
            Ok(mut task) => {
                // The executable pages follow the private image; the heap
                // has its own region. Retirement owns both.
                let first = task.initial_frame_count();
                for (slot, frame) in task.frames[first..]
                    .iter_mut()
                    .zip(template.shared.iter_mut().filter_map(Option::take))
                {
                    *slot = Some(frame);
                }
                assert!(template.shared.iter().all(Option::is_none));
                Ok(task)
            }
            Err(error) => {
                release_unmapped(allocator, template.shared);
                Err(error)
            }
        }
    }

    /// The frames a task's address space takes from the allocator: those
    /// it lists and those of its zero tails.
    pub fn owned_frames(&self) -> usize {
        self.listed_frames() + self.zero_frames
    }

    /// The frames a task's address space lists: its tables, private image
    /// pages and stack.
    fn listed_frames(&self) -> usize {
        self.tables.data_start() + self.writable_pages + 1
    }

    pub fn allocate(
        &self,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
    ) -> Result<TaskAddressSpace, &'static str> {
        self.allocate_with_stack(allocator, window, None)
    }

    pub fn allocate_with_stack(
        &self,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
        arguments: Option<&InitialStack>,
    ) -> Result<TaskAddressSpace, &'static str> {
        let mut frames = [const { None }; MAX_TASK_FRAMES];
        allocator
            .allocate_into(&mut frames[..self.listed_frames()])
            .ok_or("out of address-space frames")?;
        self.rebuild(window, allocator, frames, arguments)
    }

    pub fn rebuild(
        &self,
        window: &mut FrameWindow,
        allocator: &mut FrameAllocator<'_>,
        mut frames: TaskFrames,
        arguments: Option<&InitialStack>,
    ) -> Result<TaskAddressSpace, &'static str> {
        let data_start = self.tables.data_start();
        let stack = data_start + self.writable_pages;
        if let Err(error) = self.initialize(window, &mut frames, stack, arguments) {
            release_unmapped(allocator, frames);
            return Err(error);
        }
        let mut zero = ZeroTails::new();
        let pdpt = frames[1].as_ref().expect("task PDPT");
        if zero.map(&self.elf, pdpt, allocator, window).is_none() {
            zero.release(pdpt, allocator, window);
            release_unmapped(allocator, frames);
            return Err("out of zero-filled frames");
        }
        assert_eq!(zero.frames, self.zero_frames);
        Ok(TaskAddressSpace {
            frames,
            residency: Residency::new(),
            clock: Clock::Private(ExecutionClock::new()),
            stack,
            data: (self.writable_pages != 0).then_some(data_start),
            heap: Heap {
                directory: None,
                pages: 0,
            },
            zero,
            // The stack was the first region recorded.
            #[cfg(feature = "serial-console")]
            stack_leaf: 2 + self.tables.directory_count,
            #[cfg(feature = "serial-console")]
            shared_base: self.elf.shared_base(),
            #[cfg(feature = "serial-console")]
            shared: buffers::Window::new(),
            entry: self.elf.entry,
        })
    }

    fn initialize(
        &self,
        window: &mut FrameWindow,
        frames: &mut TaskFrames,
        stack: usize,
        arguments: Option<&InitialStack>,
    ) -> Result<(), &'static str> {
        let mut writable = self.tables.data_start();
        for segment in self
            .elf
            .segments()
            .filter(|s| s.permission == Permission::Write)
        {
            for page in 0..segment.image_pages() {
                initialize_bytes(
                    window,
                    &mut frames[writable],
                    page_bytes(segment.bytes, page),
                )?;
                writable += 1;
            }
        }
        let (offset, bytes) = arguments.map_or((0, &[][..]), |args| (args.offset(), args.bytes()));
        initialize_bytes_at(window, &mut frames[stack], offset, bytes)?;

        let branch = PRESENT | WRITE | USER;
        let mut words = [0; FRAME_WORDS];
        words[256..].copy_from_slice(&self.upper);
        words[0] = frame_address(frames, 1) | branch;
        initialize_table(window, &mut frames[0], &words)?;

        let directories = &self.tables.directories[..self.tables.directory_count];
        let leaves = &self.tables.leaves[..self.tables.leaf_count];
        let leaf_start = 2 + directories.len();
        words.fill(0);
        for (index, &directory) in directories.iter().enumerate() {
            words[table_index(directory, 30)] = frame_address(frames, 2 + index) | branch;
        }
        initialize_table(window, &mut frames[1], &words)?;

        for (index, &directory) in directories.iter().enumerate() {
            words.fill(0);
            for (leaf_index, &leaf) in leaves.iter().enumerate() {
                if leaf & !(DIRECTORY_SPAN - 1) == directory {
                    words[table_index(leaf, 21)] =
                        frame_address(frames, leaf_start + leaf_index) | branch;
                }
            }
            initialize_table(window, &mut frames[2 + index], &words)?;
        }

        for (index, &leaf) in leaves.iter().enumerate() {
            words.fill(0);
            let mut writable = self.tables.data_start();
            let mut shared = 0;
            for segment in self.elf.segments() {
                let (backing, offset, flags) = match segment.permission {
                    Permission::Write => {
                        let offset = writable;
                        writable += segment.image_pages();
                        (&frames[..], offset, PRESENT | USER | WRITE | NO_EXECUTE)
                    }
                    Permission::Execute | Permission::ReadOnly => {
                        let offset = shared;
                        shared += segment.image_pages();
                        let nx = if segment.permission == Permission::ReadOnly {
                            NO_EXECUTE
                        } else {
                            0
                        };
                        (&self.shared[..], offset, PRESENT | USER | nx)
                    }
                };
                // The zero tail is mapped after the tables are built.
                let image_end = segment.base + segment.image_pages() as u64 * FRAME_SIZE;
                let first = segment.base.max(leaf);
                let end = image_end.min(leaf + LEAF_SPAN);
                for address in (first..end).step_by(PAGE_BYTES) {
                    let page = ((address - segment.base) / FRAME_SIZE) as usize;
                    words[table_index(address, 12)] = frame_address(backing, offset + page) | flags;
                }
            }
            if user::STACK_BASE & !(LEAF_SPAN - 1) == leaf {
                words[table_index(user::STACK_BASE, 12)] =
                    frame_address(frames, stack) | PRESENT | USER | WRITE | NO_EXECUTE;
            }
            initialize_table(window, &mut frames[leaf_start + index], &words)?;
        }
        Ok(())
    }
}

#[cfg(feature = "serial-console")]
enum LeafEdit {
    Map,
    Unmap,
}

const HEAP_FLAGS: u64 = PRESENT | USER | WRITE | NO_EXECUTE;

#[cfg(feature = "serial-console")]
fn shared_flags(writable: bool) -> u64 {
    if writable {
        PRESENT | USER | WRITE | NO_EXECUTE
    } else {
        PRESENT | USER | NO_EXECUTE
    }
}

/// Map or unmap consecutive pages of the stack's leaf table. `frames` holds
/// the physical address of each page, at most `buffers::MAX_PAGES` of them. Every
/// entry is checked before any changes.
#[cfg(feature = "serial-console")]
fn edit_leaf(
    window: &mut FrameWindow,
    slot: &mut Option<PhysicalFrame>,
    base: u64,
    frames: &[u64],
    flags: u64,
    edit: LeafEdit,
) -> Result<(), &'static str> {
    let frame = slot.take().expect("missing stack leaf table");
    // SAFETY: This frame is the initialized, owned leaf of the inactive task root.
    // The scratch mapping must retain the stack and any previously mapped pages.
    let mut table = unsafe { WindowFrame::from_initialized(frame) };
    let result = window.with_frame(&mut table, |mapped| {
        let first = table_index(base, 12);
        let mut replacement = [0; buffers::MAX_PAGES];
        let entries = &mut replacement[..frames.len()];
        for (index, entry) in entries.iter_mut().enumerate() {
            let actual = mapped.read_word(first + index)?;
            let mapping = frames[index] | flags;
            *entry = match edit {
                LeafEdit::Map if actual == 0 => mapping,
                // The CPU can set these bits after a user read or write.
                LeafEdit::Unmap if (actual & !(ACCESSED | DIRTY)) == mapping => 0,
                _ => return Err("unexpected leaf page entry"),
            };
        }
        // All entries were checked before changing any of them.
        for (index, &entry) in entries.iter().enumerate() {
            mapped
                .write_word(first + index, entry)
                .expect("validated leaf table index");
        }
        Ok(())
    });
    *slot = Some(table.into_physical());
    result?
}

/// Reserve and zero frames for a shared buffer. On failure, return any frames
/// already reserved to the allocator.
#[cfg(feature = "serial-console")]
pub(crate) fn allocate_zeroed(
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
    frames: &mut [Option<PhysicalFrame>],
) -> Result<(), u64> {
    allocator
        .allocate_into(frames)
        .ok_or(user::TASK_NO_MEMORY)?;
    let zeroed = frames
        .iter_mut()
        .try_for_each(|slot| initialize_bytes(window, slot, &[]));
    if zeroed.is_err() {
        release_unmapped(allocator, frames.iter_mut().map(Option::take));
        return Err(user::TASK_NO_MEMORY);
    }
    Ok(())
}

/// Scrub frames that no page table maps any more and return them.
///
/// # Safety
/// No live page table maps these frames, and every root that mapped them
/// was reloaded or retired since its entries were removed.
#[cfg(feature = "serial-console")]
pub(crate) unsafe fn release_scrubbed(
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
    frames: &mut [Option<PhysicalFrame>],
) {
    for slot in frames.iter_mut().filter(|slot| slot.is_some()) {
        // Mapping a frame through the scratch window for the first time clears it.
        initialize_bytes(window, slot, &[]).expect("scrub shared frame");
    }
    // Release in order, as task retirement does, so the last frame is reused first.
    release_unmapped(allocator, frames.iter_mut().map(Option::take));
}

fn frame_address(frames: &[Option<PhysicalFrame>], index: usize) -> u64 {
    frames[index].as_ref().expect("reserved frame").start()
}

fn release_unmapped(
    allocator: &mut FrameAllocator<'_>,
    frames: impl IntoIterator<Item = Option<PhysicalFrame>>,
) {
    for frame in frames.into_iter().flatten() {
        // SAFETY: No live mapping references these frames and all scratch guards have dropped.
        unsafe { allocator.release(frame) }.expect("unmapped frames exceed recycled pool");
    }
}

/// The flags of a user table entry that names a lower table.
const BRANCH: u64 = PRESENT | WRITE | USER;

/// Take one frame and zero it through the window.
fn zeroed_frame(
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
) -> Option<PhysicalFrame> {
    let mut slot = [None];
    allocator.allocate_into(&mut slot)?;
    if initialize_bytes(window, &mut slot[0], &[]).is_err() {
        release_unmapped(allocator, slot);
        return None;
    }
    slot[0].take()
}

/// Scrub a frame that no entry maps any more and return it.
fn release_scrubbed_frame(
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
    frame: PhysicalFrame,
) {
    let mut slot = Some(frame);
    // The frame was mapped through the window before, so the scrub cannot fail.
    initialize_bytes(window, &mut slot, &[]).expect("scrub detached frame");
    release_unmapped(allocator, [slot]);
}

/// The frame address in entry `index` of the initialized table `table`.
fn read_entry(window: &mut FrameWindow, table: &PhysicalFrame, index: usize) -> u64 {
    // SAFETY: The table is an initialized frame that the caller owns; this
    // second name for it lives only for the read and is never released.
    let mut mapped =
        unsafe { WindowFrame::from_initialized(PhysicalFrame::from_owned(table.start())) };
    window
        .with_frame(&mut mapped, |page| page.read_word(index))
        .and_then(|word| word)
        .expect("readable table entry")
        & ADDRESS_MASK
}

/// Replace entry `index` of the initialized table `table`, which must hold
/// `expected` apart from the accessed and dirty bits the CPU may set.
fn write_entry(
    window: &mut FrameWindow,
    table: &PhysicalFrame,
    index: usize,
    expected: u64,
    value: u64,
) {
    // SAFETY: As in `read_entry`; the caller owns the table and the frames
    // its entries name, and the task is not running on any CPU.
    let mut mapped =
        unsafe { WindowFrame::from_initialized(PhysicalFrame::from_owned(table.start())) };
    window
        .with_frame(&mut mapped, |page| {
            let actual = page.read_word(index)?;
            assert_eq!(
                actual & !(ACCESSED | DIRTY),
                expected,
                "unexpected table entry"
            );
            page.write_word(index, value)
        })
        .and_then(|written| written)
        .expect("writable table entry");
}

fn page_bytes(bytes: &[u8], page: usize) -> &[u8] {
    let start = (page * PAGE_BYTES).min(bytes.len());
    let end = (start + PAGE_BYTES).min(bytes.len());
    &bytes[start..end]
}

fn allocate_frame(allocator: &mut FrameAllocator<'_>) -> Result<PhysicalFrame, &'static str> {
    allocator.allocate().ok_or("out of address-space frames")
}

fn initialize_slot(
    window: &mut FrameWindow,
    slot: &mut Option<PhysicalFrame>,
    initialize: impl FnOnce(&mut MappedFrame<'_>) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let mut frame = WindowFrame::new(slot.take().expect("reserved frame"));
    let result = window.with_frame(&mut frame, initialize);
    *slot = Some(frame.into_physical());
    result?
}

fn initialize_table(
    window: &mut FrameWindow,
    slot: &mut Option<PhysicalFrame>,
    words: &[u64; FRAME_WORDS],
) -> Result<(), &'static str> {
    initialize_slot(window, slot, |page| {
        for (index, &word) in words.iter().enumerate().filter(|(_, word)| **word != 0) {
            page.write_word(index, word)?;
        }
        Ok(())
    })
}

fn initialize_bytes(
    window: &mut FrameWindow,
    slot: &mut Option<PhysicalFrame>,
    bytes: &[u8],
) -> Result<(), &'static str> {
    initialize_bytes_at(window, slot, 0, bytes)
}

fn initialize_bytes_at(
    window: &mut FrameWindow,
    slot: &mut Option<PhysicalFrame>,
    offset: usize,
    bytes: &[u8],
) -> Result<(), &'static str> {
    assert!(offset.is_multiple_of(size_of::<u64>()));
    let first = offset / size_of::<u64>();
    initialize_slot(window, slot, |page| {
        for (index, chunk) in bytes.chunks(size_of::<u64>()).enumerate() {
            let mut word = [0; size_of::<u64>()];
            word[..chunk.len()].copy_from_slice(chunk);
            page.write_word(first + index, u64::from_le_bytes(word))?;
        }
        Ok(())
    })
}

impl KernelPageTables {
    /// # Safety
    /// Limine's writable direct map must still cover each usable frame returned
    /// by the sole bootstrap allocator. The caller owns these frames exclusively.
    pub unsafe fn build(
        allocator: &mut FrameAllocator<'_>,
        kernel: &Range<u64>,
        direct_map: u64,
        framebuffer: Option<BootFramebuffer>,
        secondary_count: usize,
        local_apic: Option<u64>,
    ) -> Result<Self, &'static str> {
        let start = (&raw const __nova_kernel_start).addr() as u64;
        let text = (&raw const __nova_text_start).addr() as u64;
        let rodata = (&raw const __nova_rodata_start).addr() as u64;
        let data = (&raw const __nova_data_start).addr() as u64;
        let emergency = double_fault_stack();
        let stack = kernel_stack();
        let stack_guard = (&raw const __nova_kernel_stack_guard).addr() as u64;
        let end = (&raw const __nova_kernel_end).addr() as u64;
        let guard = emergency
            .start
            .checked_sub(FRAME_SIZE)
            .ok_or("invalid double-fault guard address")?;
        if stack_guard.checked_add(FRAME_SIZE) != Some(stack.start) || stack.end != guard {
            return Err("invalid kernel stack layout");
        }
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
            (data, stack_guard, WRITE | NO_EXECUTE),
            (stack.start, guard, WRITE | NO_EXECUTE),
            (emergency.start, emergency.end, WRITE | NO_EXECUTE),
        ] {
            if first >= end || !(first | end).is_multiple_of(FRAME_SIZE) {
                return Err("unusable linked section bounds");
            }
            for address in (first..end).step_by(FRAME_SIZE as usize) {
                builder.map(root, address, kernel.start + (address - start), flags)?;
            }
        }
        for index in 0..secondary_count {
            for address in crate::ap::stack_pages(index) {
                let frame = allocate_frame(builder.allocator)?;
                builder.map(root, address, frame.start(), WRITE | NO_EXECUTE)?;
            }
        }
        let window_table = builder.leaf_table(root, WINDOW_TABLE_ADDRESS, 0)?;
        builder.map(
            root,
            WINDOW_TABLE_ADDRESS,
            window_table.physical,
            WRITE | NO_EXECUTE,
        )?;
        let usable = builder.allocator.summary().usable_bytes / FRAME_SIZE;
        let layout = nova_abi::objects::Layout::for_frames(usable);
        let units = nova_abi::objects::Layout::for_frames(usable).units();
        assert_eq!(OBJECT_UNITS.swap(units, Ordering::Release), 0);
        if secondary_count != 0 {
            for address in crate::ap::loans::pages(layout.tasks()) {
                let frame = allocate_frame(builder.allocator)?;
                builder.map(root, address, frame.start(), WRITE | NO_EXECUTE)?;
            }
        }
        for table in 0..layout.tables() as u64 {
            let leaf = builder.leaf_table(root, OBJECT_REGION_ADDRESS + table * LEAF_SPAN, 0)?;
            builder.map(
                root,
                OBJECT_TABLES_ADDRESS + table * FRAME_SIZE,
                leaf.physical,
                WRITE | NO_EXECUTE,
            )?;
        }

        // Lifetime equals that of the shared kernel half, including when
        // a retiring task has released its record and APs are still active.
        for page in 0..crate::scheduler_storage::pages(layout) as u64 {
            let frame = builder.new_zeroed_frame()?;
            builder.map(
                root,
                crate::scheduler_storage::BASE + page * FRAME_SIZE,
                frame.start(),
                WRITE | NO_EXECUTE,
            )?;
        }
        let recycled_pages = nova_abi::recycled_storage_pages(usable);
        for page in 0..recycled_pages {
            let frame = builder.new_zeroed_frame()?;
            builder.map(
                root,
                RECYCLED_STORAGE_ADDRESS + page * FRAME_SIZE,
                frame.start(),
                WRITE | NO_EXECUTE,
            )?;
        }
        if let Some(framebuffer) = framebuffer {
            let pages = framebuffer
                .layout
                .page_range(framebuffer.physical)
                .ok_or("invalid framebuffer page range")?;
            for physical in pages.clone().step_by(PAGE_BYTES) {
                builder.map(
                    root,
                    FRAMEBUFFER_ADDRESS + (physical - pages.start),
                    physical,
                    WRITE | NO_EXECUTE | UNCACHEABLE,
                )?;
            }
        }
        #[cfg(feature = "serial-console")]
        let display = match framebuffer {
            Some(framebuffer) => display_tables(&mut builder, framebuffer)?,
            None => None,
        };
        if let Some(physical) = local_apic {
            builder.map(
                root,
                LOCAL_APIC_ADDRESS as u64,
                physical,
                WRITE | NO_EXECUTE | UNCACHEABLE,
            )?;
        }
        let mut upper = [0; 256];
        // SAFETY: The initialized bootstrap root has 512 words and is still directly mapped.
        unsafe {
            ptr::copy_nonoverlapping(root.entries.add(256), upper.as_mut_ptr(), 256);
        }
        Ok(Self {
            root: root.physical,
            upper,
            loader_alias: root.entries.addr() as u64,
            used_frames: builder.used_frames,
            recycled_pages,
            #[cfg(feature = "serial-console")]
            display,
        })
    }

    /// The recycled-frame storage that this root maps, as address words.
    ///
    /// # Safety
    /// Call once, on the BSP, with this root active. The words stay mapped
    /// and owned by the frame allocator for the kernel's lifetime.
    pub unsafe fn recycled_storage(&self) -> &'static mut [u64] {
        let words = self.recycled_pages * nova_abi::RECYCLED_PER_PAGE;
        // SAFETY: `build` mapped these zeroed, exclusively owned pages
        // writable in every root, and the caller hands them out once.
        unsafe {
            core::slice::from_raw_parts_mut(
                ptr::with_exposed_provenance_mut(RECYCLED_STORAGE_ADDRESS as usize),
                words as usize,
            )
        }
    }

    pub fn root(&self) -> u64 {
        self.root
    }

    /// # Safety
    /// Call on the BSP after switching to this root. Keep interrupts masked
    /// and the root active through each frame-window operation.
    pub unsafe fn activate(&self) -> Result<FrameWindow, &'static str> {
        // SAFETY: The BSP is at ring zero with PCID disabled.
        if unsafe { x86::active_root() } != self.root {
            return Err("frame window belongs to a different address space");
        }
        Ok(FrameWindow {
            root: self.root,
            _local: PhantomData,
        })
    }

    pub fn load_user(
        &self,
        window: &mut FrameWindow,
        allocator: &mut FrameAllocator<'_>,
        elf: UserElf<'static>,
    ) -> Result<TaskTemplate<'static>, &'static str> {
        TaskTemplate::load(self.upper, window, allocator, elf)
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
        let mut mapped = self.map_frame(frame.start(), WRITE)?;
        if !frame.initialized {
            let words = ptr::with_exposed_provenance_mut::<u64>(FRAME_WINDOW_ADDRESS as usize);
            // SAFETY: This mapping covers the entire owned frame, and the scratch PTE is writable.
            unsafe { words.write_bytes(0, FRAME_WORDS) };
            frame.initialized = true;
        }
        Ok(operation(&mut mapped))
    }

    /// # Safety
    /// The supplied range lies in initialized firmware RAM reserved for this boot.
    /// The extent must fit within a single physical page.
    pub unsafe fn read_firmware_page(
        &mut self,
        address: u64,
        bytes: &mut [u8],
    ) -> Result<(), &'static str> {
        let start = address & !(FRAME_SIZE - 1);
        let offset = (address - start) as usize;
        self.map_frame(start, 0)?.read_bytes(offset, bytes)
    }

    /// # Safety
    /// The address names an aligned atomic startup word from a validated
    /// Limine AP descriptor. Only the BSP publishes the word, once.
    pub unsafe fn publish_loader_word(
        &mut self,
        address: u64,
        value: u64,
    ) -> Result<(), &'static str> {
        if !address.is_multiple_of(size_of::<u64>() as u64) {
            return Err("unaligned AP startup word");
        }
        let start = address & !(FRAME_SIZE - 1);
        let mapping = self.map_frame(start, WRITE)?;
        let index = ((address - start) / size_of::<u64>() as u64) as usize;
        let word = MappedFrame::word(index)?;
        // SAFETY: The guard holds the writable alias and the AP accesses the
        // same aligned physical word atomically under the loader root.
        unsafe { AtomicU64::from_ptr(word) }.store(value, Ordering::Release);
        drop(mapping);
        Ok(())
    }

    fn map_frame(&mut self, physical: u64, flags: u64) -> Result<MappedFrame<'_>, &'static str> {
        // SAFETY: The BSP is at ring zero with PCID disabled.
        if unsafe { x86::active_root() } != self.root {
            return Err("scratch page requires the bootstrap kernel root");
        }
        if physical & !ADDRESS_MASK != 0 {
            return Err("unsupported scratch-frame physical address");
        }
        // SAFETY: Activation verified this root and self owns its scratch PTE.
        if unsafe { window_entry().read_volatile() } & PRESENT != 0 {
            return Err("scratch page is already mapped");
        }
        self.set_entry(physical | PRESENT | NO_EXECUTE | flags);
        Ok(MappedFrame { window: self })
    }

    /// # Safety
    /// The BSP owns the dedicated probe entry. No participant may read it
    /// while it changes. Every frame exposed through it must remain allocated
    /// until the entry is cleared and all participating APs acknowledge.
    pub(crate) unsafe fn replace_shared_probe(
        &mut self,
        frame: Option<&WindowFrame>,
    ) -> Result<(), &'static str> {
        // SAFETY: The caller is on the BSP in ring zero with PCID disabled.
        if unsafe { x86::active_root() } != self.root {
            return Err("shared probe requires the bootstrap kernel root");
        }
        let entry = if let Some(frame) = frame {
            if !frame.initialized || frame.start() & !ADDRESS_MASK != 0 {
                return Err("invalid shared probe frame");
            }
            frame.start() | PRESENT | NO_EXECUTE
        } else {
            0
        };
        let table = ptr::with_exposed_provenance_mut::<u64>(WINDOW_TABLE_ADDRESS as usize);
        // SAFETY: The control page maps its own leaf table. This aligned entry
        // is BSP-owned, and the BSP flushes its own translation before return.
        unsafe {
            table.add(2).write_volatile(entry);
            x86::invalidate_page(SHARED_PROBE_ADDRESS);
        }
        Ok(())
    }

    fn set_entry(&mut self, value: u64) {
        // SAFETY: The active control page maps its own leaf table. This aligned PTE
        // is only updated by the CPU that holds the kernel lock, and the flush
        // drops any translation of the scratch address this CPU cached before,
        // including a speculative one of another CPU's mapping (ADR 0117).
        unsafe {
            window_entry().write_volatile(value);
            x86::invalidate_page(FRAME_WINDOW_ADDRESS);
        }
    }
}

/// # Safety
/// The caller has a published sample request under the bootstrap root. The
/// BSP keeps the initialized page mapped until that sample is acknowledged.
pub(crate) unsafe fn read_shared_probe() -> u64 {
    let word = ptr::with_exposed_provenance::<u64>(SHARED_PROBE_ADDRESS as usize);
    // SAFETY: The current sample gives this caller a live read-only alias.
    unsafe { word.read_volatile() }
}

#[cfg(feature = "serial-console")]
mod object_pages;
#[cfg(feature = "serial-console")]
pub use object_pages::{
    map_object, object_address, object_mapped, object_unmaps, refresh_objects, task_record_address,
    unmap_object,
};

/// Images without the console have no object pages. Keep the plain reload.
///
/// # Safety
/// The caller runs in ring zero with interrupts masked and `root` active.
#[cfg(not(feature = "serial-console"))]
pub unsafe fn refresh_objects(_cpu: usize, root: u64) {
    // SAFETY: Reloading the active root keeps every mapping.
    unsafe { x86::switch_root(root) };
}

fn window_entry() -> *mut u64 {
    let table = ptr::with_exposed_provenance_mut::<u64>(WINDOW_TABLE_ADDRESS as usize);
    table.wrapping_add(1)
}

pub struct MappedFrame<'a> {
    window: &'a mut FrameWindow,
}

impl MappedFrame<'_> {
    fn byte_range(offset: usize, length: usize) -> Result<*mut u8, &'static str> {
        if offset
            .checked_add(length)
            .is_none_or(|end| end > PAGE_BYTES)
        {
            return Err("range is outside the scratch page");
        }
        let start = ptr::with_exposed_provenance_mut::<u8>(FRAME_WINDOW_ADDRESS as usize);
        Ok(start.wrapping_add(offset))
    }

    pub fn read_bytes(&self, offset: usize, bytes: &mut [u8]) -> Result<(), &'static str> {
        let source = Self::byte_range(offset, bytes.len())?;
        for (index, byte) in bytes.iter_mut().enumerate() {
            // SAFETY: The initialized scratch mapping covers the checked byte range.
            *byte = unsafe { source.add(index).read_volatile() };
        }
        Ok(())
    }

    #[cfg(feature = "serial-console")]
    pub fn write_bytes(&mut self, offset: usize, bytes: &[u8]) -> Result<(), &'static str> {
        let target = Self::byte_range(offset, bytes.len())?;
        for (index, &byte) in bytes.iter().enumerate() {
            // SAFETY: The exclusive writable scratch mapping covers the checked byte range.
            unsafe { target.add(index).write_volatile(byte) };
        }
        Ok(())
    }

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

/// Map the framebuffer read-write, uncached and never executable for user
/// mode at `DISPLAY_BASE` in a private top-level table, and return the entry
/// that a grant copies. Return `None` when the layout does not fit the grant.
#[cfg(feature = "serial-console")]
fn display_tables(
    builder: &mut Builder<'_, '_>,
    framebuffer: BootFramebuffer,
) -> Result<Option<DisplayMapping>, &'static str> {
    let pages = framebuffer
        .layout
        .page_range(framebuffer.physical)
        .ok_or("invalid framebuffer page range")?;
    let Some(description) = framebuffer.layout.describe() else {
        return Ok(None);
    };
    if pages.end - pages.start > display::DISPLAY_MAX_BYTES {
        return Ok(None);
    }
    let table = builder.new_table()?;
    for physical in pages.clone().step_by(PAGE_BYTES) {
        builder.map(
            table,
            display::DISPLAY_BASE + (physical - pages.start),
            physical,
            USER | WRITE | NO_EXECUTE | UNCACHEABLE,
        )?;
    }
    // SAFETY: The builder owns this initialized table; the index is in bounds.
    let entry = unsafe { table.entries.add(display::DISPLAY_ROOT_INDEX).read() };
    Ok(Some(DisplayMapping {
        entry,
        address: display::DISPLAY_BASE + (framebuffer.physical - pages.start),
        description,
    }))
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
        let frame = allocate_frame(self.allocator)?;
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
