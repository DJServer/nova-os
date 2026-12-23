# Ownership and lifetime map

Baseline ab02b67. Execution owner, protection domain, resource payer and
authority are separate facts. A scheduling transfer changes only the
facts explicitly carried by that protocol. Use the [lock graph](LOCKING.md)
and [invariants](INVARIANTS.md) when editing this map.

| State and source | Current owner and publication | Lifetime boundary |
| --- | --- | --- |
| [Program slot](../../kernel/src/tasks/bsp.rs) | BSP selects private RefCell or shared RuntimeSlot before launch. Shared mutation uses RUNTIME. | Keep routing fixed until tasks, observer and loans drain. |
| [Task records](../../kernel/src/tasks/slots.rs) | Scheduler owns fixed and paged records and queue membership. Execution claims are exclusive. | Detach only after removing the queued context. Do not retain a borrowed record across unmap. |
| [BSP pair](../../kernel/src/tasks/rotation.rs) | PAIR owns both head spaces, one waiting frame and up to seven FIFO entries. AP settlement appends ordinary restarts with distinct ordinals. Each worker retains its own payer, frame and authority. BSP owns the running trap frame. ACTIVE is a hint. | Restore latest owner and all waiters under PAIR. Snapshot readers count each space once. |
| [AP loans](../../kernel/src/ap/loans.rs) | Scheduler offers work, AP claims execution and publishes departure. Local [ready state](../../kernel/src/ap/loans/ready.rs) can retain work. | Recall or settle exactly once. Do not reuse the source slot on notification alone. |
| [Address spaces](../../kernel/src/paging.rs) | Execution claim selects the CPU. Residency protects active translations. Kernel object readers refresh mappings after synchronization. | Keep pins through the root switch. Prove remote quiescence before reclaim. A bootstrap operation may retain a claim without a user root. |
| [Clock and account rows](../../kernel/src/scheduler_storage.rs) | Permanent arrays published by BSP. CPUs charge atomically. Runtime owners change escrow and policy. | A stable address survives occupant changes. Drain prior work, reconcile leases and initialize the new identity before publication. |
| [Capabilities and domains](../../kernel/src/tasks/domains.rs) | A holder presents rights for a live domain. Runtime owns creation, binding and teardown. | Mark removed, cancel victims, drop mailbox and record charges, free the records last. |
| [Buffers](../../kernel/src/tasks/buffers.rs) and [grants](../../kernel/src/tasks/grants.rs) | Object owns grants and overflow leaves. Mutation requires runtime ownership and mailbox grants also require the endpoint. | Revoke mappings and finish users before returning frames or reusing identities. |
| [Mailboxes](../../kernel/src/tasks/mailboxes.rs) | The [endpoint](../adr/0180-ipc-endpoints.md#endpoints) protects words and waiters. Runtime owners change grants under it. Scheduler owns runnable state, except a loan parked by its AP. Committed supervisor reply bridges the two. | Consume a reply once. Close and revoke before reuse. Fixed [service connections](../../kernel/src/ipc.rs) have separate generations. |
| [VFS](../../kernel/src/tasks/vfs.rs) | Gate temporarily owns the caller's handle row. A tenant view restricts namespace access. | Restore the row even on error. Revoke invalid data handles after generation rollback. |
| [Disk](../../kernel/src/storage.rs) | Shared controller, DMA, sector cache and allowance. [Disk admission](../../kernel/src/tasks/diskio.rs) associates work with a domain. | Keep current serialization until request-specific ownership and settlement replace the shared allowance. |
| [Network streams](../../kernel/src/tasks/children.rs) | Kernel stream state follows the calling task and access checks. | Include outstanding work and stream closure in tenant teardown. Verify restart separately from task cleanup. |
| [Hardware image screen and tick](../../kernel/src/hardware.rs) | BSP records both before any AP runs. The console draws, and a failing CPU may draw its [banner](../adr/0180-hardware-image.md#ownership). | Never released. |

## Required handoff design

Describe the old and new owner, identity validation, one commit event,
cancellation before and after commit, and final release acknowledgement.
When extending lifetimes beyond a guard, specify generation checks or
an equivalent proof against reuse. An index, CPU number or permanent
mapping alone cannot carry that proof.

For future pooled services and guests record the authenticated payer,
resource, bounded amount, expiry, revocation state, durable owner and
service fallback. Delegation cannot expand data permissions. No live
shared PostgreSQL, Nginx or VM integration is implied by this contract.

### M177 settlement exception

[Open-period settlement](../adr/0177-local-dispatch.md#reconsider-detached-work-by-elapsed-time)
retains BSP ownership. The AP has no authority over detached slots.
It offers eligible restarts under PAIR, queues rejected ones in the shared bands and must restore the queue before
rolling a period. [AP mailbox transfers](../adr/0177-execution-ownership.md#retain-bsp-ownership-during-ap-data-transfers)
also retain ownership. Only parked receivers and the lent caller can
participate. Object mutation still requires restoration.

M177 restart history belongs to the task record under RUNTIME. Recall
and collection replace the last sample, including cancelled offers.
BSP admission consumes the hint before publishing a fixed placement
window under PAIR. The detached copy holds no pointer into task storage.
Withdrawal cannot restore a spent hint. Task creation resets both bits.

For [direct restart offers](../adr/0177-local-dispatch.md#deliver-an-ap-restart-directly-to-the-running-supervisors-bsp-queue)
the initial owner is the supervisor. The AP transfers one consumed
continuation under the existing scheduler guard. It cannot run the
returned worker. Until the first committed switch withdrawal preserves
the restart bit. Only a completed first turn permits clearing it.

On ordinary BSP handoff, the trap owns the saved frame under RUNTIME through
the switch to the kernel root, unpin and release. Only then may queue
placement publish that frame for another CPU. The initial replacement
or idle decision commits before the guard is released.

The existing policy-sensitive path retains its outgoing claim until
selection or idle release. A competing AP that fails claim_execution
returns its offer without entering the address space.

The last AP return may move into PAIR. The loan no longer owns its
continuation after collection. The runtime owner must consult PAIR
even when no other AP loans remain. A pending restart is requeued on
withdrawal until its first switch commits.

The BSP can own two ordinary workers while the supervisor is absent.
A voluntary handoff selects the first and may dequeue a second under
RUNTIME. Requeue the second on failed admission. Publish both under
PAIR with no backlog or pending restart. Restore before cancellation,
policy change or slot reuse. A later AP restart uses shared placement.
Expiry and idle AP refill withdraw this nonrenewable pair.

Each AP exclusively owns its competing-yield allowance while IRQs are
masked. A local start after scheduler entry overwrites the bit. Only a successful
peer switch under shared placement pressure consumes it. It conveys no task rights
and retains no reference across program teardown. See
[ADR 0177](../adr/0177-local-dispatch.md#one-ap-peer-turn-under-placement-pressure).

An AP owns weighted queue entries by the same unlink protocol as
default-weight entries. It owns its weighted profile cell until program
quiescence. [ADR 0177](../adr/0177-local-dispatch.md#weighted-ap-workers-after-voluntary-yield)
changes eligibility without extending the lifetime of a loan.

[Mailbox receiver queues](../adr/0177-mailbox-receivers.md) store the
head, tail and mode in the charged mailbox. Each charged task owns one
pair of links. The wait entry identifies the only queue that may remove
them. Registration, answer and cancellation commit before releasing
the endpoint under RUNTIME. Slot retirement must finish unlink before reuse.

[Remote placement](../adr/0177-local-dispatch.md#separate-ap-dispatch-from-remote-stealing)
retains the victim's queue ownership. A busy AP can take only its own
unlinked successor. It records the cause after claim and pin in its
profile row, reset at program quiescence. No cross-CPU pointer survives.

The placement selector increments the destination's own dequeue count
under RUNTIME. Each observing AP alone writes its row of one byte per
owner with IRQs masked (64 KiB total for 256 CPUs). Relaxed reads carry no authority over any
queue or payload. Reset samples and counters at quiescent program start.

A parked [mailbox receiver](../adr/0177-local-dispatch.md#publish-a-parked-receiver-to-its-active-home-ap)
can transfer its answered frame directly to its previous AP. RUNTIME
stabilizes its identity, payer and home through queue insertion. The
existing local loan then owns it. Recall before entry returns the
completed frame exactly once. Profile builds attach a one-use marker
to the loan until successful entry or recovery, cleared before reuse.

[Committed AP arrivals](../adr/0177-execution-ownership.md) transfer
the completed frame to the stable task loan at publication. The creator
must finish all edits first. A parked AP waiter owns a saved frame and
has no outstanding loan. Only the departing AP owns a deferred recall
ticket, which lives on its kernel stack through settlement.

[AP ranking](../adr/0177-preempted-ready.md) shares queue ownership
across both FIFO chains. The active CPU updates the preemption hint
in the execution clock. The lifecycle owner clears it when parking
or reusing the slot. Publication samples it before queue insertion.

The RUNTIME holder owns the producer end of the [serial backlog](../adr/0177-lock-holder-work.md#deferred-serial-output),
the active COM1 transmitter owns the consumer end. guard::Reporting names
the holder by its descriptor table and clears the name before release. A
line is published whole. No task, record or tenant memory is referenced
from the ring, so task retirement and slot reuse do not wait for it.

Each AP owns the count of object unmaps that its translations reflect. It
writes it with IRQs masked after a flush under RUNTIME or TABLE. It is not
a claim on any page. The unmapper never waits for it.

A [parked loan](../adr/0180-ipc-endpoints.md#park-without-the-scheduler)
belongs to nobody that runs. The endpoint holder or a runtime owner takes it
with one compare-exchange. Its AP's parked count and change number are
raised before PARKED is visible and lowered before the task can run.
