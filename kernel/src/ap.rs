use core::{
    fmt::Write,
    sync::atomic::{AtomicU8, Ordering},
};
use nova_abi::{
    FRAME_SIZE, FrameAllocator,
    acpi::{MAX_PROCESSORS, Topology},
    smp::{CpuMask, Mailbox},
};
use nova_boot::mp::{self, Handoff};
use nova_hal::x86::{
    self, ap,
    lapic::{self, Mode},
};

use crate::paging::{AP_STACK_ADDRESS, FrameWindow, LOCAL_APIC_ADDRESS};

mod call_probe;
mod ipc_probe;
pub(crate) mod loans;
pub(crate) mod observer;
mod queue_probe;
mod residency_probe;
mod shootdown;
mod slices;
mod user_probe;
pub(crate) use call_probe::verify as verify_system_calls;
pub(crate) use ipc_probe::verify as verify_ipc;
pub(crate) use queue_probe::verify as verify_run_queue;
pub(crate) use residency_probe::verify as verify_task_residency;
pub(crate) use user_probe::verify as verify_user_dispatch;

const MAX_SECONDARIES: usize = MAX_PROCESSORS - 1;
const PAGE: usize = FRAME_SIZE as usize;
const STACK_BYTES: usize = 16 * 1024;
const EMERGENCY_BYTES: usize = 8 * 1024;
const STARTING: u8 = 1;
const PARKED: u8 = 2;
const FAILED: u8 = 3;
const POLL_LIMIT: usize = 50_000_000;
const INTERRUPT_ROUNDS: u32 = 2;
const TIMER_INITIAL_COUNT: u32 = 250_000;
/// The running record's generation while an AP runs a lent ordinary task.
const LOAN_GENERATION: u64 = u64::MAX;
const PAGE_FAULT: u64 = 14;

// Each AP's stack slot in the AP stack region: a guard page, the kernel
// stack, a guard page and the emergency stack used by IST entries.
const STACK_OFFSET: usize = PAGE;
const EMERGENCY_OFFSET: usize = STACK_OFFSET + STACK_BYTES + PAGE;
// Place permanent dispatch storage above the emergency stack. Neither
// stack guard nor the range checks in slot_for_stack include this bank.
const BANK_OFFSET: usize = EMERGENCY_OFFSET + EMERGENCY_BYTES;
const BANK_BYTES: usize = loans::BANK_BYTES.next_multiple_of(PAGE);
const STACK_SLOT_BYTES: usize = BANK_OFFSET + BANK_BYTES;
const _: () = assert!(
    MAX_SECONDARIES * STACK_SLOT_BYTES <= 1 << 39
        && STACK_BYTES.is_multiple_of(PAGE)
        && EMERGENCY_BYTES.is_multiple_of(PAGE)
);

fn stack_slot(index: usize) -> u64 {
    assert!(index < MAX_SECONDARIES);
    AP_STACK_ADDRESS + (index * STACK_SLOT_BYTES) as u64
}

/// The pages of AP `index`'s stack slot that the private root maps. The
/// guard pages below each stack stay absent.
pub fn stack_pages(index: usize) -> impl Iterator<Item = u64> {
    let base = stack_slot(index);
    [
        (STACK_OFFSET, STACK_BYTES),
        (EMERGENCY_OFFSET, EMERGENCY_BYTES),
        (BANK_OFFSET, BANK_BYTES),
    ]
    .into_iter()
    .flat_map(move |(offset, bytes)| {
        (base + offset as u64..base + (offset + bytes) as u64).step_by(PAGE)
    })
}

#[derive(Clone, Copy)]
struct Launch {
    root: u64,
    apic_id: u32,
    cpu_slot: usize,
    base: u64,
    local_apic: Option<Mode>,
}

impl Launch {
    fn stack(&self) -> u64 {
        self.base + STACK_OFFSET as u64
    }

    fn emergency(&self) -> u64 {
        self.base + EMERGENCY_OFFSET as u64
    }
}

#[derive(Clone, Copy)]
struct Observation {
    rsp: u64,
    stack_guard_ist: u64,
    emergency_guard_ist: u64,
    interruptible: bool,
}

struct Slot {
    launch: Launch,
    result: Observation,
    state: AtomicU8,
    descriptors: ap::Descriptors,
    events: lapic::Events,
    sample: Mailbox,
    // The AP task this AP is running, and the mailbox generation that asked
    // for the slice or zero for a queued task. Only the AP accesses them,
    // from its command loop and its ring-three entry.
    running: (usize, u64),
    // Only the owning AP transfers a validated exit or blocking call
    // from its interrupt stack to the kernel stack. IF stays clear.
    #[cfg(feature = "serial-console")]
    control: core::mem::MaybeUninit<(x86::UserContext, u64)>,
}

impl Slot {
    const fn new() -> Self {
        Self {
            launch: Launch {
                root: 0,
                apic_id: 0,
                cpu_slot: 0,
                base: 0,
                local_apic: None,
            },
            result: Observation {
                rsp: 0,
                stack_guard_ist: 0,
                emergency_guard_ist: 0,
                interruptible: false,
            },
            state: AtomicU8::new(0),
            #[cfg(feature = "serial-console")]
            control: core::mem::MaybeUninit::uninit(),
            descriptors: ap::Descriptors::EMPTY,
            events: lapic::Events::new(),
            sample: Mailbox::new(),
            running: (0, 0),
        }
    }
}

const NO_APIC: u8 = 0;
const XAPIC: u8 = 1;
const X2APIC: u8 = 2;

// How every CPU reaches its local APIC. The BSP stores it once in `launch`
// before it releases any AP and never changes it, so every later reader on
// any CPU sees the final value.
static APIC_MODE: AtomicU8 = AtomicU8::new(NO_APIC);

/// The executing CPU's local APIC in the mode the BSP confirmed at startup.
///
/// # Safety
/// Call in ring zero on a CPU whose local APIC startup confirmed: the BSP
/// after `launch` found receivers, or a ready AP. In xAPIC mode the active
/// root must map the aperture at `LOCAL_APIC_ADDRESS`.
pub(crate) unsafe fn this_apic() -> lapic::LocalApic {
    match APIC_MODE.load(Ordering::Acquire) {
        // SAFETY: Every CPU enabled the confirmed xAPIC aperture, which the
        // caller's root maps uncacheable and supervisor-only.
        XAPIC => unsafe { lapic::LocalApic::new(LOCAL_APIC_ADDRESS) },
        // SAFETY: Every CPU confirmed that its local APIC is in x2APIC mode.
        X2APIC => unsafe { lapic::LocalApic::x2apic() },
        _ => panic!("local APIC mode was not confirmed"),
    }
}

// Each slot has one BSP producer of launch data and one AP owner of its
// descriptors and result. The state atomically publishes those fields.
// Slots and stack frames are never reclaimed, including after timeout.
static mut SLOTS: [Slot; MAX_SECONDARIES] = [const { Slot::new() }; MAX_SECONDARIES];

/// Timer ticks on this machine for `ticks` of QEMU's 1 GHz APIC clock
/// divided by 16. A physical APIC clock is usually 24 to 200 MHz.
#[inline]
pub(crate) fn timer_ticks(ticks: u32) -> u32 {
    #[cfg(feature = "hardware")]
    let ticks = crate::hardware::timer_ticks(ticks);
    ticks
}

/// One AP that completed the boot interrupt and shared-mapping checks, and
/// a second one when the machine has it. Every AP passed those checks.
pub(crate) struct ReadyAp {
    index: usize,
    id: u32,
    peer: Option<(usize, u32)>,
    count: usize,
}

/// # Safety
/// Exactly one BSP call under the private root, before task scheduling. The
/// root, all slots, and loader memory must remain reserved for the boot.
pub unsafe fn launch(
    window: &mut FrameWindow,
    allocator: &mut FrameAllocator<'_>,
    root: u64,
    topology: Option<&Topology>,
    handoff: Option<&Handoff>,
    local_apic: Option<Mode>,
    output: &mut impl Write,
) -> Option<ReadyAp> {
    let (Some(topology), Some(handoff)) = (topology, handoff) else {
        writeln!(
            output,
            "AP startup: skipped (ACPI inventory or loader handoff unavailable)."
        )
        .unwrap();
        return None;
    };
    if !topology.matches_handoff(
        handoff.bootstrap_id,
        handoff.cpus().map(|cpu| cpu.processor),
    ) {
        writeln!(
            output,
            "AP startup: skipped (loader CPU list disagrees with ACPI)."
        )
        .unwrap();
        return None;
    }
    let count = handoff.secondaries().count();
    let local_apic = local_apic.filter(|&mode| match mode {
        Mode::Xapic(base) => base == topology.local_apic_address,
        Mode::X2apic => true,
    });
    if let Some(mode) = local_apic {
        let word = match mode {
            Mode::Xapic(_) => XAPIC,
            Mode::X2apic => X2APIC,
        };
        // No AP has been released, so every reader sees only this value.
        APIC_MODE.store(word, Ordering::Release);
        // SAFETY: The BSP confirmed its APIC, runs alone with interrupts
        // masked and has not started its tick.
        #[cfg(feature = "hardware")]
        unsafe {
            crate::hardware::measure_apic_timer(output)
        };
    }
    // A CPU left out of this boot would otherwise spin in the loader and
    // take power and a core's resources from the others. Its descriptor
    // carries no slot, so `loader_entry` halts it.
    for cpu in handoff.spares() {
        // SAFETY: The descriptor is this CPU's, validated by the handoff.
        let _ = unsafe {
            window.publish_loader_word(cpu.goto_address(), loader_entry as *const () as u64)
        };
    }
    if count != 0 {
        // SAFETY: The private root maps one permanent record per task
        // slot when the validated handoff includes secondary processors.
        unsafe { loans::initialize_pool() };
        // SAFETY: No AP has been released and the shared AP-only IDT is immutable afterward.
        unsafe { ap::prepare_idt() };
    }
    let slots = (&raw mut SLOTS).cast::<Slot>();
    for (index, cpu) in handoff.secondaries().enumerate() {
        // SAFETY: The validated handoff has at most MAX_SECONDARIES distinct APs.
        let slot = unsafe { slots.add(index) };
        // The private root maps this slot's stacks for every reported AP.
        let base = stack_slot(index);
        // SAFETY: The active private root mapped a distinct, page-aligned
        // bank for this AP. The BSP owns it until this one-time release.
        unsafe { loans::initialize(index + 1, base + BANK_OFFSET as u64) };
        crate::cpusets::record_cpu(index + 1, cpu.processor.apic_id);
        let launch = Launch {
            root,
            apic_id: cpu.processor.apic_id,
            cpu_slot: index + 1,
            base,
            local_apic,
        };
        // SAFETY: The BSP owns the slot until its release flag is published.
        unsafe { (&raw mut (*slot).launch).write(launch) };
        // SAFETY: The state word is valid and never accessed non-atomically.
        let state = unsafe { &(*slot).state };
        state.store(STARTING, Ordering::Release);
        // SAFETY: The physical fields belong to this CPU's validated loader
        // descriptor. Pass the persistent slot before publishing the entry.
        let result = unsafe {
            window
                .publish_loader_word(cpu.argument_address(), slot.addr() as u64)
                .and_then(|()| {
                    window.publish_loader_word(cpu.goto_address(), loader_entry as *const () as u64)
                })
        };
        if result.is_err() {
            state.store(FAILED, Ordering::Release);
        }
    }
    for _ in 0..POLL_LIMIT {
        if (0..count).all(|index| {
            // SAFETY: Each indexed state is initialized and synchronized atomically.
            unsafe { (*slots.add(index)).state.load(Ordering::Acquire) != STARTING }
        }) {
            break;
        }
        core::hint::spin_loop();
    }
    let mut parked = 0;
    let mut receivers = CpuMask::EMPTY;
    for (index, cpu) in handoff.secondaries().enumerate() {
        // SAFETY: This slot is in bounds. PARKED publishes the AP's entire result.
        let slot = unsafe { slots.add(index) };
        let apic = cpu.processor.apic_id;
        // SAFETY: The in-bounds slot state is accessed atomically.
        let state = unsafe { (*slot).state.load(Ordering::Acquire) };
        match state {
            PARKED => {
                // SAFETY: Only this BSP reads the result and the AP no longer writes it.
                let result = unsafe { (&raw const (*slot).result).read() };
                writeln!(
                    output,
                    "AP {apic}: parked root=0x{root:x} rsp=0x{:x} guard-ist=0x{:x}/0x{:x}.",
                    result.rsp, result.stack_guard_ist, result.emergency_guard_ist
                )
                .unwrap();
                parked += 1;
                if result.interruptible {
                    receivers.insert(index);
                }
            }
            FAILED => writeln!(output, "AP {apic}: startup rejected.").unwrap(),
            _ => writeln!(output, "AP {apic}: startup timed out.").unwrap(),
        }
    }
    writeln!(output, "AP startup: {parked}/{count} parked.").unwrap();
    if let Some(mode) = local_apic
        && !receivers.is_empty()
    {
        let name = match mode {
            Mode::Xapic(_) => "xAPIC",
            Mode::X2apic => "x2APIC",
        };
        writeln!(output, "AP interrupts: {name} mode.").unwrap();
        // SAFETY: The BSP's enabled local APIC agrees with ACPI, the private
        // root maps an xAPIC aperture uncacheable, and interrupts remain
        // masked here.
        let lapic = unsafe { this_apic() };
        // SAFETY: Only this BSP issues IPIs and the receiver mask names APs
        // that have already published their interrupt readiness.
        return unsafe {
            lapic.with_sender(|sender| {
                if !probe_interrupts(sender, handoff, receivers, output)
                    || !shootdown::verify(window, allocator, sender, handoff, output)
                {
                    return None;
                }
                let mut ready = handoff.secondaries().map(|cpu| cpu.processor.apic_id);
                ready.next().map(|id| ReadyAp {
                    index: 0,
                    id,
                    peer: ready.next().map(|id| (1, id)),
                    count,
                })
            })
        };
    } else if count != 0 {
        writeln!(
            output,
            "AP interrupts: skipped (local APIC or receivers unavailable)."
        )
        .unwrap();
    }
    None
}

fn probe_interrupts(
    sender: &lapic::Sender<'_>,
    handoff: &Handoff,
    receivers: CpuMask,
    output: &mut impl Write,
) -> bool {
    let mut eligible = receivers;
    for round in 1..=INTERRUPT_ROUNDS {
        let mut pending = CpuMask::EMPTY;
        for (index, cpu) in handoff.secondaries().enumerate() {
            if eligible.contains(index) && sender.wake(cpu.processor.apic_id) {
                pending.insert(index);
            }
        }
        eligible = pending;
        for _ in 0..POLL_LIMIT {
            let waiting = pending;
            for index in waiting.iter() {
                if events(index).ticks() >= round {
                    pending.remove(index);
                }
            }
            if pending.is_empty() {
                break;
            }
            core::hint::spin_loop();
        }
        for index in pending.iter() {
            eligible.remove(index);
        }
    }
    let mut complete = 0;
    for (index, cpu) in handoff.secondaries().enumerate() {
        if !receivers.contains(index) {
            continue;
        }
        let (wakes, ticks) = (events(index).wakes(), events(index).ticks());
        if eligible.contains(index) && wakes == INTERRUPT_ROUNDS && ticks == INTERRUPT_ROUNDS {
            complete += 1;
        }
        writeln!(
            output,
            "AP {}: wake-ipis={wakes} one-shot-ticks={ticks}.",
            cpu.processor.apic_id
        )
        .unwrap();
    }
    let total = handoff.secondaries().count();
    writeln!(
        output,
        "AP interrupts: {complete}/{total} completed {INTERRUPT_ROUNDS} rounds."
    )
    .unwrap();
    complete == total
}

fn events(index: usize) -> &'static lapic::Events {
    assert!(index < MAX_SECONDARIES);
    let slots = (&raw const SLOTS).cast::<Slot>();
    // SAFETY: All event slots are permanently reserved and use atomic fields.
    unsafe { &(*slots.add(index)).events }
}

fn samples(index: usize) -> &'static Mailbox {
    assert!(index < MAX_SECONDARIES);
    let slots = (&raw const SLOTS).cast::<Slot>();
    // SAFETY: Each persistent mailbox is shared through atomic fields only.
    unsafe { &(*slots.add(index)).sample }
}

unsafe extern "C" fn loader_entry(entry: *const mp::Entry) -> ! {
    // SAFETY: Limine invokes this entry with the AP's live descriptor and its
    // loader root. The BSP already published the persistent slot address.
    let slot = unsafe { mp::argument(entry) } as *mut Slot;
    if slot.is_null() {
        nova_hal::halt();
    }
    // SAFETY: The slot came from the BSP and STARTING publishes its launch data.
    let state = unsafe { &(*slot).state };
    if state.load(Ordering::Acquire) != STARTING {
        nova_hal::halt();
    }
    // SAFETY: The launch data is immutable after publication.
    let launch = unsafe { (&raw const (*slot).launch).read() };
    // SAFETY: Limine enters this AP in long mode with interrupts masked.
    let paging = unsafe {
        #[cfg(feature = "hardware")]
        x86::normalize_paging_mode();
        x86::check_paging_mode()
    };
    if !ap::interrupts_masked() || x86::local_apic_id() != Some(launch.apic_id) || paging.is_err() {
        state.store(FAILED, Ordering::Release);
        nova_hal::halt();
    }
    let stack_top = launch.stack() + STACK_BYTES as u64;
    let emergency_top = launch.emergency() + EMERGENCY_BYTES as u64;
    // SAFETY: The AP owns its descriptor storage and stacks. Both roots map
    // the slot, the descriptors and the AP-only handlers. Only the private
    // root maps the stacks: the switch loads RSP and then CR3 with no stack
    // access between them, and interrupts stay masked.
    unsafe {
        ap::install(&raw mut (*slot).descriptors, stack_top, emergency_top);
        x86::enter_address_space(launch.root, stack_top as usize, private_entry, slot.cast())
    }
}

extern "C" fn private_entry(expected_root: u64, slot: *mut ()) -> ! {
    let slot = slot.cast::<Slot>();
    // SAFETY: The AP trampoline supplies its persistent initialized slot.
    let launch = unsafe { (&raw const (*slot).launch).read() };
    let rsp = ap::stack_pointer();
    let stack = launch.stack()..launch.stack() + STACK_BYTES as u64;
    let emergency = launch.emergency()..launch.emergency() + EMERGENCY_BYTES as u64;
    // SAFETY: This AP is in ring zero with its private descriptors installed.
    let registers_match =
        unsafe { x86::active_root() == expected_root && x86::task_register() == x86::TSS_SELECTOR };
    if !registers_match || !stack.contains(&rsp) || !ap::interrupts_masked() {
        // SAFETY: The slot state lives through the boot and is always atomic.
        unsafe { (*slot).state.store(FAILED, Ordering::Release) };
        nova_hal::halt();
    }
    // SAFETY: These canonical guard pages were omitted from the private root
    // and the active AP-only #PF handler returns on this CPU's IST.
    let (stack_guard_ist, emergency_guard_ist) = unsafe {
        (
            ap::probe_guard(stack.start - FRAME_SIZE),
            ap::probe_guard(emergency.start - FRAME_SIZE),
        )
    };
    if !emergency.contains(&stack_guard_ist) || !emergency.contains(&emergency_guard_ist) {
        // SAFETY: The slot state lives through the boot and is always atomic.
        unsafe { (*slot).state.store(FAILED, Ordering::Release) };
        nova_hal::halt();
    }
    // SAFETY: This AP is in ring zero and still has interrupts masked.
    let mode = unsafe { lapic::enabled_mode() };
    let lapic = if launch.local_apic.is_some() && mode == launch.local_apic {
        // SAFETY: Both CPUs confirmed the same local APIC mode. An xAPIC
        // aperture is mapped uncacheable and supervisor-only in the private
        // root, which the BSP recorded before it released this AP.
        Some(unsafe { this_apic() })
    } else {
        None
    };
    // SAFETY: The AP owns this persistent event slot. The BSP only reads counters.
    let events = unsafe { &(*slot).events };
    if let Some(lapic) = &lapic {
        // SAFETY: The AP's IDT is active, GS is local, and IF is still clear.
        unsafe { lapic.enable_receiver(events) };
    }
    // SAFETY: This AP alone writes its result and publishes it to the BSP.
    unsafe {
        (&raw mut (*slot).result).write(Observation {
            rsp,
            stack_guard_ist,
            emergency_guard_ist,
            interruptible: lapic.is_some(),
        });
        (*slot).state.store(PARKED, Ordering::Release);
    }
    if lapic.is_some() {
        // SAFETY: This AP enabled its receiver and published PARKED.
        unsafe { serve(slot) };
    }
    nova_hal::halt();
}

/// The AP command loop. It starts afresh after every user slice because
/// entering ring three abandons the previous kernel stack.
///
/// # Safety
/// Call on the AP that owns `slot`, in ring zero on the bootstrap root with
/// interrupts masked, after its local APIC receiver is enabled.
unsafe fn serve(slot: *mut Slot) -> ! {
    // SAFETY: The launch data is immutable after publication.
    let launch = unsafe { (&raw const (*slot).launch).read() };
    // SAFETY: The receiver check confirmed this AP's local APIC mode, and
    // the bootstrap root maps an xAPIC aperture.
    let lapic = unsafe { this_apic() };
    // SAFETY: The AP owns this persistent event slot. The BSP only reads counters.
    let events = unsafe { &(*slot).events };
    // SAFETY: This AP is the sole receiver for its persistent sample mailbox.
    let sample = unsafe { &(*slot).sample };
    let mut seen = events.wakes();
    loop {
        let wakes = events.wakes();
        // Check for a request on every pass: one can arrive while this loop
        // restarts after a user slice, before its wake is counted here.
        if let Some((generation, operation)) = sample.pending() {
            let answer = match operation {
                // SAFETY: The BSP retains the read-only probe page until it
                // sees this generation's answer.
                0 => unsafe { crate::paging::read_shared_probe() },
                user_probe::RUN | user_probe::RUN_TIMED | user_probe::PING => {
                    // SAFETY: The BSP published the user probe and keeps it
                    // until it retires the task. A started slice does not
                    // return; its ring-three entry answers this generation.
                    unsafe {
                        (&raw mut (*slot).running).write((user_probe::TASK, generation));
                        user_probe::command(operation, launch.cpu_slot, launch.root, &lapic)
                    }
                }
                // SAFETY: The BSP publishes only the disposable task probe and
                // keeps it alive until this AP has left it.
                _ => unsafe { residency_probe::command(operation, launch.cpu_slot, launch.root) },
            };
            sample.complete(generation, answer);
        // SAFETY: This AP owns `slot` and is on the bootstrap root with
        // interrupts masked.
        } else if unsafe { start_loan(slot, &launch, &lapic) } {
            // The AP could not take the offered task and returned it. It
            // takes no other at once.
            // SAFETY: This AP is on the bootstrap root with interrupts
            // masked.
            unsafe { settle_loan(launch.cpu_slot, false, launch.root) };
        } else if let Some(id) = queue_probe::next(launch.cpu_slot) {
            // SAFETY: The BSP published every queued task and keeps it until
            // the task exits. A started slice does not return.
            unsafe {
                (&raw mut (*slot).running).write((id, 0));
                slices::start(
                    id,
                    launch.cpu_slot,
                    launch.root,
                    &lapic,
                    Some(timer_ticks(user_probe::PREEMPT_TICKS)),
                    queue_probe::prepare,
                )
            };
            // This AP never claimed the refused task.
            queue_probe::refused();
        // SAFETY: This AP is in ring zero on the bootstrap root with
        // interrupts masked.
        } else if unsafe { observer::serve(launch.cpu_slot, launch.root) } {
            // The program ended and the BSP stopped the observer.
        } else if wakes != seen {
            lapic.arm_one_shot(timer_ticks(TIMER_INITIAL_COUNT));
        }
        seen = wakes;
        // Take a task placed on this AP, or steal one placed on another, at
        // the next pass (ADR 0118).
        if !loans::offered(launch.cpu_slot) && crate::tasks::placed_for(launch.cpu_slot) {
            // SAFETY: This AP is on the bootstrap root with interrupts
            // masked.
            unsafe { settle_loan(launch.cpu_slot, true, launch.root) };
        }
        // A task this AP offered itself after its last slice is started at
        // the next pass. Until then the AP is not idle, so the runtime cannot
        // offer it a second one.
        if loans::offered(launch.cpu_slot) {
            continue;
        }
        // Announce before the final check, so a producer that queues work
        // afterwards finds this CPU and wakes it.
        queue_probe::IDLE.announce(launch.cpu_slot);
        if sample.pending().is_none()
            && !queue_probe::has_work()
            && !observer::requested(launch.cpu_slot)
            && !loans::offered(launch.cpu_slot)
        {
            // SAFETY: IF is clear outside this window and the AP handlers
            // only access its live local APIC and event counters.
            unsafe { ap::idle_interruptible() };
        }
        queue_probe::IDLE.withdraw(launch.cpu_slot);
    }
}

/// Start the ordinary task offered to this AP, if any. A started slice does
/// not return. Returns true if the AP could not take the offered task.
///
/// # Safety
/// Call on the AP that owns `slot`, in ring zero on the bootstrap root with
/// interrupts masked.
unsafe fn start_loan(slot: *mut Slot, launch: &Launch, lapic: &lapic::LocalApic) -> bool {
    // SAFETY: Only this AP accesses its running record. Its ring-three entry
    // reads the loan generation to end the slice.
    unsafe {
        (&raw mut (*slot).running).write((0, LOAN_GENERATION));
        loans::start(launch.cpu_slot, launch.root, lapic)
    }
}

/// Return this AP's ended loan to the runtime as runnable, unless the BSP
/// already took it back. With `again`, take the next lendable task.
///
/// # Safety
/// Call on AP `cpu` in ring zero on the bootstrap root `root` with
/// interrupts masked.
unsafe fn settle_loan(cpu: usize, again: bool, root: u64) {
    crate::tasks::settle_loan(cpu, again, || {
        // SAFETY: The AP stays on the bootstrap root, which maps its code,
        // stack and data, and holds the kernel lock.
        unsafe { crate::paging::refresh_objects(cpu, root) }
    });
    // The returned task is queued or parked; the idle BSP looks again.
    loans::wake_bsp();
}

/// The APIC ID of an AP's CPU slot.
fn apic_id(cpu: usize) -> u32 {
    assert!((1..=MAX_SECONDARIES).contains(&cpu));
    let slot = (&raw const SLOTS).cast::<Slot>();
    // SAFETY: The launch data of every released slot is immutable, and only
    // announced, released APs are woken.
    unsafe { (&raw const (*slot.add(cpu - 1)).launch.apic_id).read() }
}

/// Map a ring-zero stack address to the AP whose stack slot contains it.
fn slot_for_stack(address: u64) -> Option<usize> {
    let offset = address.checked_sub(AP_STACK_ADDRESS)?;
    let slot_bytes = STACK_SLOT_BYTES as u64;
    let index = usize::try_from(offset / slot_bytes).ok()?;
    let within = (offset % slot_bytes) as usize;
    let stack = STACK_OFFSET..STACK_OFFSET + STACK_BYTES;
    let emergency = EMERGENCY_OFFSET..EMERGENCY_OFFSET + EMERGENCY_BYTES;
    (index < MAX_SECONDARIES && (stack.contains(&within) || emergency.contains(&within)))
        .then_some(index)
}

/// Every AP gate that ring three can reach saves a complete user context on
/// that AP's interrupt stack and calls here with interrupts masked.
#[unsafe(no_mangle)]
extern "C" fn nova_ap_user_trap(context: *const x86::UserContext, vector: u64, error: u64) -> ! {
    let Some(index) = slot_for_stack(context.addr() as u64) else {
        nova_hal::halt();
    };
    let slot = (&raw mut SLOTS).cast::<Slot>();
    // SAFETY: The index names this AP's persistent slot.
    let slot = unsafe { slot.add(index) };
    // SAFETY: Only a ready AP runs user code. Ring three may have changed GS,
    // so rebind the event slot before any local interrupt handling.
    unsafe { lapic::recover_user_entry(&(*slot).events, vector) };
    let fault_address = if vector == PAGE_FAULT {
        // SAFETY: CR2 still holds this ring-three fault's linear address.
        unsafe { x86::fault_address() }
    } else {
        0
    };
    // SAFETY: The stub just saved the complete context at this address.
    let mut saved = unsafe { context.read() };
    // SAFETY: The launch data is immutable after publication.
    let launch = unsafe { (&raw const (*slot).launch).read() };
    let stop = slices::Stop {
        vector,
        error,
        fault_address,
    };
    // SAFETY: Only this AP accesses its running record.
    let (task, generation) = unsafe { (&raw const (*slot).running).read() };
    // The mailbox command can start before its wake IPI arrives. For the
    // single-command user probe the acknowledged wake carries no new work.
    // Keep its original timer armed. Queue and loan wakes have separate policy.
    if generation != 0 && generation != LOAN_GENERATION && vector == u64::from(lapic::WAKE_VECTOR) {
        // SAFETY: The probe still owns this pinned root and the saved user
        // context. recover_user_entry acknowledged the IPI with IRQs masked.
        unsafe { x86::resume_user(&saved) }
    }
    let suspended = if generation == LOAN_GENERATION {
        // SAFETY: This AP runs the loan it started, whose root is still
        // active, in its ring-three entry with interrupts masked.
        let call = unsafe { loans::serve_call(launch.cpu_slot, &mut saved, vector) };
        #[cfg(feature = "serial-console")]
        if call == loans::Call::KernelStack {
            // SAFETY: Only this AP accesses control. Its pinned root maps
            // both stacks and the slot. No reference to this IST escapes.
            unsafe {
                (&raw mut (*slot).control).write(core::mem::MaybeUninit::new((saved, vector)));
                x86::enter_address_space(
                    x86::active_root(),
                    (launch.stack() + STACK_BYTES as u64) as usize,
                    serve_control,
                    slot.cast(),
                )
            }
        }
        if call == loans::Call::Resume {
            // SAFETY: As above. Nothing on this stack is used again.
            unsafe { loans::resume(&saved) }
        }
        // SAFETY: As above.
        unsafe { loans::suspend(launch.cpu_slot, saved, vector, call) }
    } else {
        // SAFETY: This AP owns the running task, whose root is still active.
        unsafe { slices::suspend(task, launch.cpu_slot, saved, stop) }
    };
    if !suspended {
        // SAFETY: The slot state is atomic and lives through the boot.
        unsafe { (*slot).state.store(FAILED, Ordering::Release) };
        nova_hal::halt();
    }
    // SAFETY: The bootstrap root maps this AP's stack, slot and code. Nothing
    // on the interrupt stack or the abandoned kernel stack is used again.
    unsafe {
        x86::enter_address_space(
            launch.root,
            (launch.stack() + STACK_BYTES as u64) as usize,
            after_user,
            slot.cast(),
        )
    }
}

/// Slow control calls use the AP kernel stack for loan collection
/// and keep a pending recall ticket here through departure. The task root stays pinned up to commit.
#[cfg(feature = "serial-console")]
extern "C" fn serve_control(_root: u64, slot: *mut ()) -> ! {
    let slot = slot.cast::<Slot>();
    // SAFETY: This AP owns the initialized control slot and the launch
    // data is immutable after publication.
    let launch = unsafe { (&raw const (*slot).launch).read() };
    // SAFETY: The trap wrote the complete pair before switching stacks.
    let (mut context, vector) = unsafe { (&raw const (*slot).control).read().assume_init() };
    let mut pending = None;
    // SAFETY: This AP owns the active, pinned loan with interrupts masked.
    let call = unsafe {
        loans::serve_control(
            launch.cpu_slot,
            launch.root,
            &mut context,
            vector,
            &mut pending,
        )
    };
    assert!(pending.is_none() || call == loans::Call::Restart);
    if call == loans::Call::Resume {
        // SAFETY: An immediate reply retained the original claim and pin.
        unsafe { loans::resume(&context) }
    }
    if matches!(call, loans::Call::Exited | loans::Call::Waited) {
        // Parking and retirement consumed the loan under the call guard.
        // SAFETY: This ready AP is on the bootstrap root, which maps an
        // xAPIC aperture, with interrupts masked.
        unsafe {
            this_apic().stop_timer();
            serve(slot)
        }
    }
    // SAFETY: As above.
    if !unsafe { loans::suspend(launch.cpu_slot, context, vector, call) } {
        // SAFETY: The slot state is atomic and lives through the boot.
        unsafe { (*slot).state.store(FAILED, Ordering::Release) };
        nova_hal::halt();
    }
    if let Some(ticket) = pending {
        // SAFETY: Restart saved an unserved control or exit trap. The
        // bootstrap root maps the current AP stack and persistent slot.
        // This is neither a timer nor a yield, so depart cannot reenter
        // user mode. Release the claim before waiting for the FIFO.
        unsafe {
            x86::switch_root(launch.root);
            this_apic().stop_timer();
            assert!(loans::depart(launch.cpu_slot, launch.root));
        }
        ticket.settle(launch.cpu_slot, || {
            // SAFETY: The bootstrap root is still active. Flush stale
            // object translations after the previous holder's edits.
            unsafe { crate::paging::refresh_objects(launch.cpu_slot, launch.root) }
        });
        loans::wake_bsp();
        // SAFETY: The reservation is consumed and IF remains clear.
        unsafe { serve(slot) }
    }
    // SAFETY: The bootstrap root maps this AP's stack, slot and code, and
    // nothing on this stack is used again.
    unsafe {
        x86::enter_address_space(
            launch.root,
            (launch.stack() + STACK_BYTES as u64) as usize,
            after_user,
            slot.cast(),
        )
    }
}

extern "C" fn after_user(_root: u64, slot: *mut ()) -> ! {
    let slot = slot.cast::<Slot>();
    // SAFETY: The trap handler passed this AP's persistent slot.
    let launch = unsafe { (&raw const (*slot).launch).read() };
    // SAFETY: This ready AP is on the bootstrap root, which maps an xAPIC
    // aperture.
    unsafe { this_apic() }.stop_timer();
    // SAFETY: Only this AP accesses its running record.
    let (task, generation) = unsafe { (&raw const (*slot).running).read() };
    // The AP switched to the bootstrap root, flushing its task translations,
    // and still owns the task it just suspended.
    if generation == LOAN_GENERATION {
        // SAFETY: As above.
        if !unsafe { loans::depart(launch.cpu_slot, launch.root) } {
            // SAFETY: The slot state is atomic and lives through the boot.
            unsafe { (*slot).state.store(FAILED, Ordering::Release) };
            nova_hal::halt();
        }
        // SAFETY: As above.
        unsafe { settle_loan(launch.cpu_slot, true, launch.root) };
    } else if generation == 0 {
        // SAFETY: As above, and this AP's xAPIC is mapped.
        unsafe { queue_probe::settle(task, launch.cpu_slot) };
    } else {
        // SAFETY: As above.
        let answer = unsafe { slices::depart(task, launch.cpu_slot, |task| task.stop.vector) }
            .unwrap_or(slices::REJECTED);
        // SAFETY: Only this AP completes requests in its own mailbox.
        unsafe { (*slot).sample.complete(generation, answer) };
    }
    // SAFETY: The AP is back on the bootstrap root with interrupts masked.
    unsafe { serve(slot) }
}
