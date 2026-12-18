# M176 — Separate bulk retirement output from the scheduler

## Evidence

In the local lock profile a BSP reclaim held RUNTIME for up to
64.332 ms while an AP call was waiting at release. Additional
temporary scope timers attributed 44.806 ms of a 50.111 ms reclaim
in the next unobserved 8 CPU run to buffer retirement. This workload
includes 16 children with 64 buffers each. Every released mapping
produces a diagnostic. See the [profile extracts](../measurements/176-contention.txt).

## Changes

Keep revocation, page scrubbing, verification, release and domain
accounting in the retirement transaction. On the BSP save the buffer
report values on the stack and write them after releasing RUNTIME.
Each owned buffer or incoming grant consumes at least one page from
the same mapping window. One report per window page therefore suffices.
No table reference or frame survives in a report. Preserve buffer
report order within the batch. Other lines, including mailbox cleanup,
can precede a delayed report. AP exit retains inline reporting to avoid
adding a second large stack allocation on its return path.

A task without CHILDREN cannot have created descendants. Skip the
full child index scan for that role before retirement. The role
remains fixed while live. Nested parents still require the scan.

Once BSP lines were outside RUNTIME, AP calls could still wait for
serial output under a shared guard. A test-and-set owner could take
COM1 again immediately after every line. Reserve the next turn before
trying the active writer flag. Release the reservation before invoking
the callback. A timed-out reserver releases only its own reservation.
Both flags share the original poll budget. The active writer uses
the same release/acquire ordering and one writer still owns a full
formatted message. This prevents an existing successor from being
bypassed. It does not impose FIFO order on all contenders.

## Measurement semantics

Only the lock-profile image retains the eight longest sampled
critical sections with a nonzero AP call gauge near release. The
gauge spans FIFO reservation through entry or deferral. Samples
include the time before another CPU started to wait. They do not
pair a particular waiter with a particular holder. The data includes
source basenames and line numbers only. The diagnostic uses a fixed
array, never takes RUNTIME while holding its sample lock and only
prints after teardown. Instrumentation changes timing.

Lifecycle and contested scheduling paths still need shared ownership.
Bounds on waiting time require further evidence.
