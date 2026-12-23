//! COM1 on physical machines, where it is often absent (ADR 0180, hardware image).

use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use crate::{COM1, input, output};

const SCRATCH: u16 = COM1 + 7;

/// Whether the last [`detect`] found a UART that still transmits.
static PRESENT: AtomicBool = AtomicBool::new(false);
/// A `fn(u8)` that receives a copy of every byte sent to COM1, or null.
static COPY: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

/// An unpopulated port reads as all ones, which looks like a UART with a
/// permanent receive error. Its scratch register does not keep values.
pub(crate) fn detect() {
    let present = [0x5a, 0xa5].into_iter().all(|value| {
        output(SCRATCH, value);
        input(SCRATCH) == value
    });
    PRESENT.store(present, Ordering::Relaxed);
}

pub(crate) fn present() -> bool {
    PRESENT.load(Ordering::Relaxed)
}

/// Stop using a UART whose transmitter never drains.
pub(crate) fn remove() {
    PRESENT.store(false, Ordering::Relaxed);
}

/// Send a copy of COM1's output to `sink` from now on, or to nothing. The
/// sink runs under the transmit lock and must not write to COM1.
pub fn copy_output(sink: Option<fn(u8)>) {
    let sink = sink.map_or(core::ptr::null_mut(), |sink| sink as *mut ());
    COPY.store(sink, Ordering::Release);
}

pub(crate) fn copy(byte: u8) {
    let sink = COPY.load(Ordering::Acquire);
    if !sink.is_null() {
        // SAFETY: Only `copy_output` stores here, always a `fn(u8)`.
        let sink = unsafe { core::mem::transmute::<*mut (), fn(u8)>(sink) };
        sink(byte);
    }
}

/// The processor's brand string, padded with zeros or spaces.
pub fn processor_name() -> [u8; 48] {
    use core::arch::x86_64::__cpuid;
    let mut name = [0; 48];
    if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
        for (leaf, bytes) in (0x8000_0002..).zip(name.as_chunks_mut::<16>().0) {
            let part = __cpuid(leaf);
            for (register, bytes) in [part.eax, part.ebx, part.ecx, part.edx]
                .into_iter()
                .zip(bytes.as_chunks_mut::<4>().0)
            {
                *bytes = register.to_le_bytes();
            }
        }
    }
    name
}
