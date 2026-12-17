# M176 — Resident AP queues

Supersedes the pair size and one-pass restriction of
[local dispatch](0176-local-dispatch.md). The BSP still schedules
supervisor work under RUNTIME. Each released AP owns a ring of eight
records. Eight bounds the number hidden from other CPUs and the scan
at an interrupt. It is an experimental limit, not a measured optimum.

## Storage and ownership

A fixed array for every supported CPU prevented the 128 MiB demand
guest from reaching serial output, even after moving the array to BSS.
As in [ADR 0108](0108-cpu-topology-scale.md), allocate storage in the
private page tables for each reported AP only. Two supervisor RW/NX
pages above each emergency stack hold its records. Both guards and
the trap stack range checks exclude the extra storage. All task roots
share these pages. The BSP initializes them before releasing that AP.
A release-published pointer remains valid for the boot.

The runtime owns the slot-to-record mapping and its inverse. CPU is the
record ID modulo MAX_CPUS. The AP writes its own current record index
with interrupts masked. Execution requires a successful acquire exchange
into RUNNING. Only the running AP can publish the stopped context after
leaving the user root and releasing both residency and execution.
No saved context is dereferenced by a reader that lost the exchange.

RESIDENT means the saved context can compete again in this ring.
The AP can claim RESIDENT for execution. Recall and period collection
can claim it as FREE, using the same compare-exchange protocol as
RETURNED. Only the runtime owner can offer a free record, and only
the dispatching AP fills secondary positions under RUNTIME. If a
primary is recalled before launch, the AP notices pending secondary
positions and settles unused offers. Exit consumes the exact record.

## Policy

After a yielded return the owner selects successors through ordinary
weighted selection, including eligible peers. Leave the last local
candidate for idle CPUs. Revalidate each successor after acquisition.
Outstanding grants, CPU limits, pending guarantees, a requested recall
or an expired period prevent continued local execution. A parked call,
restart, exit or fault still goes to the runtime. In particular, a
deferred ticket never waits behind more local turns.

When no AP-ready work is published and the BSP is active, an AP may
rotate through stopped contexts again, including at timer preemption.
A repeated turn requires the same payer as the outgoing task. New
ordinary work blocks another rotation. Fresh weighted offers can still
finish a first pass after yields. Eligibility checks are snapshots and
a concurrent policy change may have to recall the running record.
No extra time is credited for queued tasks. Every dispatch starts
its own execution claim and timer.

The host checks started direct slices against distinct fresh positions,
resident reuses, primary starts, completed yields and preemptions.
Reused and timer counts can overlap. A profile with zero reuse fails.
This is a local fast path. Refill, redistribution, accounting period
transition and BSP scheduling still serialize. The static reciprocal
index also still scales with configured CPU capacity.

## Counters and wait checks

In the lock profile only, SELECT covers AP settlement, including
collection, selection and refill. It starts after RUNTIME acquisition
and period processing. It excludes lock wait and execution of user
tasks. The ordinary benchmark keeps its BSP selection histogram.
For domains with the same non-root parent or the same root parent,
the first divergent nodes are the domains themselves. Compare their
weighted spare use directly. Other pairs retain the full ancestry walk.

A BSP wait samples the four idle interrupt counters with IF masked
before and after STI/HLT/CLI. When none changed, count an unconfirmed
halt and recheck the ready mask before waiting again. The host still
compares all completed HLTs against the interrupt total. No synthetic
wake is added. An aggregate pass can include an unconfirmed return
when multiple interrupts arrived during a different wait.
