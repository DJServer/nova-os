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

mod residency_probe;
mod shootdown;
pub(crate) use residency_probe::verify as verify_task_residency;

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
        }
    }
}

// Each slot has one BSP producer of launch data and one AP owner of its
// descriptors and result. The state atomically publishes those fields.
// Slots and stack reservations are never reclaimed, including after timeout.
static mut SLOTS: [Slot; MAX_SECONDARIES] = [const { Slot::new() }; MAX_SECONDARIES];

/// One AP that completed the boot interrupt and shared-mapping checks.
pub(crate) struct ReadyAp {
    index: usize,
    id: u32,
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
                handoff.secondaries().next().map(|cpu| ReadyAp {
                    index: 0,
                    id: cpu.processor.apic_id,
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
    // SAFETY: This AP is the sole receiver for its persistent sample mailbox.
    let sample = unsafe { &(*slot).sample };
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
    if let Some(lapic) = &lapic {
        let mut seen = 0;
        loop {
            let wakes = events.wakes();
            if wakes != seen {
                seen = wakes;
                if let Some((generation, operation)) = sample.pending() {
                    let answer = if operation == 0 {
                        // SAFETY: The BSP retains the read-only probe page
                        // until it sees this generation's answer.
                        unsafe { crate::paging::read_shared_probe() }
                    } else {
                        // SAFETY: The BSP publishes only the disposable task
                        // probe and keeps it alive until this AP has left it.
                        unsafe { residency_probe::command(operation, launch.cpu_slot, launch.root) }
                    };
                    sample.complete(generation, answer);
                } else {
                    lapic.arm_one_shot(TIMER_INITIAL_COUNT);
                }
            }
            // SAFETY: IF is clear outside this window and the AP handlers
            // only access its live local APIC and event counters.
            unsafe { ap::idle_interruptible() };
        }
    }
    nova_hal::halt();
}
