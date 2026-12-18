# M176 — Account for a fixed BSP task outside the runtime

## Decision

A user PIT interrupt already knows the active slot and root from the
BSP trap snapshot. The fixed slots never migrate. Give each fixed slot
a permanent execution clock, including the current claim timestamp,
charged cycles and domain. Initial tasks, replacement services and
children in fixed slots bind to the clock before publication. Reuse
requires the previous claim to be clear. Paged tasks retain private
clocks with their address spaces. No pointer into Runtime or a paged
task escapes to the timer.

Claim, tick, synchronous halt exclusion and release use the same clock.
Only the execution owner advances the timestamp. Domain charges pass
through the existing period gate. A racing period close either includes
the charge or precedes it. The gate closes without waiting for the
timer to take RUNTIME. A failed second deadline check can fall through
to normal accounting, which then sees only time since the first charge.

## Conditions

The BSP can retain a fixed task when both BSP bands are empty, no
deferred write retry is pending and no idle AP needs help with placed
or local work. The clock must be calibrated, the period current and
the ancestor path uncapped. The scheduler checks the deadline again
after charging. The new release/acquire pending-write flag is set
under RUNTIME by deferred admission and cleared on a retry scan or
at program start. A stale positive only causes extra shared work.
An arrival racing the queue snapshot can wait until the next PIT
tick. A fixed task yielding with only AP work cannot hand off or
select an AP task and can return without a ticket.

## Contended switches and exit

When selection does find a replacement on a PIT tick or yield, the
BSP claims the incoming space, switches root and releases the outgoing
claim in the selection transaction before lending tasks. AP wakeups
and idle waits happen after unlocking. Unrelated resume paths still
validate under their own guard.

An AP completing an exit has already consumed its loan and switched
to the bootstrap root. If retirement unmapped object pages it flushes
the local translations. It checks the period and refills under the
exit guard before waking the BSP. A failed exit retains the previous
restart and recall protocol. This can extend an individual hold.
The profile counts a refill in SELECT even if no second ticket was
needed.

## Scope and evidence

The profile requires at least one completed local BSP tick per guest.
The count does not include failed renewals or measure total PIT ticks.
See the [local report](../milestones/176-local.md). Contested selection,
budget rollover, migration, blocking transitions and lifecycle changes
still require shared state. No latency bound follows from fewer entries.
