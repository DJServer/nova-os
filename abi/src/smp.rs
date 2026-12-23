//! Task execution ownership, CPU pin tracking, and interprocessor mailboxes.

use core::{
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering},
};

/// Startup mode in RCX that selects the first user program's AP dispatch
/// probe. Only the kernel chooses startup registers.
pub const USER_PROBE_MODE: u64 = 0x4150;
/// RBX holds this value, and RBP and R12–R15 hold it plus 1 to 5. XMM0 holds
/// it and XMM15 holds the value in R15.
pub const USER_PROBE_MARKER: u64 = 0x4e4f_5641_4150_0000;
/// The status the kernel returns from the probe's first system call.
pub const USER_PROBE_REPLY: u64 = 0x600d;
/// RAX at the probe's exit call.
pub const USER_PROBE_DONE: u64 = 0x4150_444f_4e45;
/// The supervisor address the probe reads after it is resumed from its exit.
pub const USER_PROBE_FAULT_ADDRESS: u64 = 0xffff_ffff_8000_0000;

/// Startup mode in RCX that selects the first user program's run-queue
/// task. RDI holds the task's identifier.
pub const USER_QUEUE_MODE: u64 = 0x5251;
/// A queued task keeps this value XOR its identifier in RBX and XMM1 and
/// exits with it in RAX once the kernel sets R11.
pub const USER_QUEUE_MARKER: u64 = 0x4e4f_5641_5251_0000;

/// Startup mode in RCX that selects the first user program's system-call
/// task. RDI holds the task's identifier.
pub const USER_CALLS_MODE: u64 = 0x5343;
/// A system-call task keeps this value XOR its identifier in RBX and XMM1
/// across every call and exits with it in RAX.
pub const USER_CALLS_MARKER: u64 = 0x4e4f_5641_5343_0000;
/// Yields a system-call task makes before it writes to the console.
pub const USER_CALLS_YIELDS: u64 = 3;
/// The text a system-call task writes before its decimal identifier and a
/// newline. It then writes one invalid byte and asks to spawn a program.
pub const USER_CALLS_TEXT: &[u8] = b"hello ";
/// `USER_CALLS_TEXT` packed little-endian into one register, which the
/// task writes from its low byte until the register is zero.
pub const USER_CALLS_TEXT_WORD: u64 = {
    let text = USER_CALLS_TEXT;
    assert!(!text.is_empty() && text.len() < 8);
    let mut word = 0;
    let mut index = text.len();
    while index > 0 {
        index -= 1;
        assert!(text[index] != 0);
        word = word << 8 | text[index] as u64;
    }
    word
};

/// How an AP settles a system call from a queued task while it still owns
/// the task. Queued tasks hold no capabilities, so only calls that need no
/// kernel object are served at all.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApCall {
    /// Return `TASK_OK` and put the task at the tail of the run queue.
    Yield,
    /// Return this status and keep the task runnable.
    Deny(u64),
    /// Hand the call to the bootstrap processor, which owns the device.
    Forward,
    /// The task leaves the run queue.
    Exit,
}

/// Classify a system call by its gate vector and operation in RAX.
pub const fn ap_call(vector: u64, operation: u64) -> Option<ApCall> {
    use crate::user;
    match vector {
        user::EXIT_VECTOR => Some(ApCall::Exit),
        user::CONSOLE_WRITE_VECTOR => Some(ApCall::Forward),
        user::TASK_CONTROL_VECTOR if operation == user::TASK_YIELD => Some(ApCall::Yield),
        user::TASK_CONTROL_VECTOR => Some(ApCall::Deny(user::TASK_DENIED)),
        user::IPC_VECTOR | user::RUN_SERVICE_VECTOR => Some(ApCall::Deny(crate::ipc::DENIED)),
        _ => None,
    }
}

/// One console line a task assembles byte by byte. A newline or a full
/// buffer completes the line.
pub struct ConsoleLine<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> ConsoleLine<N> {
    pub const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    /// Append a byte accepted by `user::console_byte`. Return the completed
    /// line, without its newline, and start a new one.
    pub fn push(&mut self, byte: u8) -> Option<&str> {
        if byte != b'\n' {
            self.bytes[self.len] = byte;
            self.len += 1;
            if self.len < N {
                return None;
            }
        }
        let len = core::mem::take(&mut self.len);
        // Accepted bytes are ASCII, so every prefix is valid UTF-8.
        core::str::from_utf8(&self.bytes[..len]).ok()
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl<const N: usize> Default for ConsoleLine<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// A page-fault error code for a ring-three read of a present page, which
/// is how a user access to a supervisor mapping is reported.
pub fn user_protection_read(error: u64) -> bool {
    const PRESENT: u64 = 1;
    const WRITE: u64 = 1 << 1;
    const USER: u64 = 1 << 2;
    const RESERVED: u64 = 1 << 3;
    const FETCH: u64 = 1 << 4;
    error & (PRESENT | WRITE | USER | RESERVED | FETCH) == PRESENT | USER
}

/// CPU slots: the BSP is slot 0 and every AP has the next dense index.
/// Slots are not APIC IDs, which are 32-bit x2APIC identifiers.
pub const MAX_CPUS: usize = crate::acpi::MAX_PROCESSORS;
const MASK_WORDS: usize = MAX_CPUS / 64;
const _: () = assert!(MAX_CPUS.is_multiple_of(64) && MAX_CPUS < u16::MAX as usize - 2);

const CPU_SLOTS: u32 = MAX_CPUS as u32;
const EDITING: u32 = CPU_SLOTS + 1;
const RETIRED: u32 = CPU_SLOTS + 2;
const PIN_STATE_MASK: u32 = 0xffff;
const OWNER_SHIFT: u32 = 16;

/// A set of CPU slots, sized for every slot the topology can hold.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CpuMask([u64; MASK_WORDS]);

impl CpuMask {
    pub const EMPTY: Self = Self([0; MASK_WORDS]);

    /// The set holding only `cpu`.
    pub fn only(cpu: usize) -> Self {
        let mut mask = Self::EMPTY;
        mask.insert(cpu);
        mask
    }

    /// Add a slot. Returns false if it was already present.
    pub fn insert(&mut self, cpu: usize) -> bool {
        let (word, bit) = position(cpu);
        let absent = self.0[word] & bit == 0;
        self.0[word] |= bit;
        absent
    }

    /// Remove a slot. Returns false if it was absent.
    pub fn remove(&mut self, cpu: usize) -> bool {
        let (word, bit) = position(cpu);
        let present = self.0[word] & bit != 0;
        self.0[word] &= !bit;
        present
    }

    pub fn contains(&self, cpu: usize) -> bool {
        cpu < MAX_CPUS && {
            let (word, bit) = position(cpu);
            self.0[word] & bit != 0
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|&word| word == 0)
    }

    pub fn count(&self) -> usize {
        self.0.iter().map(|word| word.count_ones() as usize).sum()
    }

    /// The members in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(index, &word)| {
            let mut remaining = word;
            core::iter::from_fn(move || {
                (remaining != 0).then(|| {
                    let bit = remaining.trailing_zeros() as usize;
                    remaining &= remaining - 1;
                    index * 64 + bit
                })
            })
        })
    }
}

impl CpuMask {
    /// The members of `self` that are also in `other`.
    pub fn and(&self, other: &Self) -> Self {
        let mut mask = *self;
        for (word, other) in mask.0.iter_mut().zip(other.0) {
            *word &= other;
        }
        mask
    }

    /// The members of `self` that are not in `other`.
    pub fn without(&self, other: &Self) -> Self {
        let mut mask = *self;
        for (word, other) in mask.0.iter_mut().zip(other.0) {
            *word &= !other;
        }
        mask
    }
}

/// Choose `limit` CPUs for a measurement: the bootstrap CPU at index
/// `bootstrap`, then one hardware thread of each other core by APIC ID, then
/// the remaining threads. CPUs whose IDs agree above the low `smt_shift`
/// bits share a core. Return the indices into `apic_ids`.
pub fn choose_cpus(apic_ids: &[u32], bootstrap: usize, smt_shift: u32, limit: usize) -> CpuMask {
    let core_of = |index: usize| apic_ids[index].checked_shr(smt_shift).unwrap_or(0);
    let mut chosen = CpuMask::EMPTY;
    chosen.insert(bootstrap);
    for spread in [true, false] {
        while chosen.count() < limit {
            let next = (0..apic_ids.len().min(MAX_CPUS))
                .filter(|&index| !chosen.contains(index))
                .filter(|&index| !spread || chosen.iter().all(|cpu| core_of(cpu) != core_of(index)))
                .min_by_key(|&index| apic_ids[index]);
            let Some(next) = next else { break };
            chosen.insert(next);
        }
    }
    chosen
}

/// Choose `cores` whole cores for an exclusive CPU set (ADR 0125). CPU slot
/// `i` has APIC ID `apic_ids[i]`, or is absent, and CPUs whose APIC IDs
/// agree above the low `smt_shift` bits are hardware threads of one core.
/// A core qualifies when every present thread of it is `eligible`. Return
/// every thread of the qualifying cores with the lowest slots, or `None`
/// if fewer than `cores` qualify.
pub fn choose_cores(
    apic_ids: &[Option<u32>],
    eligible: &CpuMask,
    smt_shift: u32,
    cores: usize,
) -> Option<CpuMask> {
    let core_of = |apic: u32| apic.checked_shr(smt_shift).unwrap_or(0);
    let mut chosen = CpuMask::EMPTY;
    let mut found = 0;
    for (cpu, apic) in apic_ids.iter().enumerate().take(MAX_CPUS) {
        if found == cores {
            break;
        }
        let Some(apic) = *apic else { continue };
        if chosen.contains(cpu) || !eligible.contains(cpu) {
            continue;
        }
        let core = core_of(apic);
        let threads = || {
            apic_ids
                .iter()
                .enumerate()
                .take(MAX_CPUS)
                .filter(move |(_, other)| other.is_some_and(|other| core_of(other) == core))
                .map(|(thread, _)| thread)
        };
        // A core seen earlier was refused at its lowest thread.
        if threads().next() != Some(cpu) || !threads().all(|thread| eligible.contains(thread)) {
            continue;
        }
        for thread in threads() {
            chosen.insert(thread);
        }
        found += 1;
    }
    (found == cores && cores != 0).then_some(chosen)
}

impl core::ops::BitOr for CpuMask {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(core::array::from_fn(|word| self.0[word] | other.0[word]))
    }
}

impl core::ops::BitOrAssign for CpuMask {
    fn bitor_assign(&mut self, other: Self) {
        *self = *self | other;
    }
}

/// A CPU slot set that CPUs change concurrently. Each slot is one bit of one
/// word, so adding or removing a slot is a single atomic operation. A load
/// reads the words one by one: it is a snapshot of each word, not of the set.
pub struct AtomicCpuMask([AtomicU64; MASK_WORDS]);

impl AtomicCpuMask {
    pub const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; MASK_WORDS])
    }

    /// Add a slot. Returns false if it was already present.
    pub fn insert(&self, cpu: usize, order: Ordering) -> bool {
        let (word, bit) = position(cpu);
        self.0[word].fetch_or(bit, order) & bit == 0
    }

    /// Remove a slot. Returns false if it was absent.
    pub fn remove(&self, cpu: usize, order: Ordering) -> bool {
        let (word, bit) = position(cpu);
        self.0[word].fetch_and(!bit, order) & bit != 0
    }

    pub fn load(&self, order: Ordering) -> CpuMask {
        CpuMask(core::array::from_fn(|word| self.0[word].load(order)))
    }

    /// Remove and return the lowest present slot.
    pub fn take_lowest(&self, order: Ordering) -> Option<usize> {
        for (index, word) in self.0.iter().enumerate() {
            let mut bits = word.load(order);
            while bits != 0 {
                let bit = bits.isolate_lowest_one();
                match word.compare_exchange(bits, bits & !bit, order, order) {
                    Ok(_) => return Some(index * 64 + bit.trailing_zeros() as usize),
                    Err(current) => bits = current,
                }
            }
        }
        None
    }
}

impl Default for AtomicCpuMask {
    fn default() -> Self {
        Self::new()
    }
}

fn position(cpu: usize) -> (usize, u64) {
    assert!(cpu < MAX_CPUS, "CPU slot out of range");
    (cpu / 64, 1 << (cpu % 64))
}

/// Execution owner, hardware pins, and the lifetime gate for one task root.
/// The owner survives temporary switches to the bootstrap root. Pins cover
/// the hardware transition and independently exclude edits and retirement.
pub struct Residency {
    // The low half contains the pin count or lifecycle state. The high half
    // is zero or the logical execution owner's slot plus one.
    state: AtomicU32,
    cpus: AtomicCpuMask,
}

impl Residency {
    pub const fn new() -> Self {
        Self {
            state: AtomicU32::new(0),
            cpus: AtomicCpuMask::new(),
        }
    }

    /// Claim the task's single execution context before running it.
    pub fn claim_execution(&self, cpu: usize) -> bool {
        if cpu >= MAX_CPUS {
            return false;
        }
        let owner = (cpu as u32 + 1) << OWNER_SHIFT;
        self.state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state < EDITING).then_some(state | owner)
            })
            .is_ok()
    }

    /// Publish that the owner has saved or discarded the context and stopped
    /// executing the task. Its hardware pin is released separately.
    pub fn release_execution(&self, cpu: usize) -> bool {
        if cpu >= MAX_CPUS {
            return false;
        }
        let owner = cpu as u32 + 1;
        self.state
            .try_update(Ordering::Release, Ordering::Relaxed, |state| {
                (state >> OWNER_SHIFT == owner).then_some(state & PIN_STATE_MASK)
            })
            .is_ok()
    }

    pub fn execution_cpu(&self) -> Option<usize> {
        ((self.state.load(Ordering::Acquire) >> OWNER_SHIFT) as usize).checked_sub(1)
    }

    /// Reserve the root before the CPU loads it.
    pub fn pin(&self, cpu: usize) -> bool {
        if cpu >= MAX_CPUS {
            return false;
        }
        // The count refutes quiescence even while the per-CPU bit is being added.
        if self
            .state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state & PIN_STATE_MASK < CPU_SLOTS).then_some(state + 1)
            })
            .is_err()
        {
            return false;
        }
        if !self.cpus.insert(cpu, Ordering::AcqRel) {
            self.state.fetch_sub(1, Ordering::Release);
            return false;
        }
        true
    }

    /// End the reservation after the CPU has switched away and flushed its
    /// translations, or after an entry that never loaded the root.
    pub fn unpin(&self, cpu: usize) -> bool {
        if cpu >= MAX_CPUS {
            return false;
        }
        if !self.cpus.remove(cpu, Ordering::AcqRel) {
            return false;
        }
        self.state.fetch_sub(1, Ordering::Release);
        true
    }

    /// Snapshot of published CPU bits. Only the exclusive gate authorizes edits
    /// or reclamation, including when a pin is still being published.
    pub fn cpus(&self) -> CpuMask {
        self.cpus.load(Ordering::Acquire)
    }

    pub fn edit(&self) -> Option<Edit<'_>> {
        self.state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state & PIN_STATE_MASK == 0).then_some(state | EDITING)
            })
            .ok()
            .map(|_| Edit { residency: self })
    }

    pub fn retire(&self) -> bool {
        self.state
            .compare_exchange(0, RETIRED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub fn is_retired(&self) -> bool {
        self.state.load(Ordering::Acquire) == RETIRED
    }
}

impl Default for Residency {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Edit<'a> {
    residency: &'a Residency,
}

impl Drop for Edit<'_> {
    fn drop(&mut self) {
        self.residency
            .state
            .fetch_and(!PIN_STATE_MASK, Ordering::Release);
    }
}

pub struct Mailbox {
    request: AtomicU64,
    issued: AtomicU64,
    answer: AtomicU64,
    completed: AtomicU64,
}

impl Mailbox {
    pub const fn new() -> Self {
        Self {
            request: AtomicU64::new(0),
            issued: AtomicU64::new(0),
            answer: AtomicU64::new(0),
            completed: AtomicU64::new(0),
        }
    }

    /// Called by the owner of the send side. A pending request is immutable.
    pub fn submit(&self, request: u64) -> Option<u64> {
        let issued = self.issued.load(Ordering::Relaxed);
        if self.completed.load(Ordering::Acquire) != issued {
            return None;
        }
        let next = issued.checked_add(1)?;
        self.request.store(request, Ordering::Relaxed);
        self.issued.store(next, Ordering::Release);
        Some(next)
    }

    /// Called by the receiver. Returns the current generation and its payload.
    pub fn pending(&self) -> Option<(u64, u64)> {
        let issued = self.issued.load(Ordering::Acquire);
        if self.completed.load(Ordering::Relaxed) == issued {
            return None;
        }
        Some((issued, self.request.load(Ordering::Relaxed)))
    }

    /// Called by the receiver after the requested operation has completed.
    pub fn complete(&self, generation: u64, answer: u64) -> bool {
        if generation == 0
            || self.issued.load(Ordering::Relaxed) != generation
            || self.completed.load(Ordering::Relaxed) == generation
        {
            return false;
        }
        self.answer.store(answer, Ordering::Relaxed);
        self.completed.store(generation, Ordering::Release);
        true
    }

    /// The sender reads its answer before submitting a new request.
    pub fn response(&self, generation: u64) -> Option<u64> {
        if generation == 0 || self.completed.load(Ordering::Acquire) != generation {
            return None;
        }
        Some(self.answer.load(Ordering::Relaxed))
    }
}

impl Default for Mailbox {
    fn default() -> Self {
        Self::new()
    }
}

/// A bounded FIFO of task identifiers shared by all CPUs.
///
/// A spin lock serializes access. Callers keep interrupts masked while they
/// hold it, and no interrupt handler uses the queue. The lock operations are
/// sequentially consistent so that, together with [`IdleSet`], a CPU that
/// announces itself idle and then finds the queue empty cannot miss a task
/// whose producer pushed it and then looked for an idle CPU.
pub struct RunQueue<const N: usize> {
    locked: AtomicBool,
    ring: UnsafeCell<Ring<N>>,
}

struct Ring<const N: usize> {
    slots: [u8; N],
    head: usize,
    len: usize,
}

// SAFETY: The ring is accessed only while `locked` is held.
unsafe impl<const N: usize> Sync for RunQueue<N> {}

impl<const N: usize> RunQueue<N> {
    pub const fn new() -> Self {
        Self {
            locked: AtomicBool::new(false),
            ring: UnsafeCell::new(Ring {
                slots: [0; N],
                head: 0,
                len: 0,
            }),
        }
    }

    /// Append a task. Returns false when the queue is full.
    pub fn push(&self, task: u8) -> bool {
        self.with(|ring| {
            if ring.len == N {
                return false;
            }
            ring.slots[(ring.head + ring.len) % N] = task;
            ring.len += 1;
            true
        })
    }

    /// Remove the oldest task.
    pub fn pop(&self) -> Option<u8> {
        self.with(|ring| {
            if ring.len == 0 {
                return None;
            }
            let task = ring.slots[ring.head];
            ring.head = (ring.head + 1) % N;
            ring.len -= 1;
            Some(task)
        })
    }

    pub fn len(&self) -> usize {
        self.with(|ring| ring.len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn with<T>(&self, access: impl FnOnce(&mut Ring<N>) -> T) -> T {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::SeqCst, Ordering::Relaxed)
            .is_err()
        {
            // Poll read-only while occupied. The successful CAS still
            // provides the original acquisition ordering.
            while self.locked.load(Ordering::Relaxed) {
                core::hint::spin_loop();
            }
        }
        // SAFETY: The lock grants exclusive access until it is released.
        let result = access(unsafe { &mut *self.ring.get() });
        self.locked.store(false, Ordering::SeqCst);
        result
    }
}

impl<const N: usize> Default for RunQueue<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// CPUs that may halt waiting for work.
///
/// A consumer announces itself, checks for work again and halts only if it
/// found none, withdrawing after it wakes. A producer publishes work, then
/// takes one announced CPU and sends it a wakeup. Taking a CPU removes its
/// bit, so concurrent producers wake different CPUs.
pub struct IdleSet {
    cpus: AtomicCpuMask,
}

impl IdleSet {
    pub const fn new() -> Self {
        Self {
            cpus: AtomicCpuMask::new(),
        }
    }

    pub fn announce(&self, cpu: usize) {
        self.cpus.insert(cpu, Ordering::SeqCst);
    }

    /// Leave the set. Returns false if a producer already took this CPU.
    pub fn withdraw(&self, cpu: usize) -> bool {
        self.cpus.remove(cpu, Ordering::SeqCst)
    }

    /// Take the lowest announced CPU for a wakeup.
    pub fn take_any(&self) -> Option<usize> {
        self.cpus.take_lowest(Ordering::SeqCst)
    }

    /// Consume stale announcements until a currently eligible CPU is found.
    /// The caller must serialize reservations through the subsequent handoff.
    pub fn take_eligible(&self, eligible: impl FnMut(&usize) -> bool) -> Option<usize> {
        core::iter::from_fn(|| self.take_any()).find(eligible)
    }

    pub fn cpus(&self) -> CpuMask {
        self.cpus.load(Ordering::SeqCst)
    }
}

impl Default for IdleSet {
    fn default() -> Self {
        Self::new()
    }
}

const NO_SLOT: u16 = u16::MAX;

/// One CPU's queue ends. Only the holder of the queue's lock accesses them.
struct Ends {
    // Ordinary and timer-expired FIFOs share membership, links and lock.
    head: [u16; 2],
    tail: [u16; 2],
    first: usize,
    len: u16,
}

struct CpuQueue {
    locked: AtomicBool,
    ends: UnsafeCell<Ends>,
}

/// A slot's place in a queue: its neighbours and the CPU whose queue holds
/// it. An unqueued slot's link belongs to the slot's owner, who alone may
/// queue it. A queued slot's link belongs to the holder of that queue's lock.
pub struct Link {
    previous: AtomicU16,
    next: AtomicU16,
    cpu: AtomicU16,
}

impl Link {
    pub const fn new() -> Self {
        Self {
            previous: AtomicU16::new(NO_SLOT),
            next: AtomicU16::new(NO_SLOT),
            cpu: AtomicU16::new(NO_SLOT),
        }
    }
}
impl Default for Link {
    fn default() -> Self {
        Self::new()
    }
}

/// Inline storage for fixed-size queues and host tests.
pub type CpuQueues<const SLOTS: usize> = QueueSet<[Link; SLOTS]>;

/// Per-CPU FIFO run queues of task slots, with stealing.
///
/// Each CPU's queue has its own spin lock, and every operation takes at most
/// one lock at a time. A slot is in at most one queue. Pushing, popping and
/// removing a known slot take constant time. A CPU whose own queue is empty
/// steals the head of another CPU's queue; the set of CPUs with queued slots
/// finds one in time proportional to the CPU ceiling, not to the tasks.
///
/// The lock operations and the non-empty set are sequentially consistent, so
/// with [`IdleSet`] a CPU that announces itself idle and then finds no work
/// cannot miss a slot whose producer queued it and then looked for an idle
/// CPU. Callers keep interrupts masked while they call these operations, and
/// no interrupt handler uses the queues.
pub struct QueueSet<L> {
    queues: [CpuQueue; MAX_CPUS],
    links: L,
    queued: AtomicCpuMask,
}

// SAFETY: Each queue's ends are accessed only while its lock is held, and the
// links are atomics accessed under the protocol documented on `Link`.
unsafe impl<L: Sync> Sync for QueueSet<L> {}

impl<const SLOTS: usize> CpuQueues<SLOTS> {
    const VALID: () = assert!(SLOTS < NO_SLOT as usize);

    pub const fn new() -> Self {
        let () = Self::VALID;
        Self::with_links([const { Link::new() }; SLOTS])
    }
}

impl<L: AsRef<[Link]>> QueueSet<L> {
    /// Supply stable, initially unqueued links unique to this band.
    pub const fn with_links(links: L) -> Self {
        Self {
            queues: [const {
                CpuQueue {
                    locked: AtomicBool::new(false),
                    ends: UnsafeCell::new(Ends {
                        head: [NO_SLOT; 2],
                        tail: [NO_SLOT; 2],
                        first: 0,
                        len: 0,
                    }),
                }
            }; MAX_CPUS],
            links,
            queued: AtomicCpuMask::new(),
        }
    }

    /// Append `slot` to `cpu`'s queue. The caller owns the unqueued slot.
    /// Returns the queue's new length.
    pub fn push(&self, cpu: usize, slot: usize) -> usize {
        self.append(cpu, slot, 0)
    }

    /// Append an unlinked, preempted task for independent ranking.
    /// Both FIFOs draw from the same pool of unique task links.
    pub fn push_preempted(&self, cpu: usize, slot: usize) -> usize {
        self.append(cpu, slot, 1)
    }

    fn append(&self, cpu: usize, slot: usize, lane: usize) -> usize {
        assert!(slot < usize::from(NO_SLOT));
        let link = &self.links.as_ref()[slot];
        assert_eq!(
            link.cpu.load(Ordering::Relaxed),
            NO_SLOT,
            "slot already queued"
        );
        self.with(cpu, |ends| {
            link.previous.store(ends.tail[lane], Ordering::Relaxed);
            link.next.store(NO_SLOT, Ordering::Relaxed);
            link.cpu.store(cpu as u16, Ordering::Relaxed);
            match ends.tail[lane] {
                NO_SLOT => ends.head[lane] = slot as u16,
                tail => self.links.as_ref()[usize::from(tail)]
                    .next
                    .store(slot as u16, Ordering::Relaxed),
            }
            ends.tail[lane] = slot as u16;
            ends.len += 1;
            if ends.len == 1 {
                self.queued.insert(cpu, Ordering::SeqCst);
            }
            usize::from(ends.len)
        })
    }

    /// Take a FIFO head, alternating nonempty lanes on ties.
    pub fn pop(&self, cpu: usize) -> Option<usize> {
        self.pop_best(cpu, 1, |_, _| false, |_| false)
    }

    /// Rank the first `window` slots of each lane and compare the winners.
    /// Ties keep FIFO order within a lane. Prefer the other lane after
    /// each successful pick. Leave both lanes unchanged and
    /// return `None` if it is empty or `keep(best)` holds. `before` and
    /// `keep` run under the queue's lock and must not take it.
    pub fn pop_best(
        &self,
        cpu: usize,
        window: usize,
        before: impl Fn(usize, usize) -> bool,
        keep: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        self.pop_best_by(
            cpu,
            window,
            |slot| slot,
            |&a, &b| before(a, b),
            |&s| keep(s),
        )
    }

    /// As [`Self::pop_best`], comparing keys. `key` runs once for each slot
    /// in the window, so one pick ranks every slot by one reading of it.
    pub fn pop_best_by<K>(
        &self,
        cpu: usize,
        window: usize,
        key: impl Fn(usize) -> K,
        before: impl Fn(&K, &K) -> bool,
        keep: impl Fn(&K) -> bool,
    ) -> Option<usize> {
        self.with(cpu, |ends| {
            let (best, ranked, lane) = self.best_locked(ends, window, &key, &before)?;
            if keep(&ranked) {
                return None;
            }
            ends.first = 1 - lane;
            self.unlink(cpu, ends, best);
            Some(usize::from(best))
        })
    }

    /// The slot that [`Self::pop_best`] would take from `cpu`'s queue,
    /// left in place.
    pub fn best(
        &self,
        cpu: usize,
        window: usize,
        before: impl Fn(usize, usize) -> bool,
    ) -> Option<usize> {
        self.best_by(cpu, window, |slot| slot, |&a, &b| before(a, b))
            .map(|(slot, _)| slot)
    }

    /// As [`Self::best`], comparing keys as [`Self::pop_best_by`] does.
    /// Return the winner's key as well.
    pub fn best_by<K>(
        &self,
        cpu: usize,
        window: usize,
        key: impl Fn(usize) -> K,
        before: impl Fn(&K, &K) -> bool,
    ) -> Option<(usize, K)> {
        self.with(cpu, |ends| self.best_locked(ends, window, &key, &before))
            .map(|(slot, key, _)| (usize::from(slot), key))
    }

    fn best_locked<K>(
        &self,
        ends: &Ends,
        window: usize,
        key: &impl Fn(usize) -> K,
        before: &impl Fn(&K, &K) -> bool,
    ) -> Option<(u16, K, usize)> {
        let a = ends.first;
        let b = 1 - a;
        let rank = |lane: usize| self.rank(ends.head[lane], window, key, before);
        match (rank(a), rank(b)) {
            (None, None) => None,
            (None, Some((y, key))) => Some((y, key, b)),
            (Some((_, x)), Some((slot, y))) if before(&y, &x) => Some((slot, y, b)),
            (Some((x, key)), _) => Some((x, key, a)),
        }
    }

    fn rank<K>(
        &self,
        mut best: u16,
        window: usize,
        key: &impl Fn(usize) -> K,
        before: &impl Fn(&K, &K) -> bool,
    ) -> Option<(u16, K)> {
        if best == NO_SLOT {
            return None;
        }
        // A sole task needs no comparison, but its key still meets the
        // other lane's winner or the caller's.
        let mut lead = key(usize::from(best));
        let mut next = self.links.as_ref()[usize::from(best)]
            .next
            .load(Ordering::Relaxed);
        for _ in 1..window {
            if next == NO_SLOT {
                break;
            }
            let candidate = key(usize::from(next));
            if before(&candidate, &lead) {
                (best, lead) = (next, candidate);
            }
            next = self.links.as_ref()[usize::from(next)]
                .next
                .load(Ordering::Relaxed);
        }
        Some((best, lead))
    }

    /// Remove `slot` from whichever queue holds it. Returns the CPU whose
    /// queue held it, or `None` if it was not queued.
    pub fn remove(&self, slot: usize) -> Option<usize> {
        loop {
            let cpu = self.links.as_ref()[slot].cpu.load(Ordering::Acquire);
            if cpu == NO_SLOT {
                return None;
            }
            let cpu = usize::from(cpu);
            // The slot may move before the lock is taken; check again under it.
            let removed = self.with(cpu, |ends| {
                (self.links.as_ref()[slot].cpu.load(Ordering::Relaxed) == cpu as u16).then(|| {
                    self.unlink(cpu, ends, slot as u16);
                })
            });
            if removed.is_some() {
                return Some(cpu);
            }
        }
    }

    /// Take the head of the lowest-numbered other CPU's non-empty queue.
    /// Returns the slot and the CPU it was taken from.
    pub fn steal(&self, thief: usize) -> Option<(usize, usize)> {
        self.steal_among(thief, &self.queued.load(Ordering::SeqCst))
    }

    /// Take the head of the lowest-numbered non-empty queue of a CPU in
    /// `victims` other than `thief`. Queues outside `victims`, such as one
    /// that holds slots bound to its CPU, are left alone.
    pub fn steal_among(&self, thief: usize, victims: &CpuMask) -> Option<(usize, usize)> {
        let candidates = self.queued.load(Ordering::SeqCst);
        candidates
            .iter()
            .filter(|&cpu| cpu != thief && victims.contains(cpu))
            .find_map(|victim| self.pop(victim).map(|slot| (slot, victim)))
    }

    /// The CPUs whose queues hold a slot.
    pub fn queued_cpus(&self) -> CpuMask {
        self.queued.load(Ordering::SeqCst)
    }

    /// Take the head of `cpu`'s own queue, or steal one.
    pub fn take(&self, cpu: usize) -> Option<(usize, usize)> {
        self.pop(cpu)
            .map(|slot| (slot, cpu))
            .or_else(|| self.steal(cpu))
    }

    pub fn len(&self, cpu: usize) -> usize {
        self.with(cpu, |ends| usize::from(ends.len))
    }

    /// Whether any CPU's queue holds a slot.
    pub fn has_work(&self) -> bool {
        !self.queued.load(Ordering::SeqCst).is_empty()
    }

    /// The CPU whose queue holds `slot`, if one does.
    pub fn queue_of(&self, slot: usize) -> Option<usize> {
        let cpu = self.links.as_ref()[slot].cpu.load(Ordering::Acquire);
        (cpu != NO_SLOT).then_some(usize::from(cpu))
    }

    fn unlink(&self, cpu: usize, ends: &mut Ends, slot: u16) {
        let link = &self.links.as_ref()[usize::from(slot)];
        let (previous, next) = (
            link.previous.load(Ordering::Relaxed),
            link.next.load(Ordering::Relaxed),
        );
        match previous {
            NO_SLOT => ends.head[usize::from(ends.head[1] == slot)] = next,
            previous => self.links.as_ref()[usize::from(previous)]
                .next
                .store(next, Ordering::Relaxed),
        }
        match next {
            NO_SLOT => ends.tail[usize::from(ends.tail[1] == slot)] = previous,
            next => self.links.as_ref()[usize::from(next)]
                .previous
                .store(previous, Ordering::Relaxed),
        }
        ends.len -= 1;
        if ends.len == 0 {
            ends.first = 0;
            self.queued.remove(cpu, Ordering::SeqCst);
        }
        link.previous.store(NO_SLOT, Ordering::Relaxed);
        link.next.store(NO_SLOT, Ordering::Relaxed);
        // Release hands the unqueued slot's link back to its new owner.
        link.cpu.store(NO_SLOT, Ordering::Release);
    }

    fn with<T>(&self, cpu: usize, access: impl FnOnce(&mut Ends) -> T) -> T {
        let queue = &self.queues[cpu];
        while queue
            .locked
            .compare_exchange_weak(false, true, Ordering::SeqCst, Ordering::Relaxed)
            .is_err()
        {
            // Poll read-only while occupied. The successful CAS still
            // provides the original acquisition ordering.
            while queue.locked.load(Ordering::Relaxed) {
                core::hint::spin_loop();
            }
        }
        // SAFETY: The lock grants exclusive access until it is released.
        let result = access(unsafe { &mut *queue.ends.get() });
        queue.locked.store(false, Ordering::SeqCst);
        result
    }
}

impl<const SLOTS: usize> Default for CpuQueues<SLOTS> {
    fn default() -> Self {
        Self::new()
    }
}

/// A spin lock that owns its data. Callers keep interrupts masked while
/// they hold it, and no interrupt handler takes it.
pub struct SpinLock<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// SAFETY: The lock grants one CPU at a time exclusive access to the data.
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub const fn new(data: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(data),
        }
    }

    pub fn with<R>(&self, access: impl FnOnce(&mut T) -> R) -> R {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            // Poll read-only while occupied. The successful CAS still
            // provides the original acquisition ordering.
            while self.locked.load(Ordering::Relaxed) {
                core::hint::spin_loop();
            }
        }
        // SAFETY: The lock grants exclusive access until it is released.
        let result = access(unsafe { &mut *self.data.get() });
        self.locked.store(false, Ordering::Release);
        result
    }
}

/// The kernel lock: a fair ticket lock over state that any CPU may change,
/// such as the ordinary task runtime. A CPU takes it with its slot and with
/// interrupts masked, and no interrupt handler takes it. A CPU that already
/// holds it and asks again panics instead of deadlocking, so a nested access
/// is found at its first execution. The lock counts its acquisitions and
/// those that had to wait.
pub struct KernelLock<T> {
    #[cfg(any(test, feature = "lock-profile"))]
    attempts: Option<&'static [AtomicU64; MAX_CPUS]>,
    next: AtomicU32,
    serving: AtomicU32,
    /// The holder's CPU slot plus one, or zero while the lock is free.
    holder: AtomicU32,
    acquisitions: AtomicU64,
    waits: AtomicU64,
    data: UnsafeCell<T>,
}

// SAFETY: The lock grants one CPU at a time exclusive access to the data.
unsafe impl<T: Send> Sync for KernelLock<T> {}

/// Counted uses of a [`KernelLock`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LockCounts {
    pub acquisitions: u64,
    /// Acquisitions that found another CPU holding or queued for the lock.
    pub waits: u64,
}

/// A reserved FIFO position without access to the protected data.
/// A caller may finish an independent operation before taking its turn.
/// Never discard a reservation, reserve a second ticket on the same CPU,
/// or wait for a later ticket before entering this one.
#[must_use = "every reserved ticket must enter exactly once"]
pub struct KernelTicket<'a, T> {
    lock: &'a KernelLock<T>,
    number: u32,
    owner: u32,
}

impl<'a, T> KernelTicket<'a, T> {
    pub fn ready(&self) -> bool {
        self.lock.serving.load(Ordering::Acquire) == self.number
    }

    pub fn enter(self) -> KernelGuard<'a, T> {
        while !self.ready() {
            core::hint::spin_loop();
        }
        self.lock.holder.store(self.owner, Ordering::Relaxed);
        self.lock.acquisitions.fetch_add(1, Ordering::Relaxed);
        KernelGuard { lock: self.lock }
    }
}

/// Exclusive use of a [`KernelLock`]'s data until the guard drops.
pub struct KernelGuard<'a, T> {
    lock: &'a KernelLock<T>,
}

impl<T> core::ops::Deref for KernelGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: The guard's ticket grants exclusive access.
        unsafe { &*self.lock.data.get() }
    }
}

impl<T> core::ops::DerefMut for KernelGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: As above, and `&mut self` makes this borrow unique.
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T> Drop for KernelGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.holder.store(0, Ordering::Relaxed);
        // Releasing the next ticket publishes every change made under the lock.
        self.lock.serving.fetch_add(1, Ordering::Release);
    }
}

impl<T> KernelLock<T> {
    pub const fn new(data: T) -> Self {
        Self {
            #[cfg(any(test, feature = "lock-profile"))]
            attempts: None,
            next: AtomicU32::new(0),
            serving: AtomicU32::new(0),
            holder: AtomicU32::new(0),
            acquisitions: AtomicU64::new(0),
            waits: AtomicU64::new(0),
            data: UnsafeCell::new(data),
        }
    }

    /// Watch reservation and try-lock attempts, including failed probes.
    /// The slots are monotonic and independent of reset_counts().
    #[cfg(any(test, feature = "lock-profile"))]
    pub const fn tracking(mut self, counters: &'static [AtomicU64; MAX_CPUS]) -> Self {
        self.attempts = Some(counters);
        self
    }

    /// Run `access` with exclusive use of the data on CPU slot `cpu`.
    ///
    /// # Panics
    /// If CPU `cpu` already holds the lock, or `cpu` is not a CPU slot.
    pub fn with<R>(&self, cpu: usize, access: impl FnOnce(&mut T) -> R) -> R {
        let mut guard = self.lock(cpu);
        access(&mut guard)
    }

    /// Take the lock on CPU slot `cpu` until the returned guard drops.
    ///
    /// # Panics
    /// As [`KernelLock::with`].
    pub fn lock(&self, cpu: usize) -> KernelGuard<'_, T> {
        self.lock_with_wait(cpu).0
    }

    /// Delay joining the FIFO for AP dispatch. A failed poll never reserves
    /// a ticket, so descheduling the poller cannot block the queue head.
    /// Fall back to normal ticket admission after a bounded wait.
    pub fn dispatch_lock(&self, cpu: usize) -> KernelGuard<'_, T> {
        // Short queues get ordinary FIFO service. The two loads are
        // advisory only. Admission still uses the ticket protocol.
        let depth = self
            .next
            .load(Ordering::Relaxed)
            .wrapping_sub(self.serving.load(Ordering::Relaxed));
        if depth < 16 {
            return self.lock(cpu);
        }
        for _ in 0..4096 {
            core::hint::spin_loop();
            if self.next.load(Ordering::Relaxed) == self.serving.load(Ordering::Relaxed)
                && let Some(guard) = self.try_lock(cpu)
            {
                self.waits.fetch_add(1, Ordering::Relaxed);
                return guard;
            }
        }
        let (guard, waited) = self.lock_with_wait(cpu);
        if !waited {
            self.waits.fetch_add(1, Ordering::Relaxed);
        }
        guard
    }

    /// Acquire as in [`Self::lock`] and report whether this ticket had to
    /// wait. The flag uses the same initial observation as the global count.
    pub fn lock_with_wait(&self, cpu: usize) -> (KernelGuard<'_, T>, bool) {
        let (ticket, waited) = self.reserve(cpu);
        (ticket.enter(), waited)
    }

    /// Join the FIFO. The flag reports initial contention. The caller
    /// must enter the returned ticket, even if its original work is gone.
    pub fn reserve(&self, cpu: usize) -> (KernelTicket<'_, T>, bool) {
        assert!(cpu < MAX_CPUS, "CPU slot out of range");
        #[cfg(any(test, feature = "lock-profile"))]
        if let Some(attempts) = self.attempts {
            attempts[cpu].fetch_add(1, Ordering::Relaxed);
        }
        let me = cpu as u32 + 1;
        // Only this CPU can store its own slot, so this read is exact.
        assert_ne!(
            self.holder.load(Ordering::Relaxed),
            me,
            "kernel lock re-entered on its holder"
        );
        // Reservations may outlive a stack frame. Never allocate a
        // duplicate live ticket, even if a caller forgets a reservation.
        // A correct CPU holds at most one position in this FIFO.
        let ticket = loop {
            let next = self.next.load(Ordering::Relaxed);
            if next.wrapping_sub(self.serving.load(Ordering::Acquire)) < MAX_CPUS as u32
                && self
                    .next
                    .compare_exchange_weak(
                        next,
                        next.wrapping_add(1),
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    )
                    .is_ok()
            {
                break next;
            }
            core::hint::spin_loop();
        };
        let waited = self.serving.load(Ordering::Acquire) != ticket;
        if waited {
            self.waits.fetch_add(1, Ordering::Relaxed);
        }
        (
            KernelTicket {
                lock: self,
                number: ticket,
                owner: me,
            },
            waited,
        )
    }

    /// Take the lock on CPU slot `cpu` only if no CPU holds it or waits for
    /// it. Unlike [`KernelLock::lock`], this never queues behind a holder, so
    /// a CPU that a holder may be waiting for can poll it and give up.
    ///
    /// # Panics
    /// As [`KernelLock::with`].
    pub fn try_lock(&self, cpu: usize) -> Option<KernelGuard<'_, T>> {
        assert!(cpu < MAX_CPUS, "CPU slot out of range");
        #[cfg(any(test, feature = "lock-profile"))]
        if let Some(attempts) = self.attempts {
            attempts[cpu].fetch_add(1, Ordering::Relaxed);
        }
        let me = cpu as u32 + 1;
        // Only this CPU can store its own slot, so this read is exact.
        assert_ne!(
            self.holder.load(Ordering::Relaxed),
            me,
            "kernel lock re-entered on its holder"
        );
        // The next ticket equals the one being served only while the lock
        // is free and nobody waits. Taking that ticket takes the lock; the
        // acquire load pairs with the last holder's release.
        let serving = self.serving.load(Ordering::Acquire);
        self.next
            .compare_exchange(
                serving,
                serving.wrapping_add(1),
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .ok()?;
        self.holder.store(me, Ordering::Relaxed);
        self.acquisitions.fetch_add(1, Ordering::Relaxed);
        Some(KernelGuard { lock: self })
    }

    /// The CPU slot that holds the lock now, if any.
    pub fn holder(&self) -> Option<usize> {
        self.holder
            .load(Ordering::Relaxed)
            .checked_sub(1)
            .map(|slot| slot as usize)
    }

    /// The uses counted since the last reset.
    pub fn counts(&self) -> LockCounts {
        LockCounts {
            acquisitions: self.acquisitions.load(Ordering::Relaxed),
            waits: self.waits.load(Ordering::Relaxed),
        }
    }

    pub fn reset_counts(&self) {
        self.acquisitions.store(0, Ordering::Relaxed);
        self.waits.store(0, Ordering::Relaxed);
    }
}

/// Startup mode in RCX that selects the first user program's IPC task. RDI
/// holds the task's identifier. Odd identifiers are clients and even ones
/// echo servers of the client below them.
pub const USER_IPC_MODE: u64 = 0x4950;
/// A finished IPC task exits with this value XOR its identifier in RAX.
pub const USER_IPC_MARKER: u64 = 0x4e4f_5641_4950_0000;
/// Messages each client sends and expects back incremented.
pub const USER_IPC_ROUNDS: u64 = 16;

/// What the AP that serves an IPC call does with the caller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChannelCall {
    /// Return this reply and keep the caller runnable. If the peer was
    /// parked, it is now ready and the server queues it.
    Done {
        reply: crate::ipc::Reply,
        wake: bool,
    },
    /// The receive must wait. The caller leaves the run queues; after it
    /// releases execution, its server calls [`Channel::parked`].
    Park,
}

/// A receiver's wait on its channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Wait {
    None,
    /// The receive is waiting, and the CPU that took it still owns the task.
    Parking,
    /// The receiver released the task, and it is out of every queue.
    Parked,
    /// A reply arrived while the receiver still owned the task. Its server
    /// queues it.
    Woken(crate::ipc::Reply),
    /// The task is queued, or about to be, with this reply to deliver.
    Ready(crate::ipc::Reply),
}

/// Two tasks connected by two one-word mailboxes: role 0 sends on mailbox 0
/// and receives on mailbox 1, and role 1 the reverse. A receive on an empty
/// mailbox parks the task off the run queues until a send or the sender's
/// exit wakes it. Every call runs under the channel's lock, on whichever
/// CPU runs the caller.
///
/// A parked task is handed between CPUs without a lost or doubled wakeup.
/// The CPU that takes the receive marks it parking while it still owns the
/// task, releases the task, then calls [`Channel::parked`]. A sender that
/// finds the wait parking leaves the reply for that call, which then queues
/// the task. A sender that finds it parked queues the task itself. The CPU
/// that next runs the task takes the reply with [`Channel::resume`].
pub struct Channel {
    mailboxes: [crate::ipc::Mailbox; 2],
    waits: [Wait; 2],
}

impl Channel {
    /// The handles of each role: its send handle, then its receive handle.
    pub const HANDLES: [(u64, u64); 2] = [
        (crate::user::SEND_HANDLE, crate::user::REPLY_RECEIVE_HANDLE),
        (crate::user::REPLY_SEND_HANDLE, crate::user::RECEIVE_HANDLE),
    ];

    pub const fn new() -> Self {
        Self {
            mailboxes: [crate::ipc::Mailbox::new(), crate::ipc::Mailbox::new()],
            waits: [Wait::None; 2],
        }
    }

    /// Serve an IPC call by the task in `role`, which its CPU still owns.
    pub fn call(&mut self, role: usize, operation: u64, handle: u64, value: u64) -> ChannelCall {
        use crate::ipc::{Capability, EMPTY, RECEIVE, RECEIVE_WAIT, Right, SEND};
        assert_eq!(self.waits[role], Wait::None, "a waiting task made a call");
        let (send, receive) = Self::HANDLES[role];
        let (capability, mailbox) = if handle == receive {
            (
                Capability {
                    handle,
                    right: Right::Receive,
                },
                1 - role,
            )
        } else {
            (
                Capability {
                    handle: send,
                    right: Right::Send,
                },
                role,
            )
        };
        let reply = self.mailboxes[mailbox].call(capability, operation, handle, value);
        if operation == RECEIVE_WAIT && handle == receive && reply.status == EMPTY {
            self.waits[role] = Wait::Parking;
            return ChannelCall::Park;
        }
        let delivered = operation == SEND && handle == send && reply.status == crate::ipc::OK;
        let wake = delivered
            && self.deliver(1 - role, |mailboxes| {
                mailboxes[role].call(
                    Capability {
                        handle: Self::HANDLES[1 - role].1,
                        right: Right::Receive,
                    },
                    RECEIVE,
                    Self::HANDLES[1 - role].1,
                    0,
                )
            });
        ChannelCall::Done { reply, wake }
    }

    /// After releasing a parking task, learn whether it was woken meanwhile.
    /// Returns true if its server must queue it now.
    pub fn parked(&mut self, role: usize) -> bool {
        match self.waits[role] {
            Wait::Parking => {
                self.waits[role] = Wait::Parked;
                false
            }
            Wait::Woken(reply) => {
                self.waits[role] = Wait::Ready(reply);
                true
            }
            wait => panic!("unexpected wait {wait:?} after parking"),
        }
    }

    /// Before a task's next slice, take the reply that woke it, if any.
    pub fn resume(&mut self, role: usize) -> Option<crate::ipc::Reply> {
        match self.waits[role] {
            Wait::Ready(reply) => {
                self.waits[role] = Wait::None;
                Some(reply)
            }
            Wait::None => None,
            wait => panic!("a waiting task was scheduled: {wait:?}"),
        }
    }

    /// The task in `role` exits: revoke both of its mailbox sides. Returns
    /// true if this woke a parked peer, which the caller must queue.
    pub fn close(&mut self, role: usize) -> bool {
        use crate::ipc::Right;
        self.mailboxes[role].close(Right::Send);
        self.mailboxes[1 - role].close(Right::Receive);
        self.waits[role] = Wait::None;
        self.deliver(1 - role, |_| crate::ipc::Reply::status(crate::ipc::CLOSED))
    }

    /// Give a waiting receiver its reply. Returns true if its server must
    /// queue it now.
    fn deliver(
        &mut self,
        role: usize,
        reply: impl FnOnce(&mut [crate::ipc::Mailbox; 2]) -> crate::ipc::Reply,
    ) -> bool {
        match self.waits[role] {
            Wait::Parking => {
                self.waits[role] = Wait::Woken(reply(&mut self.mailboxes));
                false
            }
            Wait::Parked => {
                self.waits[role] = Wait::Ready(reply(&mut self.mailboxes));
                true
            }
            _ => false,
        }
    }
}

impl Default for Channel {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[test]
fn runtime_watch_distinguishes_callers_and_counts_deferred_and_failed_attempts() {
    static WATCH: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
    let runtime = KernelLock::new(()).tracking(&WATCH);
    let other = KernelLock::new(());
    let guard = runtime.lock(0);
    assert!(runtime.try_lock(1).is_none());
    let (ticket, waited) = runtime.reserve(1);
    assert!(waited);
    assert_eq!(WATCH[1].load(Ordering::Relaxed), 2);
    drop(guard);
    drop(ticket.enter());
    other.with(0, |_| ());
    runtime.reset_counts();
    assert_eq!(WATCH[0].load(Ordering::Relaxed), 1);
    assert_eq!(WATCH[1].load(Ordering::Relaxed), 2);
}

/// Bounded FIFO for continuations owned by a single dispatch guard.
/// No internal synchronization. A full queue leaves ownership with the caller.
pub struct LocalFifo<T, const N: usize> {
    cells: [Option<T>; N],
    head: usize,
    count: usize,
}

impl<T, const N: usize> LocalFifo<T, N> {
    pub const fn empty() -> Self {
        assert!(N != 0);
        Self {
            cells: [const { None }; N],
            head: 0,
            count: 0,
        }
    }

    pub fn full(&self) -> bool {
        self.count == N
    }

    pub fn items(&self) -> impl ExactSizeIterator<Item = &T> {
        (0..self.count).map(|i| {
            self.cells[(self.head + i) % N]
                .as_ref()
                .expect("missing continuation")
        })
    }

    /// Construct in the caller's ownership scope only after checking capacity.
    pub fn push_with(&mut self, value: impl FnOnce() -> T) -> bool {
        if self.full() {
            return false;
        }
        let cell = &mut self.cells[(self.head + self.count) % N];
        assert!(cell.is_none());
        *cell = Some(value());
        self.count += 1;
        true
    }

    /// Consume in place on small interrupt stacks. Never materialize a
    /// temporary copy of T while walking the queue.
    pub fn drain_in_place(&mut self, mut consume: impl FnMut(&mut T)) {
        while self.count != 0 {
            let cell = &mut self.cells[self.head];
            consume(cell.as_mut().expect("missing continuation"));
            *cell = None;
            self.head = (self.head + 1) % N;
            self.count -= 1;
        }
    }

    pub fn pop(&mut self) -> Option<T> {
        if self.count == 0 {
            return None;
        }
        let value = self.cells[self.head].take().expect("missing continuation");
        self.head = (self.head + 1) % N;
        self.count -= 1;
        Some(value)
    }
}

#[test]
fn local_fifo_wraparound_and_failed_admission_preserve_ownership() {
    let mut q = LocalFifo::<u64, 3>::empty();
    for i in 0..3 {
        assert!(q.push_with(|| i));
    }
    for i in 0..100 {
        assert!(!q.push_with(|| panic!("detached a rejected task")));
        assert!(q.items().copied().eq(i..i + 3));
        assert_eq!(q.pop(), Some(i));
        assert!(q.push_with(|| i + 3));
    }
    let mut expected = 100;
    q.drain_in_place(|entry| {
        assert_eq!(*entry, expected);
        expected += 1;
    });
    assert_eq!(expected, 103);
    assert!(q.push_with(|| 103));
    assert_eq!(q.pop(), Some(103));
    assert_eq!(q.pop(), None);
}

impl<T, const N: usize> LocalFifo<T, N> {
    pub fn front_mut(&mut self) -> Option<&mut T> {
        self.cells[self.head].as_mut()
    }

    /// Promote the first best waiter, preserving the order of all others.
    /// The caller may exchange the selected record with an older head.
    pub fn prefer(&mut self, before: impl Fn(&T, &T) -> bool) -> Option<&mut T> {
        let mut items = self.items().enumerate();
        let first = items.next()?;
        let (best, _) = items.fold(
            first,
            |best, item| {
                if before(item.1, best.1) { item } else { best }
            },
        );
        for i in (1..=best).rev() {
            self.cells
                .swap((self.head + i) % N, (self.head + i - 1) % N);
        }
        self.cells[self.head].as_mut()
    }
}

#[test]
fn local_priority_keeps_equal_payers_in_order_across_wrap() {
    let mut queue = LocalFifo::<(u8, u8), 4>::empty();
    for head in 0..4 {
        for i in 0..head {
            assert!(queue.push_with(|| (0, i)));
            assert_eq!(queue.pop(), Some((0, i)));
        }
        for item in [(3, 0), (2, 1), (1, 2), (1, 3)] {
            assert!(queue.push_with(|| item));
        }
        let earlier = |a: &(u8, u8), b: &(u8, u8)| a.0 < b.0;
        assert_eq!(queue.prefer(earlier).copied(), Some((1, 2)));
        assert_eq!(queue.pop(), Some((1, 2)));
        assert_eq!(queue.prefer(earlier).copied(), Some((1, 3)));
        assert_eq!(queue.pop(), Some((1, 3)));
        assert_eq!(queue.pop(), Some((3, 0)));
        assert_eq!(queue.pop(), Some((2, 1)));
        assert!(queue.prefer(earlier).is_none());
    }
}

/// Scope of runnable work outside a detached BSP queue. A remote
/// ordinary queue can stay with its busy owner until placement expires.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BspCompetition {
    Empty,
    Remote,
    Shared,
}

impl BspCompetition {
    pub fn classify(
        ordinary: CpuMask,
        bsp: usize,
        guaranteed: bool,
        idle: impl FnOnce() -> bool,
    ) -> Self {
        if guaranteed || ordinary.contains(bsp) {
            Self::Shared
        } else if ordinary.is_empty() {
            Self::Empty
        } else if idle() {
            Self::Shared
        } else {
            Self::Remote
        }
    }

    pub fn permits(self, expired: bool) -> bool {
        self == Self::Empty || (self == Self::Remote && !expired)
    }
}

#[test]
fn remote_placement_never_defers_guarantees_refill_or_expiry() {
    for bits in 0u8..32 {
        let mut ordinary = CpuMask::EMPTY;
        let (local, remote, guaranteed, idle, expired) = (
            bits & 1 != 0,
            bits & 2 != 0,
            bits & 4 != 0,
            bits & 8 != 0,
            bits & 16 != 0,
        );
        if local {
            ordinary.insert(0);
        }
        if remote {
            ordinary.insert(2);
        }
        let state = BspCompetition::classify(ordinary, 0, guaranteed, || {
            assert!(remote && !local && !guaranteed);
            idle
        });
        assert_eq!(
            state.permits(expired),
            !(local || guaranteed || (remote && (idle || expired)))
        );
    }
}

/// Shared placement is a refill source. A remote ordinary queue is
/// stealable, but its owner is responsible for servicing it first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApPlacement {
    Empty,
    Shared,
    Remote(CpuMask),
}

impl ApPlacement {
    pub fn classify(
        cpu: usize,
        candidates: CpuMask,
        peers: impl FnOnce(CpuMask) -> CpuMask,
    ) -> Self {
        if candidates.contains(cpu) {
            return Self::Shared;
        }
        if candidates.is_empty() {
            return Self::Empty;
        }
        let eligible = peers(candidates);
        if eligible.is_empty() {
            Self::Empty
        } else {
            Self::Remote(eligible)
        }
    }

    /// Only after recall, guarantees and budget have been checked. In
    /// either pressure case the queue must supply a distinct successor.
    pub fn local_turn(self, timer: bool, relay: bool, idle: impl FnOnce() -> bool) -> bool {
        match self {
            Self::Empty => true,
            Self::Shared => !timer && relay && !idle(),
            Self::Remote(_) => !idle(),
        }
    }
}

#[test]
fn local_dispatch_separates_owner_refill_from_idle_stealing() {
    use ApPlacement::*;
    for flags in 0u8..64 {
        let mut mask = CpuMask::EMPTY;
        if flags & 1 != 0 {
            mask.insert(1);
        }
        if flags & 2 != 0 {
            mask.insert(2);
        }
        let placement = ApPlacement::classify(1, mask, |mut peers| {
            if flags & 4 != 0 {
                peers.remove(2);
            }
            peers
        });
        let own = flags & 1 != 0;
        let remote = flags & 6 == 2;
        let timer = flags & 8 != 0;
        let relay = flags & 16 != 0;
        let idle = flags & 32 != 0;
        assert_eq!(placement != Empty, own || remote);
        assert_eq!(placement == Shared, own);
        assert_eq!(placement == Remote(CpuMask::only(2)), !own && remote);
        assert_eq!(
            placement.local_turn(timer, relay, || idle),
            (!own && !remote) || (!idle && (!own || (!timer && relay)))
        );
    }
}

/// Single writer on the observing CPU, IRQs masked. The sample is a
/// scheduling hint only. It carries no slot identity or execution rights.
pub struct OwnerSample {
    dequeues: [AtomicU8; MAX_CPUS],
}

impl OwnerSample {
    pub const fn empty() -> Self {
        Self {
            dequeues: [const { AtomicU8::new(0) }; MAX_CPUS],
        }
    }

    pub fn reset(&self) {
        for count in &self.dequeues {
            count.store(0, Ordering::Relaxed);
        }
    }

    /// Every eligible owner must have removed work since its previous
    /// observation. A whole number of 256 removals conservatively falls
    /// back. Count equality never authorizes a transfer or task reuse.
    pub fn observe(&self, pressure: ApPlacement, read: impl Fn(usize) -> u64) -> ApPlacement {
        let ApPlacement::Remote(owners) = pressure else {
            return pressure;
        };
        let mut advanced = true;
        for owner in owners.iter() {
            let count = read(owner) as u8;
            advanced &= count != self.dequeues[owner].load(Ordering::Relaxed);
            self.dequeues[owner].store(count, Ordering::Relaxed);
        }
        if advanced {
            pressure
        } else {
            ApPlacement::Shared
        }
    }
}

#[test]
fn stopped_owner_cannot_fund_repeated_local_switches() {
    use ApPlacement::*;
    let sample = OwnerSample::empty();
    let a = Remote(CpuMask::only(2));
    let b = Remote(CpuMask::only(3));
    let both = ApPlacement::classify(1, CpuMask::only(2) | CpuMask::only(3), |m| m);
    assert_eq!(sample.observe(a, |_| 0), Shared);
    assert_eq!(sample.observe(a, |_| 5), a);
    assert_eq!(sample.observe(b, |_| 7), b);
    assert_eq!(sample.observe(a, |_| 5), Shared);
    assert_eq!(sample.observe(both, |_| 7), Shared);
    assert_eq!(sample.observe(both, |_| 8), both);
    assert_eq!(sample.observe(a, |_| 264), Shared);
    assert_eq!(sample.observe(a, |_| 511), a);
    assert_eq!(sample.observe(a, |_| 512), a);
    sample.reset();
    assert_eq!(sample.observe(b, |_| 0), Shared);
}

/// A bound on ranking work, independent of the number of ready tasks.
pub const ORDINARY_WINDOW: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Shared,
    Window,
    Backlog,
}

/// A committed frame can join an active dispatcher. The caller also
/// validates CPU policy, authority, the payer and the task's root.
pub fn admission(
    owner: usize,
    local_loans: usize,
    placed: CpuMask,
    idle: CpuMask,
    guaranteed: bool,
) -> Admission {
    if local_loans == 0 || placed.contains(owner) || !idle.is_empty() || guaranteed {
        Admission::Shared
    } else if local_loans < ORDINARY_WINDOW {
        Admission::Window
    } else {
        Admission::Backlog
    }
}

/// Can the receiver join the first ranking window?
pub fn accepts_local_wake(
    owner: usize,
    local_loans: usize,
    placed: CpuMask,
    idle: CpuMask,
    guaranteed: bool,
) -> bool {
    admission(owner, local_loans, placed, idle, guaranteed) == Admission::Window
}

#[test]
fn wake_does_not_skip_refill_priority_or_overflow_the_selection_window() {
    for n in [
        0,
        1,
        ORDINARY_WINDOW - 1,
        ORDINARY_WINDOW,
        ORDINARY_WINDOW + 1,
    ] {
        for flags in 0..8 {
            let mut placed = CpuMask::only(2);
            if flags & 1 != 0 {
                placed.insert(1);
            }
            let idle = if flags & 2 == 0 {
                CpuMask::EMPTY
            } else {
                CpuMask::only(2)
            };
            assert_eq!(
                accepts_local_wake(1, n, placed, idle, flags & 4 != 0),
                n > 0 && n < ORDINARY_WINDOW && flags == 0
            );
        }
    }
}
