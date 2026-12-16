# ADR 0168 — Local continuation and bounded dispatch polling

In the [M166 sweep](../milestones/166-reference.md) a stalled guest
had many APs waiting in settlement for the same ticket word as the BSP.
A vCPU delayed after taking a ticket delays everyone behind it.

Keep a single owner for lifecycle transitions, queue mutation, task
records, migrations and reclamation. On an acknowledged AP timer the
current owner can continue an ordinary loan for one extra slice when
all runnable queues appear empty, the clock is available, its non-root
path is uncapped, the BSP is active and no recall is pending. Charge elapsed time first.
Check the queues again before continuing. A racing arrival can wait a
slice. A new guarantee can still qualify under ADR 0164. The original
renewal ceiling covers both kinds. Record ordinary continuations separately
so they cannot satisfy the guaranteed renewal test. Address space and
execution ownership stay unchanged. No additional authority is transferred.

When an AP must settle, join the FIFO directly for a short queue.
At a sampled depth of 16 or more outstanding tickets including the holder,
try the runtime lock before reserving a ticket. This experimental boundary
leaves the normal 1/4/16 topology on the FIFO path and addresses the long
queue observed on 24 vCPUs. Sampling is advisory and grants no ownership.
Poll for up to 4096 pause instructions, then join the FIFO even under
continuous competition. This is a finite iteration bound, not a time
guarantee. Polling never passes an existing ticket. Count contention once
including a successful retry. A suspended poller does not reserve a place.
BSP, observer, recall and IPC retain existing admission. Unlike independent
queue locks this avoids introducing cross-lock dependencies in reclamation.
The fallback still serializes settlement and a polling CPU can lose to a
new arrival. Compare wait tails as well as completion. Do not infer scale
from the number of successful boots.

Test queued precedence and wait counts with the SMP host tests. Repeat
the mixed relay workload with `cargo xtask test-wakes`, run the additional
topologies and compare observer-on and observer-off `profile-lock` results.

## Distinguish wake sources

ADR 0116 originally compared AP and PIT wakes while the BSP waited for
lent tasks. ADR 0122 also halts the BSP with no outstanding loan when
every runnable task has hit a quota. In this state a PIT interrupt is
necessary to restart scheduling. Counting those interrupts against APs
conflates throttle duration with wake delivery. A longer CPU-limit test
can fail the old ratio with exactly the same relay behavior.

Record whether the runtime had any lent task at the last idle decision,
under the runtime lock. Only the BSP sets that snapshot with interrupts
masked. Classify both interrupt sources on that CPU. Retain raw counts
and warn on the prior mixed threshold. Subtract both no-loan subsets
with checked arithmetic. For the loan cohort require at least two AP
wakes and strictly more AP than PIT wakes, the original ADR 0116 goal.
Keep the independent relay sequence, mailbox waits, halt and accounting
checks. This cohort includes compute as well as relay work. A loan may
return after the decision and before HLT. The measurement describes
the decision, not a causal trace of a particular mailbox operation.
