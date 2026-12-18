# Concurrency audit at ab02b67

Read with the [lock graph](../architecture/LOCKING.md). These are
source-level dependencies. No deadlock, duplicate execution or lost
charge is inferred solely from a wait edge.

## D01 — The mixed dispatch path

1. [yield_task](../../kernel/src/tasks/children.rs) and
   [nova_timer_handler](../../kernel/src/tasks.rs) first try local rotation.
   Empty-queue continuation and switching to a competitor are different cases.
2. A miss can enter shared selection, activate the selected root, lend work
   and call [admit](../../kernel/src/tasks/rotation.rs). Admission needs a
   supervisor, ordinary worker, sole waiting BSP supervisor, AP loans and
   compatible policy. Dedicated sets and benchmark builds are excluded.
3. The pair owns both spaces. Its local switch checks policy and deadline,
   claims and pins the new space, changes CR3 and trap identity, then unpins
   and releases the old space. Two turns force reconsideration. An AP
   entering settlement can end the rotation much earlier.
4. RuntimeSlot::synchronized restores the pair even for unrelated work.
   The observer instead checks detached state in place, but still holds
   RUNTIME while checking all shared queues. Its scan changes contention.

**Consequence.** Eliminating tickets inside successful rotations alone
leaves admission and revocation frequency unconstrained. Count requests
that miss, including the reason, and trace whole decisions. A distant
tenant changing an unrelated object should not force a local dispatch
to give up its contexts.

## D02 — Recall is a progress protocol

[call_guard](../../kernel/src/tasks.rs) reserves a ticket. A recall while
waiting moves the ticket to RETURN_TICKETS so the AP can publish its
return before settlement. [recall](../../kernel/src/ap/loans.rs) requests
return and polls for withdrawal, cancellation or reclaim. [Mailbox
transfer](../../kernel/src/tasks/mailboxes.rs) uses an AP try-lock loop
with recall checks for the same reason. These are deliberate escape paths.

A caller that retains ownership while waiting still depends on a running
peer reaching a safe point. The poll loop gives no independent wall-clock
bound. Instrument time from request to departure, return publication and
settlement separately. Where a deadline expires, retain ownership records
and charges until quiescence is proved. Never infer safe reclamation from
elapsed time. Replay recall before ticket reservation, in the queue, at
handoff, during a mailbox wait and during fault or exit.

## D03 / D04 — Period close and idle

[PeriodGate::close](../../abi/src/time.rs) excludes new charges and waits
for active participants. [roll_period](../../kernel/src/cputime.rs) scans
accounts while closed. [roll_cpu_period](../../kernel/src/tasks/scheduling.rs)
also services disk periods, throttled tasks and entitlement changes.
Moving selection off RUNTIME cannot by itself bound this pause. Preserve
the cut between periods and outstanding leases. Test the last eligible
slice on two siblings during cancellation and rollover.

The BSP publishes idle before releasing scheduler ownership. Its final
queue check, HLT, IRQ entry and bounded recovery are separate events.
Five unconfirmed returns remained after late interrupts in the last
[profile matrix](../measurements/177-mixed.txt). This is an evidence
gap. Reconcile sequence numbers across publish, enqueue, notification,
gate, rescan and claim, including an AP that parks without an enqueue.
Classify quota-only waits separately. Keep the mixed diagnostic visible.

## D05 / D07 / D08 — Identity and teardown

[domains::destroy](../../kernel/src/tasks/domains.rs) marks a subtree,
collects victims from live slots, cancels them outside that initial
transaction and finally releases mailboxes and records. [cancel_all](../../kernel/src/tasks/children.rs) also rechecks slot membership.
Preserve the current restrictions on who can create replacements.
Before concurrent creation is allowed, carry a generation across
each unlocked interval and validate it on return.

[Mailbox send and receive](../../kernel/src/tasks/mailboxes.rs) can finish
under TABLE alone. A blocking miss can require scheduler registration.
An endpoint split needs one commit point for consuming a message or
installing a waiter. Replay send between those steps, revocation during
delivery, close after commit and recipient reuse. Validate exactly one
terminal outcome and balanced buffer pins. Test fixed service restart
separately from domain mailboxes.

## Review limits

The original stalled cancellation in [M177](../milestones/177-local.md)
has no proven cause. In-place restoration reduced copying. A passing
rerun does not isolate stack pressure from ordering. Measure stack high
water on the AP and BSP separately and capture the last ownership event
on timeout. Preserve the failing scenario even if it becomes intermittent.
