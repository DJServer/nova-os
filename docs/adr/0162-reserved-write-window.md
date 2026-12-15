# 0162 — Give active disk reservations an early dispatch opportunity

M161 recorded an ordinary-clock miss although aggregate throughput passed.
With synchronous BSP writes a CPU-entitled competing writer can spend
the first part of the period issuing shared requests. Reserving sectors
alone does not reserve time. Keep the existing guarantees, capacities,
measurement windows and refusal rules.

Before issuing a shared VFS write in the first half of the 100 ms
period, check for a queued task whose branch has recent I/O activity,
an unused guarantee and permission to issue under the whole path.
Use the root reservation sum to skip scanning slots in the absence of
active claims. Never classify root capacity as entitlement. When such
a task exists, save the shared caller's context before the instruction
and leave it off the queues. No write has started at this point.

Only the runtime lock holder changes the per-task deferral bit and the
task table's scan hint. At each scheduling check from 50 ms, release
the deferred batch if the root has no outstanding active reservations
in either unit. At 75 ms make it eligible even with remaining claims.
This extension applies only to previously deferred calls. New calls
after 50 ms follow ordinary admission. A caller reaching its request
target may still have a sector deficit, so do not use entitlement alone
as a completion signal. Ordinary placement rechecks CPU limits.
A full period roll wakes all
throttled tasks as before. Cancellation discards the context with its
task. A stale scan hint is harmless. Slot reuse initializes a fresh
record. Every retry must re-enter normal admission and settlement.
Neither hard refusals nor CPU throttling qualify for an early retry.
Keep separate counts of hard refusals and deferred writes so the
existing limit tests cannot pass solely on deferrals.

The half-period and three-quarter thresholds are policy choices. They
leave the final quarter free of this deferral mechanism. They are not
deadlines for actual service. Outstanding claims elsewhere in the tree
can extend a previously deferred batch.
A runnable task in a recently active branch is a demand proxy. It can
compute instead of writing. This can delay shared writes even on an idle
device. A task already running on another CPU is not queued. Large
contended tables may require a separate ready index after measuring
scan cost. Reads and other operations still use ordinary admission.
A synchronous device stall, CPU contention or host descheduling can
still cause a missed period. Never automatically replay a started write.
