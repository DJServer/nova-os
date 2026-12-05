use core::{
    fmt::Write,
    mem::{offset_of, size_of},
    sync::atomic::{AtomicU8, Ordering},
};
use nova_abi::{
    FRAME_SIZE, FrameAllocator,
    acpi::{MAX_PROCESSORS, Topology},
    smp::Mailbox,
};
use nova_boot::mp::{self, Handoff};
use nova_hal::x86::{self, ap, lapic};

use crate::paging::{FrameWindow, LOCAL_APIC_ADDRESS};

mod call_probe;
mod queue_probe;
mod residency_probe;
mod shootdown;
mod slices;
mod user_probe;
pub(crate) use call_probe::verify as verify_system_calls;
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
const PAGE_FAULT: u64 = 14;

#[derive(Clone, Copy)]
#[repr(C, align(4096))]
struct Stacks {
    _stack_guard: [u8; PAGE],
    _stack: [u8; STACK_BYTES],
    _emergency_guard: [u8; PAGE],
    _emergency: [u8; EMERGENCY_BYTES],
}

const EMPTY_STACKS: Stacks = Stacks {
    _stack_guard: [0; PAGE],
    _stack: [0; STACK_BYTES],
    _emergency_guard: [0; PAGE],
    _emergency: [0; EMERGENCY_BYTES],
};

// These zero-filled reservations are mapped by the loader for the initial
// handoff. The private root omits the guard pages and unused stack slots.
static mut STACKS: [Stacks; MAX_SECONDARIES] = [EMPTY_STACKS; MAX_SECONDARIES];

pub fn skip_stack_page(address: u64, count: usize) -> bool {
    let start = (&raw mut STACKS).addr() as u64;
    let Some(offset) = address.checked_sub(start) else {
        return false;
    };
    let slot_bytes = size_of::<Stacks>() as u64;
    if offset >= slot_bytes * MAX_SECONDARIES as u64 {
        return false;
    }
    let offset_in_slot = (offset % slot_bytes) as usize;
    offset / slot_bytes >= count as u64
        || offset_in_slot == offset_of!(Stacks, _stack_guard)
        || offset_in_slot == offset_of!(Stacks, _emergency_guard)
}

#[derive(Clone, Copy)]
struct Launch {
    root: u64,
    apic_id: u32,
    cpu_slot: usize,
    base: u64,
    local_apic: Option<u64>,
}

impl Launch {
    fn stack(&self) -> u64 {
        self.base + offset_of!(Stacks, _stack) as u64
    }

    fn emergency(&self) -> u64 {
        self.base + offset_of!(Stacks, _emergency) as u64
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
            descriptors: ap::Descriptors::EMPTY,
            events: lapic::Events::new(),
            sample: Mailbox::new(),
            running: (0, 0),
        }
    }
}

// Each slot has one BSP producer of launch data and one AP owner of its
// descriptors and result. The state atomically publishes those fields.
// Slots and stack reservations are never reclaimed, including after timeout.
static mut SLOTS: [Slot; MAX_SECONDARIES] = [const { Slot::new() }; MAX_SECONDARIES];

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
    local_apic: Option<u64>,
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
    let local_apic = local_apic.filter(|&base| base == topology.local_apic_address);
    if count != 0 {
        // SAFETY: No AP has been released and the shared AP-only IDT is immutable afterward.
        unsafe { ap::prepare_idt() };
    }
    let slots = (&raw mut SLOTS).cast::<Slot>();
    let stacks = (&raw mut STACKS).cast::<Stacks>();
    for (index, cpu) in handoff.secondaries().enumerate() {
        // SAFETY: The validated handoff has at most MAX_SECONDARIES distinct APs.
        let (slot, base) = unsafe { (slots.add(index), stacks.add(index).addr() as u64) };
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
    let mut receivers = 0_u64;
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
                    receivers |= 1 << index;
                }
            }
            FAILED => writeln!(output, "AP {apic}: startup rejected.").unwrap(),
            _ => writeln!(output, "AP {apic}: startup timed out.").unwrap(),
        }
    }
    writeln!(output, "AP startup: {parked}/{count} parked.").unwrap();
    if local_apic.is_some() && receivers != 0 {
        // SAFETY: The BSP's enabled xAPIC base agrees with ACPI, the private
        // root maps it uncacheable, and interrupts remain masked here.
        let lapic = unsafe { lapic::LocalApic::new(LOCAL_APIC_ADDRESS) };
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
            "AP interrupts: skipped (xAPIC or receivers unavailable)."
        )
        .unwrap();
    }
    None
}

fn probe_interrupts(
    sender: &lapic::Sender<'_>,
    handoff: &Handoff,
    receivers: u64,
    output: &mut impl Write,
) -> bool {
    let mut eligible = receivers;
    for round in 1..=INTERRUPT_ROUNDS {
        let mut pending = 0_u64;
        for (index, cpu) in handoff.secondaries().enumerate() {
            let bit = 1 << index;
            if eligible & bit != 0 && sender.wake(cpu.processor.apic_id) {
                pending |= bit;
            }
        }
        eligible = pending;
        for _ in 0..POLL_LIMIT {
            let mut remaining = pending;
            while remaining != 0 {
                let index = remaining.trailing_zeros() as usize;
                let bit = 1 << index;
                if events(index).ticks() >= round {
                    pending &= !bit;
                }
                remaining &= !bit;
            }
            if pending == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        eligible &= !pending;
    }
    let mut complete = 0;
    for (index, cpu) in handoff.secondaries().enumerate() {
        if receivers & (1 << index) == 0 {
            continue;
        }
        let (wakes, ticks) = (events(index).wakes(), events(index).ticks());
        if eligible & (1 << index) != 0 && wakes == INTERRUPT_ROUNDS && ticks == INTERRUPT_ROUNDS {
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
    let paging = unsafe { x86::check_paging_mode() };
    if !ap::interrupts_masked() || x86::local_apic_id() != Some(launch.apic_id) || paging.is_err() {
        state.store(FAILED, Ordering::Release);
        nova_hal::halt();
    }
    let stack_top = launch.stack() + STACK_BYTES as u64;
    let emergency_top = launch.emergency() + EMERGENCY_BYTES as u64;
    // SAFETY: The AP owns its descriptor storage and stacks. Both roots map
    // the live objects and the AP-only handlers before CR3 is changed.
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
    let physical_apic = unsafe { lapic::enabled_xapic_base() };
    let lapic = if launch.local_apic.is_some() && physical_apic == launch.local_apic {
        // SAFETY: Both CPUs confirmed the same enabled xAPIC aperture and the
        // private root maps it uncacheable and supervisor-only.
        Some(unsafe { lapic::LocalApic::new(LOCAL_APIC_ADDRESS) })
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
    // SAFETY: The receiver check confirmed this AP's xAPIC at the mapped
    // uncacheable supervisor aperture.
    let lapic = unsafe { lapic::LocalApic::new(LOCAL_APIC_ADDRESS) };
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
        } else if let Some(id) = queue_probe::next() {
            // SAFETY: The BSP published every queued task and keeps it until
            // the task exits. A started slice does not return.
            unsafe {
                (&raw mut (*slot).running).write((id, 0));
                slices::start(
                    id,
                    launch.cpu_slot,
                    launch.root,
                    &lapic,
                    Some(user_probe::PREEMPT_TICKS),
                )
            };
            // This AP never claimed the refused task.
            queue_probe::refused();
        } else if wakes != seen {
            lapic.arm_one_shot(TIMER_INITIAL_COUNT);
        }
        seen = wakes;
        // Announce before the final check, so a producer that queues work
        // afterwards finds this CPU and wakes it.
        queue_probe::IDLE.announce(launch.cpu_slot);
        if sample.pending().is_none() && queue_probe::QUEUE.is_empty() {
            // SAFETY: IF is clear outside this window and the AP handlers
            // only access its live local APIC and event counters.
            unsafe { ap::idle_interruptible() };
        }
        queue_probe::IDLE.withdraw(launch.cpu_slot);
    }
}

/// The APIC ID of an AP's CPU slot.
fn apic_id(cpu: usize) -> u32 {
    assert!((1..=MAX_SECONDARIES).contains(&cpu));
    let slot = (&raw const SLOTS).cast::<Slot>();
    // SAFETY: The launch data of every released slot is immutable, and only
    // announced, released APs are woken.
    unsafe { (&raw const (*slot.add(cpu - 1)).launch.apic_id).read() }
}

/// Map a ring-zero stack address to the AP whose reservation contains it.
fn slot_for_stack(address: u64) -> Option<usize> {
    let start = (&raw const STACKS).addr() as u64;
    let offset = address.checked_sub(start)?;
    let slot_bytes = size_of::<Stacks>() as u64;
    let index = usize::try_from(offset / slot_bytes).ok()?;
    let within = (offset % slot_bytes) as usize;
    let stack = offset_of!(Stacks, _stack)..offset_of!(Stacks, _stack) + STACK_BYTES;
    let emergency =
        offset_of!(Stacks, _emergency)..offset_of!(Stacks, _emergency) + EMERGENCY_BYTES;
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
    let saved = unsafe { context.read() };
    // SAFETY: The launch data is immutable after publication.
    let launch = unsafe { (&raw const (*slot).launch).read() };
    let stop = slices::Stop {
        vector,
        error,
        fault_address,
    };
    // SAFETY: Only this AP accesses its running record.
    let (task, _) = unsafe { (&raw const (*slot).running).read() };
    // SAFETY: This AP owns the running task, whose root is still active.
    if !unsafe { slices::suspend(task, launch.cpu_slot, saved, stop) } {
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

extern "C" fn after_user(_root: u64, slot: *mut ()) -> ! {
    let slot = slot.cast::<Slot>();
    // SAFETY: The trap handler passed this AP's persistent slot.
    let launch = unsafe { (&raw const (*slot).launch).read() };
    // SAFETY: This AP's xAPIC aperture is mapped in the bootstrap root.
    unsafe { lapic::LocalApic::new(LOCAL_APIC_ADDRESS) }.stop_timer();
    // SAFETY: Only this AP accesses its running record.
    let (task, generation) = unsafe { (&raw const (*slot).running).read() };
    // The AP switched to the bootstrap root, flushing its task translations,
    // and still owns the task it just suspended.
    if generation == 0 {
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
