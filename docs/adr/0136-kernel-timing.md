# ADR 0136 — Opt-in kernel timing

The benchmark image is a separate Cargo feature. The regular kernel has no profiling task operation, counters or TSC reads for profiling. The probe replaces the I/O test supervisor's scenario. Only that program's initial task may start or stop measurement using private operation 92. No tenant payload, address, file path or identity is sampled.

The BSP controls measurement epochs. Each timer remembers the epoch and records only if it still matches. Atomic updates allow AP writers. Stop closes the epoch before waiting for in-flight updates and printing aggregate counters. Timing samples use the calibrated TSC. These are guest estimates under QEMU TCG. RDTSC is not a serializing instruction. Small intervals include timer overhead and are sensitive to instruction ordering.

Eight histograms each hold 256 64-bit counters and a maximum. Two more 64-bit atomics hold the epoch and in-flight count. Total static storage is 16,464 bytes. Scoped timers occupy three machine words each. No sample allocates memory. Each octave above 15 cycles has eight buckets. Report nearest-rank upper edges capped at the observed maximum. The final bucket reports the maximum. The user supervisor stores 1,024 round trips in an 8 KiB stack array and sorts them only after ending the window.

The workload measures mailbox round trips including waits, scheduling and the two clock reads. Its concurrent neighbor is absent, continuously computing, or repeatedly creating, writing and removing a 4 KiB file. The benchmark checks every reply, records the relay completion count and the neighbor's CPU and physical request deltas. It alternates collection order by repetition to reduce drift. A disabled epoch retains the probe image's branches. Paired differences measure active recording overhead, not the effect of linking the probe image.

The full host regression suite remains separate from profiling. Measurements are diagnostic. Do not infer bare-metal performance or a release gate from a single guest maximum. Changes to lock scope, device queues or dispatch require a later decision.

## Idle announcements during measurement

A four-CPU storage run stopped at the loan publication assertion with a RUNNING record. The idle bit can be stale because the AP checks for an offer on both sides of announcing itself, and a producer can return an unused bit after the AP has withdrawn. A bit is a wakeup hint. While holding the runtime lock, consume stale hints until the selected AP's loan record is FREE. Only the lock holder can publish a new offer. Retain the publication assertion, the existing lock scope and the AP's final check before sleep. The SMP regression exercises a repeated announcement followed by another eligible CPU and later reuse. It does not establish which interleaving caused the observed panic. The baseline includes this correctness fix.
