use core::fmt::Write;
use nova_abi::FrameAllocator;
use nova_boot::mp::Handoff;
use nova_hal::x86::lapic::Sender;

use super::{MAX_SECONDARIES, POLL_LIMIT, events, samples};
use crate::paging::{FrameWindow, SHARED_PROBE_ADDRESS, WindowFrame};

const FIRST_MARKER: u64 = 0x1122_3344_5566_7788;
const SECOND_MARKER: u64 = 0x8877_6655_4433_2211;

pub(super) fn verify(
    window: &mut FrameWindow,
    allocator: &mut FrameAllocator<'_>,
    sender: &Sender<'_>,
    handoff: &Handoff,
    output: &mut impl Write,
) -> bool {
    let Some(frames) = allocator.allocate_batch::<2>() else {
        writeln!(output, "Shared TLB: skipped (no probe frames).").unwrap();
        return false;
    };
    let mut frames = frames.map(WindowFrame::new);
    let recycled = allocator.recycled_frames();
    if let Err(reason) = exercise(window, &mut frames, sender, handoff, output) {
        // Keep both frames reserved. A request may still be in flight, or an
        // AP may still hold a translation for one of these physical frames.
        assert_eq!(allocator.recycled_frames(), recycled);
        writeln!(output, "Shared TLB: kept 2 frames reserved ({reason}).").unwrap();
        return false;
    }
    for frame in frames {
        // SAFETY: The dedicated entry and BSP scratch aliases are absent, and
        // every AP acknowledged the final invalidation after its last read.
        unsafe { allocator.release(frame.into_physical()) }.expect("space for both probe frames");
    }
    assert_eq!(allocator.recycled_frames(), recycled + 2);
    writeln!(
        output,
        "Shared TLB: {} APs acknowledged both invalidations, 2 frames recycled.",
        handoff.secondaries().count()
    )
    .unwrap();
    true
}

fn exercise(
    window: &mut FrameWindow,
    frames: &mut [WindowFrame; 2],
    sender: &Sender<'_>,
    handoff: &Handoff,
    output: &mut impl Write,
) -> Result<(), &'static str> {
    for (frame, marker) in frames.iter_mut().zip([FIRST_MARKER, SECOND_MARKER]) {
        window.with_frame(frame, |page| page.write_word(0, marker))??;
    }
    // SAFETY: The probe starts absent, the frames are initialized and owned
    // by the BSP, and no AP starts reading until the sample is submitted.
    unsafe { window.replace_shared_probe(Some(&frames[0])) }?;
    let first = sample(handoff, sender, FIRST_MARKER)?;

    // SAFETY: All first samples have completed. Both frames stay owned until
    // the final invalidation, and the second samples wait for the first flush.
    unsafe { window.replace_shared_probe(Some(&frames[1])) }?;
    invalidate(handoff, sender, false)?;
    let second = sample(handoff, sender, SECOND_MARKER)?;

    // SAFETY: The second samples have completed and the frames are still
    // owned. Wait for every AP to retire its last translation before release.
    unsafe { window.replace_shared_probe(None) }?;
    invalidate(handoff, sender, true)?;
    for (index, cpu) in handoff.secondaries().enumerate() {
        writeln!(
            output,
            "AP {}: shared before=0x{:x} after=0x{:x} invalidations=2.",
            cpu.processor.apic_id, first[index], second[index]
        )
        .unwrap();
    }
    Ok(())
}

fn sample(
    handoff: &Handoff,
    sender: &Sender<'_>,
    expected: u64,
) -> Result<[u64; MAX_SECONDARIES], &'static str> {
    let responses = receive(
        handoff,
        |index, id| {
            let generation = samples(index).submit(0)?;
            sender.wake(id).then_some(generation)
        },
        |index, generation| samples(index).response(generation),
    )?;
    if responses[..handoff.secondaries().count()]
        .iter()
        .any(|&marker| marker != expected)
    {
        return Err("remote reader observed the wrong frame");
    }
    Ok(responses)
}

fn invalidate(
    handoff: &Handoff,
    sender: &Sender<'_>,
    final_flush: bool,
) -> Result<(), &'static str> {
    receive(
        handoff,
        |index, id| {
            let generation = events(index).request_invalidation(SHARED_PROBE_ADDRESS)?;
            if cfg!(feature = "serial-console-tlb-timeout-probe") && final_flush && index == 0 {
                return Some(generation);
            }
            sender.invalidate(id).then_some(generation)
        },
        |index, generation| events(index).invalidation_response(generation),
    )
    .map(|_| ())
}

fn receive(
    handoff: &Handoff,
    mut dispatch: impl FnMut(usize, u32) -> Option<u64>,
    mut response: impl FnMut(usize, u64) -> Option<u64>,
) -> Result<[u64; MAX_SECONDARIES], &'static str> {
    let mut generations = [0; MAX_SECONDARIES];
    let mut answers = [0; MAX_SECONDARIES];
    let mut pending = 0_u64;
    for (index, cpu) in handoff.secondaries().enumerate() {
        generations[index] =
            dispatch(index, cpu.processor.apic_id).ok_or("AP request could not be sent")?;
        pending |= 1 << index;
    }
    for _ in 0..POLL_LIMIT {
        let mut remaining = pending;
        while remaining != 0 {
            let index = remaining.trailing_zeros() as usize;
            let bit = 1 << index;
            if let Some(answer) = response(index, generations[index]) {
                answers[index] = answer;
                pending &= !bit;
            }
            remaining &= !bit;
        }
        if pending == 0 {
            return Ok(answers);
        }
        core::hint::spin_loop();
    }
    Err("AP acknowledgement timed out")
}
