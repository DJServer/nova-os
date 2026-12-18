# M176 — Check local paths at the runtime lock

A count of local starts alone cannot exclude an accidental acquisition
inside the path. In lock-profile builds, attach one set of per-CPU
counters to RUNTIME. Record reservation attempts before FIFO admission,
including reservations deferred on recall. Also count unsuccessful
try-lock calls. The mailbox lock does not use the counters. Resetting
the standard aggregate statistics leaves the per-CPU sequence intact.
Each CPU executes its own gate with interrupts masked. Other CPUs may
take RUNTIME without changing that CPU's sequence.

Record the sequence at the BSP PIT and task-control gates and at the
AP loan call handler. Fail the guest if it changed on any of these paths:

- Successful fixed BSP tick renewal or empty BSP yield.
- Successful AP timer renewal, yield within a slice or table-only
  mailbox transfer.
- Direct AP handoff from a stopped slice through claiming and pinning
  the next space, immediately before the CR3 switch.

A slow return has no zero-attempt requirement. A new trap replaces the
old baseline. No checks are compiled into the release image. Existing
profile assertions require actual local starts, supervisor reply
completion and local BSP ticks. The host test deliberately queues a
ticket, fails a try-lock and uses a second lock to check attribution.

These assertions cover intervals on a CPU and allow shared work at
other times. They say nothing about waiting on the mailbox lock,
queue locks, period gate or serial port. They cannot certify a whole
program without runtime acquisitions.

## Bulk domain cleanup

A domain destroy can remove the entire mailbox table. Commit all
revocations, waiter answers and frame releases under the previous lock
order. The BSP retains just the handle, revoked count and ended flag for
each removal and prints them after returning to the caller's root and
unlocking. A grant count fits u16 because a task can hold at most one
grant per mailbox. The array is bounded by MAX_MAILBOXES (1536 entries,
24 KiB of row storage on x86_64). It belongs to the destroying BSP
stack. No pointer to an object page survives unlocking. Concurrent
serial observations can now precede the deferred destruction lines.
