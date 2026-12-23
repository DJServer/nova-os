# Scheduling and resource synchronization

Baseline ab02b67. This is a partial order for the reviewed paths, not a
global ranking of every lock in the kernel. An edge means the left side
can remain held while entering or waiting on the right. Edges on separate
rows do not authorize arbitrary nesting. Update this graph before adding
a dependency.

| Held | Acquired or awaited | Scope and exit |
| --- | --- | --- |
| RUNTIME | PAIR | [synchronized](../../kernel/src/tasks.rs) restores detached spaces before ordinary shared access. [inspect](../../kernel/src/tasks/rotation.rs) takes a short snapshot after the queue scan. |
| RUNTIME and PAIR | Run queue operations | Restore requeues up to eight waiters in place before clearing ACTIVE. Settlement appends at most one restart under PAIR. Do not call back into runtime selection from a queue operation. |
| PAIR on BSP | BSP_TRAP, execution accounting in separate steps | Switch with interrupts masked. Publish trap identity after CR3, release the outgoing claim after unpinning. Never wait for RUNTIME from the pair. |
| RUNTIME then endpoint, or endpoint alone | AP local queue | [Home wake](../adr/0177-local-dispatch.md#publish-a-parked-receiver-to-its-active-home-ap) appends one completed reply with IRQs masked. No wait for AP acceptance. Claim and withdrawal drop the queue guard before any mailbox or runtime operation. |
| RUNTIME | TABLE | [Mailbox control](../../kernel/src/tasks/mailboxes.rs) finds, creates and removes mailboxes. Only runtime owners take TABLE. |
| RUNTIME, possibly TABLE | One [mailbox endpoint](../adr/0180-ipc-endpoints.md#endpoints) | Record changes, registration and fallback. Drop it before scheduling. Never hold two. |
| RUNTIME | PeriodGate close | [roll_period](../../kernel/src/cputime.rs) waits for charges and resets counters. No gate callback may enter RUNTIME or reenter the gate. |
| RUNTIME, possibly TABLE and an endpoint | Remote departure | [Loan recall](../../kernel/src/ap/loans.rs) depends on the remote CPU publishing a return. An AP must be able to leave without acquiring the caller's locks. |
| RUNTIME | COM1 transmitter | Only when the [deferred output](../adr/0177-lock-holder-work.md#deferred-serial-output) ring is full or a scope does not use guard::Reporting. Otherwise the holder queues whole lines without waiting. The BSP sends them after release. An AP sends a bounded part only if COM1 is free. |
| Endpoint | COM1 transmitter | Test images report messages served without RUNTIME directly. Bounded by the transmit poll budget. Images without smoke print no message lines. |
| RUNTIME or BSP private borrow | Bootstrap window | [with_bootstrap](../../kernel/src/tasks.rs) changes the active root, executes the operation and restores the caller before releasing ownership. No user return while borrowed. |

## Escape paths to preserve

- [KernelTicket](../../abi/src/smp.rs) reservation creates an obligation
  even before entry. On recall, call_guard transfers the ticket to the
  [same AP stack](../adr/0177-execution-ownership.md). After root departure
  settlement consumes it once before user entry. A second reservation would leave
  a gap in the ticket sequence.
- Fast mailbox operations use one endpoint alone. AP acquisition retries
  with a recall check. Release the endpoint before runtime fallback and revalidate
  the object under the new guards. Never queue for RUNTIME under it.
- [PeriodGate](../../abi/src/time.rs) allows one active charge per CPU
  and one externally serialized closer. A charge rechecks closing after
  entry. A future closer must preserve that handshake or prove a replacement.
- A BSP private borrow relies on exclusive BSP access and masked
  interrupts. A relaxed routing flag cannot publish a new owner. A
  diagnostic read still takes a ticket to stabilize membership.

## Change review

List lock and non-lock waits, including remote acknowledgement, device
completion, IRQ delivery and deferred cleanup. Identify who can satisfy
each wait while the requester holds its guards. Reject cycles without a
tested escape path. Record maximum work and what bounds it. No new
unbounded polling, device waits or allocation retries under scheduler
ownership. Existing recall and period dependencies remain [D02 and
D03](../audit/TECHNICAL-DEBT.md). A timeout may trigger diagnostics or
quarantine. It never authorizes freeing a live mapping.

Before splitting a lock, identify the state that used to change atomically,
its new commit point, failure rollback and progress under delayed peers.
Measure the complete path including retries and queues. Independent lock
names alone do not establish independent progress.

M177 open-period AP settlement keeps RUNTIME and skips PAIR except for restart admission. It must
never resolve the current BSP identity from the frozen task record.
An expired period follows the normal RUNTIME to PAIR withdrawal order.

AP restart admission uses RUNTIME to PAIR after consuming one loan.
Check queue masks before PAIR. Only the BSP may switch or take
BSP_TRAP while holding PAIR. No AP waits for acceptance. The offer
moves at most two spaces and one continuation with no allocation or scan of
task pages. A later writer withdraws under the existing order.

Ordinary BSP requeue calls take_or_idle directly under the existing selection
guard. It may perform another period check and one placement pass.
Only a committed Next decision leaves this scope. Wake and idle use
next_for_bsp outside RUNTIME. A subsequent idle interrupt may enter
RUNTIME again. The requeue path must never call with_runtime_mut from
inside selection.

For policy-sensitive handoff and throttle, Next::Requeue preserves the
separate wake and subsequent scheduler acquisition in next_for_bsp.

Under PAIR, mixed ordinary selection compares up to eight worker
payers using the existing bounded ancestor walks. It may move up to
seven waiting records. The AP checks ordinary ancestry before append
under RUNTIME. A BSP turn never takes RUNTIME from PAIR.

BSP voluntary requeue can call the existing weighted steal twice
under the same scheduler guard. A steal examines bounded victim
windows and can skip throttled entries until the queues are exhausted.
Only unreserved tasks may use this combined decision. PAIR holds
two workers at most in this mode. Local checks read advisory queue
and AP idle masks, never taking a peer's scheduler guard.

An AP competing yield takes only the existing local queue guard to
rank up to 16 slots per chain and optionally unlink one. It samples placement
and idle masks outside the guard. No runtime wait, remote lock or pin
operation occurs under that guard. Failed validation follows ordinary
settlement after release.

BSP recovery after an unconfirmed HLT may poll interrupt windows after
work appears for up to one additional millisecond within the existing
two-tick and 65536-iteration budget. It samples atomic queue indicators
with IF clear outside the polling instruction. No guard or remote wait
is added. See [ADR 0177](../adr/0177-local-dispatch.md#idle-delivery-after-publication).

After draining a handoff, the profile-only BSP dispatch scope reads
one slot under BSP_TRAP with IF clear and no outer guard. The sample
is not a transfer receipt. See [ADR 0177](../adr/0177-local-dispatch.md#profile-the-bsp-destination-after-a-handoff).

[Queued receive](../adr/0177-mailbox-receivers.md) keeps RUNTIME before
the endpoint for task link changes with IRQs masked. A sole waiter
has no links. An AP encountering neighbours retries under
the ordered guards after dropping the endpoint. Queue insertion and removal
touch at most two neighbours. Close answers up to the live task count
under the existing guards. No independent progress guarantee applies
while a holder stalls.

For a remote-only ordinary placement the AP timer and yield paths
sample advisory masks and one counter per eligible victim (at most
MAX_CPUS minus two) outside the queue guard, rank up to 16 local slots per chain
and unlink at most one. No new acquisition edge or remote wait.
Own pressure, idle refill and missing peer can still reach RUNTIME
after releasing the queue guard. See [placement ownership](../adr/0177-local-dispatch.md#separate-ap-dispatch-from-remote-stealing).

AP mailbox data operations under RUNTIME then the endpoint leave the detached
BSP queue intact. After its release a blocking call checks the period
again before refill. Rollover restores under RUNTIME then PAIR. See
[the transfer boundary](../adr/0177-execution-ownership.md#retain-bsp-ownership-during-ap-data-transfers).

An AP [parks a waiter](../adr/0180-ipc-endpoints.md#park-without-the-scheduler)
under one endpoint. The guard covers the root switch, unpin and release of
the claim, and no remote wait. A sender under the endpoint takes the local
queue guard of one AP and reads the idle masks. It interrupts that AP after
releasing the endpoint. Whoever removes or restores an idle announcement
must look at that AP's local queue afterwards.
