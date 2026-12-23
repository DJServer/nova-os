# Acceptance obligations for architecture changes

These are required properties and planned checks. A row is not a claim
that the listed experiment exists or has passed. See [open findings](../audit/TECHNICAL-DEBT.md) and [existing tests](../TESTING.md).

| ID | Property | Counterexample to exercise and oracle |
| --- | --- | --- |
| I1 | At most one execution owner per task generation. One authoritative continuation. | Race migration, steal, timer and cancellation. Reject overlapping execution intervals, duplicate queue membership and missing terminal outcomes. |
| I2 | No reclaimed root or object remains accessible through an old translation. | Delay remote departure during mapping rollback and immediate reuse. Verify last unpin and required invalidations precede recycle. |
| I3 | Every reserved ticket is consumed once. Recall has a route independent of the waiting holder. | Suspend an AP after reservation and before entry. Recall it, resume it and check settlement and progress of an unrelated tenant. |
| I4 | Runnable work cannot disappear across idle entry. | Inject arrival before and after final queue check, timer and wake. Match idle epoch with enqueue, gate, rescan and eventual execution. |
| I5 | CPU time is charged once to a direct payer and once along each ancestor path. | Two siblings claim the last slice, cancel one during rollover. Reconcile grant with spent, unused returned and outstanding residual. Separate period usage from outstanding escrow. |
| I6 | A committed message has one terminal outcome under live rights. | Race waiter registration, send, close, revoke and reuse. Check delivery or defined failure, no stale recipient, no duplicate charge. |
| I7 | Retained resources remain charged until their actual release. | Fill reclamation backlog and interrupt teardown. Compare frames, grants, handles and quota before, during and after drain. |
| I8 | Independent tenants retain admitted service under contention. | Hold one endpoint busy during another tenant's CPU, allocation and disk requests. Check every eligible period, wall-clock edges and declared tolerance. |
| I9 | Rollback never silently rebinds handles to an older object. | Interrupt writes and reopen after rollback. Verify namespace, owner, quotas, invalidated handles and continued victim progress. |
| I10 | A payer change conveys no new permissions. | Alternate two tenants on one worker. Cancel nested and delayed work. Validate payer restoration, remaining budget and service authority. |

## Verification layers

Start with deterministic host state machines and generated sequences.
For I1–I6 include a small bounded model with two CPUs, two tasks, one
endpoint and one recycled identity where relevant. Enumerate both
orders around each commit event. Include an intentionally broken model
to show the oracle detects the missing transition. Record bounds,
fairness assumptions, seed and a minimized failing trace.

Loom is a candidate for Rust atomic interleavings, Miri for compatible
host memory code and TLA+ for protocol exploration. No tool was added
or run by this review. A bounded model cannot establish hardware timing
or validate CR3, interrupts and DMA. Replay model traces in kernel
probes, retain the production path and compare observable outcomes.
A timeout is a failure requiring a trace. Never weaken a gate to make
a retry pass. Keep formal evidence, guest measurements and physical
qualification distinct.

While placement remains visible, each fresh AP local start allows at
most one direct voluntary handoff to another local slot. A winning
outgoing slot stays queued for shared selection. Profile counts must
fit all three bounds in [ADR 0177](../adr/0177-local-dispatch.md#one-ap-peer-turn-under-placement-pressure).

Weighted AP queue admission requires an actual completed yield and
an unreserved path. A timer departure must return a nondefault worker
for placement. No weight overrides an ancestor cap or guarantee. The
[policy decision](../adr/0177-local-dispatch.md#weighted-ap-workers-after-voluntary-yield)
retains recall before acknowledging a change.

A migratable BSP worker can keep its existing root on PIT only under
the [uncontested renewal rules](../adr/0177-local-dispatch.md#retain-a-migratable-bsp-worker-with-no-shared-contender).
Its active execution claim stabilizes the slot clock. A renewed slice
does not create a second claim, pin or dispatch ticket.

A mailbox task belongs to at most one [wait queue](../adr/0177-mailbox-receivers.md).
A queued task cannot be runnable. At release of RUNTIME a registered AP
waiter must be parked with a saved frame and no loan, pin or claim. A successful send removes exactly one head before
answering. Cancellation and deadlock recovery can remove an interior
node. Slot reuse requires both links cleared. A deferred supervisor
answer may bypass task link access only for a singleton.

M177 I1/I8. A remote candidate cannot hide an own arrival. Check
both orders of peer recall and claim, including an outgoing-only
queue, in tests/tests/smp.rs. In tests/tests/handoff.rs the shortest
broken remote-first trace is PD (publish then decide). This models
ordered queue events, without proving weak-memory timing or liveness
for a stopped owner.

M177 I1/I6. Once a parked reply is committed, its frame has one
destination. tests/tests/handoff.rs interleaves publication and recall
with two local choices in all six orders. Dual publication fails at P.
The other task must run and the reused slot must have no old link.
This models serialized queue commits. The two-CPU guest checks real
handoffs, token identity, cancellation, peer CPU time and reclamation.

M177 I1/I8. Each local task uses exactly one link across both
[ready chains](../adr/0177-preempted-ready.md). Removing the last task
of one chain leaves the CPU ready while the other remains populated.
A rejected pick preserves both lists and the next tie preference.

A CPU may read an object page only under the lock that covers the record,
and only if its recorded unmap count equals the global one or it flushed
after taking that lock. The unmapper clears the entry before it raises the
count. See [the lazy flush](../adr/0177-lock-holder-work.md#lazy-object-flush-on-aps).

Queued serial lines precede any later direct line. A line that does not
fit is written directly, never truncated or dropped.

M180. A parked loan leaves PARKED exactly once, to the sender that answers
it or to the runtime that reclaims it. A queued task on an AP that sleeps
has a wake in flight. The BSP breaks a wait only after a consistent scan
found no running loan and a later look found no reply. See
[endpoints](../adr/0180-ipc-endpoints.md) and its host and guest probes.
