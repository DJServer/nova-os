# M176 — One independently revocable successor per AP

## Decision

The AP that settles a returned yield may prepare a second ordinary
task while it still owns RUNTIME. The primary selection remains
unchanged. Use the ordinary weighted comparison, including eligible
peer queues, for the successor. Leave at least one entry in the local
ready queue at selection. Stop at an ineligible winner. Neither
task may be entitled or capped at selection. The successor has its
own role, address space and charge path. No grant is borrowed.

A record ID identifies both the CPU (ID modulo MAX_CPUS) and position
(primary or successor). The task points back to that exact record.
Only the owning AP stages a successor. Idle lending requires both
records free. CPU set changes inspect both and recall by record ID.
Rollover can collect an entitled return without touching a sibling.
Exit consumes only the record corresponding to the retiring slot.

## Handoff

Only a completed primary yield can switch directly. A pending successor
prevents an in-slice yield or timer renewal. The AP leaves the user
root, releases the pin and execution claim, and publishes RETURNED
before attempting to claim the successor. No reference into the old
task is used after publication. The owner can reclaim it immediately.
The AP's bootstrap stack, masked IRQs and loan entry generation persist.

The usual OFFERED to RUNNING exchange races cancellation. Reload the
bootstrap root before dereferencing object pages. Recheck recall, CPU
set, entitlement, published guaranteed work, cap ancestry and period
before claiming execution. A rejected claim returns to settlement.
A successful one arms a new timer and uses the successor's root.
The AP alone can put either record into RUNNING. There is no point
where it owns two execution claims.

A parked call, fault, unserved call (including a deferred runtime
ticket), exit or preemption takes the shared path. Settlement collects
both returns and cancels an unused offer. A primary cancelled before
dispatch also triggers cleanup if a successor remains. Release and
acquire transitions protect each record independently.

## Evidence and limits

Staging after timer preemption regressed weighted CPU service even
when selection considered peers. Both experimental policies failed
all six multi-CPU demand guests. Reserving the next task removes it
from competition before the outgoing slice has been charged. Restrict
lookahead to voluntary yields. The time between ranking and execution
can still change the relative weights. See the [local results](../milestones/176-local.md).

This is a bounded step. The second yield still returns to RUNTIME.
The two records consume additional static memory per supported CPU.
Extending the batch unconditionally risks hiding still more runnable
work. A persistent local queue needs independently pinned task
records, live weighted ranking, a revocation protocol for changes of
ownership and a period transition that remains safe during stealing.
