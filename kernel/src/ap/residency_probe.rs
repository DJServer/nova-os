use core::{fmt::Write, mem::MaybeUninit};
use nova_abi::{FrameAllocator, smp::CpuMask};
use nova_hal::x86::{self, lapic};

use super::{POLL_LIMIT, ReadyAp, samples};
use crate::{
    paging::{FrameWindow, TaskAddressSpace, TaskTemplate},
    tasks::BOOTSTRAP_CPU_SLOT,
};

const ENTER: u64 = 1;
const LEAVE: u64 = 2;
const REJECTED: u64 = u64::MAX;
const OWNED: u64 = u64::MAX - 1;

// The BSP publishes this disposable space once. An incomplete handoff keeps
// it and its frames here until shutdown, even if an AP still uses its root.
static mut SPACE: MaybeUninit<TaskAddressSpace> = MaybeUninit::uninit();

pub(crate) fn verify(
    ap: &ReadyAp,
    kernel_root: u64,
    template: &TaskTemplate<'_>,
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
    output: &mut impl Write,
) {
    let Ok(task) = template.allocate(allocator, window) else {
        writeln!(output, "Task residency: skipped (no disposable root).").unwrap();
        return;
    };
    let slot = (&raw mut SPACE).cast::<TaskAddressSpace>();
    // SAFETY: The unique ReadyAp token authorizes a single publication.
    unsafe { slot.write(task) };
    // SAFETY: The initialized slot stays live until the AP confirms departure.
    let space = unsafe { &*slot };
    let recycled = allocator.recycled_frames();
    // SAFETY: A ReadyAp requires a working local APIC whose mode the BSP
    // confirmed, and the BSP is still in the bootstrap root with interrupts
    // masked.
    let lapic = unsafe { super::this_apic() };
    // SAFETY: The BSP owns its ICR and sends only to the AP named by the token.
    let result = unsafe { lapic.with_sender(|sender| exercise(ap, space, sender, kernel_root)) };
    if let Err(reason) = result {
        assert_eq!(recycled, allocator.recycled_frames());
        writeln!(
            output,
            "Task residency: kept disposable root reserved ({reason})."
        )
        .unwrap();
        return;
    }
    let root = space.root();
    if !space.retire() {
        writeln!(
            output,
            "Task residency: kept disposable root reserved (root still pinned)."
        )
        .unwrap();
        return;
    }
    // SAFETY: The AP acknowledged departure before retirement, and retirement
    // prevents any new CPU pin. No pending command can reference the slot.
    let task = unsafe { slot.read() };
    let frames = task
        .reclaim_frames(allocator, window)
        .iter()
        .flatten()
        .count();
    assert_eq!(recycled + frames, allocator.recycled_frames());
    writeln!(
        output,
        "Task ownership: BSP and AP {} excluded each other; BSP -> AP -> BSP verified.",
        ap.id
    )
    .unwrap();
    writeln!(
        output,
        "Task residency: AP {} held root 0x{root:x}, retirement blocked, {frames} frames reclaimed after departure.",
        ap.id
    ).unwrap();
}

fn exercise(
    ap: &ReadyAp,
    space: &TaskAddressSpace,
    sender: &lapic::Sender<'_>,
    kernel_root: u64,
) -> Result<(), &'static str> {
    if !space.claim_execution(BOOTSTRAP_CPU_SLOT) {
        return Err("BSP could not claim the disposable task");
    }
    if request((ap.index, ap.id), sender, ENTER)? != OWNED
        || space.execution_cpu() != Some(BOOTSTRAP_CPU_SLOT)
        || !space.resident_cpus().is_empty()
        || space.retire()
    {
        return Err("BSP ownership did not exclude the AP or retirement");
    }
    if !space.release_execution(BOOTSTRAP_CPU_SLOT) {
        return Err("BSP could not release the task");
    }

    let ap_cpu = ap.index + 1;
    let loaded = request((ap.index, ap.id), sender, ENTER)?;
    if loaded != space.root()
        || space.execution_cpu() != Some(ap_cpu)
        || space.resident_cpus() != CpuMask::only(ap_cpu)
        || space.claim_execution(BOOTSTRAP_CPU_SLOT)
    {
        return Err("AP did not hold the disposable root exclusively");
    }
    if space.retire() {
        return Err("retirement accepted a pinned root");
    }
    let departed = request((ap.index, ap.id), sender, LEAVE)?;
    if departed != kernel_root
        || !space.resident_cpus().is_empty()
        || space.execution_cpu().is_some()
    {
        return Err("AP did not leave the disposable root");
    }
    if !space.claim_execution(BOOTSTRAP_CPU_SLOT) || !space.release_execution(BOOTSTRAP_CPU_SLOT) {
        return Err("BSP could not retake the task after the AP left");
    }
    Ok(())
}

/// Submit one mailbox command to the AP `(index, APIC ID)` and wait for it.
pub(super) fn request(
    (index, id): (usize, u32),
    sender: &lapic::Sender<'_>,
    operation: u64,
) -> Result<u64, &'static str> {
    let mailbox = samples(index);
    let generation = mailbox.submit(operation).ok_or("AP mailbox busy")?;
    if !sender.wake(id) {
        return Err("AP wake IPI failed");
    }
    for _ in 0..POLL_LIMIT {
        if let Some(root) = mailbox.response(generation) {
            return Ok(root);
        }
        core::hint::spin_loop();
    }
    Err("AP root acknowledgement timed out")
}

/// # Safety
/// The BSP has published SPACE and will keep it in place until this AP
/// acknowledges departure. The AP is in ring zero and masks interrupts.
pub(super) unsafe fn command(operation: u64, cpu: usize, kernel_root: u64) -> u64 {
    // SAFETY: The AP received an acquired mailbox request for the initialized slot.
    let space = unsafe { &*(&raw const SPACE).cast::<TaskAddressSpace>() };
    // SAFETY: PCID is disabled and the AP is executing in ring zero.
    let previous = unsafe { x86::active_root() };
    match operation {
        ENTER if previous == kernel_root => {
            if !space.claim_execution(cpu) {
                return OWNED;
            }
            if !space.pin_on(cpu) {
                assert!(space.release_execution(cpu));
                return REJECTED;
            }
            // SAFETY: The disposable root preserves all AP supervisor mappings.
            unsafe { x86::switch_root(space.root()) };
        }
        LEAVE if previous == space.root() && space.execution_cpu() == Some(cpu) => {
            // SAFETY: The AP returns to the original bootstrap root before
            // ending the pin, which flushes its task translations.
            unsafe {
                x86::switch_root(kernel_root);
                if !space.unpin_after_switch(cpu) {
                    return REJECTED;
                }
            }
            if !space.release_execution(cpu) {
                return REJECTED;
            }
        }
        _ => return REJECTED,
    }
    // SAFETY: Read back the actual root before acknowledging the request.
    unsafe { x86::active_root() }
}
