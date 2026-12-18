# M176 — Keep ordinary task contexts on per-CPU queues

## Decision

The [resident ring](0176-resident-queues.md) still took a runtime
ticket to replenish eight records at a time. A runnable AP task can
now keep one execution record for its entire time in a local queue.
The ring remains the admission path. On SMP, the private root reserves
supervisor-only, writable, non-executable pages for one record per task
in the boot object layout. The pool starts 1 GiB into the AP stack
region, beyond every stack and bank. These frames stay mapped in all
task roots. The BSP initializes and publishes the pool before releasing
the first AP. UP needs no pool frames. Queue links are separate from
the two shared scheduler bands.

## Ownership

Bank IDs are unchanged. A local ID is the bank capacity plus the task
slot. The runtime sets the task's reciprocal loan and home CPU, counts
the loan against that CPU, and publishes its initialized context to
that CPU's queue. The runtime still owns the task record and lifecycle.
Only the AP that owns a running loan can write its suspended frame.

The queue lock serializes removal by the AP, stealing under RUNTIME,
and cancellation under RUNTIME. Publishing QUEUED precedes linking.
A remover that misses the link while publication is in progress must
retry or observe a returned context. No participant can claim a queued
record from its state word alone. The successful unlinker takes it
to RUNNING, RETURNED for migration, or FREE for immediate recall.
No AP acquires RUNTIME while holding the queue lock. An AP accepting
a different context reloads the bootstrap root before reading the
task's object pages, even if its slot was previously seen.

A local stop requiring shared service publishes the stopped ID on
its owning AP before releasing the record as RETURNED. Settlement
checks the reciprocal ID and CPU under RUNTIME because a concurrent
recall may already have retired or reassigned the slot. Exit consumes
the exact record. Each new program checks for outstanding links and
loans and discards old stop notifications.

## Policy

Only work whose complete non-root ancestry has default weight, no
guarantee and no cap can enter. Admission follows a served yield, an
uncontested timer return or selection of an eligible task beside
already admitted work. Compare the first 16 local tasks by weighted
spare time. Charge the outgoing execution before choosing the next
one. A timer or permitted yield can requeue and redispatch directly,
including the same slot. The switch count measures new execution
claims and does not imply a change of task ID.

When published work needs placement, return to shared selection.
Idle CPUs can take a task from a peer in the same CPU set after
shared selection runs out. CPU set changes recall affected records.
The BSP reclassifies loans throughout a changed policy subtree before
acknowledging changes to weights, limits or guarantees. Dispatch also
rechecks live eligibility after taking ownership. A missed period,
guaranteed work, a deferred ticket, parking, retirement or a failed
claim still takes the slow path. Neither this decision nor the
histograms certify a hard latency bound.

## Acceptance and remaining work

The scale scenario changes and restores a live tenant's weight after
all workers start. It checks both reads and the subsequent mailbox
round trip and cancellation. Each profile requires actual local
dispatch and policy recall, including with the runtime observer.
The [local report](../milestones/176-local.md) records measurements.
The BSP, quota-bearing workload paths, initial placement, migration,
period rollover and object mutations still depend on the runtime.

## IRQ delivery and serial observations

After an unconfirmed BSP halt the BSP opens up to 64 short interrupt
windows with IF restored to zero between attempts. It stops polling on
observed delivery and returns to selection even if no IRQ arrived.
The original HLT stays unconfirmed in the counters. The aggregate
interrupt check still counts every HLT. This bounds retries without
assuming every virtual HLT return implies a guest interrupt.

Preemption can insert a parent's kernel trace between bytes of a child
announcement. Hello and health submit their lines in a single write
from the user stack. They fall back to the byte gate only when the
kernel reports an unknown operation. Host checks retain the full lines.

## BSP handoff

A BSP PIT tick and a nonempty-queue yield decide whether to hand
the outgoing task to an AP in the same runtime transaction that
attempts selection. A tick offers work once, after placement. A
task throttled by the tick cannot take the handoff branch. Wakeups stay outside the guard.
The [BSP clock follow-up](0176-bsp-clock.md) moves activation into
the selection transaction for a tick or yield. An empty offer mask
after requeue still requires a new BSP selection, including when
all eligible APs are busy. A failed handoff leaves the BSP task
running. An empty-queue yield still returns without a ticket.

The BSP timer cannot bypass the guard based on an empty mask alone.
It charges execution, advances the shared period, retries shared
writes and can unthrottle or promote tasks. Moving only the queue
check ahead of those steps could starve deferred work.

## Direct admission to an empty local queue

The first eligible context selected for an AP may now go directly
to the per-task queue. Selection still owns RUNTIME. Before publishing
to an empty queue the owner checks the absence of shared guaranteed
work and an existing execution claim, in addition to the usual
ancestry, deadline, CPU set and BSP binding checks. The idle claim
must count as a successful offer so the caller sends its normal wake.
Refill can now succeed without a bank primary. Only bank primaries
can stage successors. The AP rechecks eligibility after unlinking
and acquires the execution claim and pin before entering user mode.

An empty queue admission measures publication, including after migration
or a fresh refill. It does not establish that the task has never run
before. A policy writer can recall it before the first instruction.
The bank remains available for ineligible work and guarantees.
