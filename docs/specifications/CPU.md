# M165 — CPU budget contract

This specifies the M164 scheduler and M165 acceptance checks. No syscall
or scheduler policy changes here. See [limits](../adr/0122-cpu-limits.md),
[guarantees](../adr/0123-cpu-guarantees.md), [weights](../adr/0124-cpu-weights.md)
and [renewals](../adr/0164-ap-renewal.md).

## Admission and ownership

Use integer CPU microseconds across serving logical CPUs. A nominal period
P is 100,000 µs. With N serving CPUs root capacity is N × P. Reserve 10,000
for the system. For each configured non-root domain d, require

- 0 ≤ guarantee(d) ≤ limit(d) ≤ limit(parent).
- Sum of immediate child guarantees ≤ guarantee(d), including root capacity
  and its system reservation. Reject a parent reduction that breaks a child.
- An exclusive set of k logical CPUs requires k × P of backing guarantee.
  Only eligible direct children of root can hold one. Count its cost within
  the reservation once. Retain sibling placement constraints.

Example with four serving CPUs and no other tenants. Guarantees of 240,000
and 150,000 fit exactly. Increasing either by one fails. A single runnable
thread cannot consume 240,000 in 100 ms even if admission succeeds.
Capacity admission alone cannot establish feasible execution (M167).

Today the charged owner is the task domain. CPU ownership includes kernel
work while the task holds execution. Add each published charge once to that
domain and each ancestor. Never sum ancestor totals with their descendants.
For a closed period the root must reconcile with direct charges, including
the system. Retired usage stays accounted. Independent service tasks retain
their own charges. M171 will require explicit bounded delegation before
changing the payer. Future vCPUs and host work must reconcile separately.

## Dispatch and time

A finite exhausted limit anywhere on the path blocks further dispatch until
rollover. Otherwise any non-root ancestor or the domain itself below its
guarantee makes the task entitled. Prefer entitled queues. For spare time
compare excess usage divided by weight at the diverging sibling domains.
Weights describe competition for excess capacity. An idle reservation does
not bank future service. A continuously runnable victim needs sufficient
eligible workers and accessible CPUs for a service test.

Period closure serializes published charges. The next period starts at
observed rollover. A late timer lengthens a period and skipped periods
create no credit. A charge crossing the boundary belongs to the period
of publication. A timer can renew an uncontested AP loan up to 24 times
after charging, subject to ADR 0164 including no finite non-root cap.
The nominal AP quantum is 4 ms. Interrupt delay, concurrent in-flight work
and publication latency preclude deriving a hard overrun bound from it.

## Executable checks

Run from the workspace root with the pinned toolchain.

- `cargo test --locked -p nova-tests --test domains --test time` exercises
  hierarchy, exclusive sets, time arithmetic and ledger synchronization.
- `cargo test --locked -p xtask` checks boundaries and inconsistent reports.
- `cargo xtask test-domains` requires at least ten rollovers and nonzero
  throttling. For its two burn tasks let E be elapsed µs and U charged µs.
  Require 60,000 ≤ U ≤ (floor(E/P) + 1) × (20,000 + 2 × 10,000).
  This legacy window allows 20,000 µs extra per counted period, including
  the partial-window allowance. It cannot detect every single-period
  overrun. A universal cap requires measuring outstanding execution (M169).
- `cargo xtask test-cpu-demand` and `cargo xtask test-delivery` each repeat
  1, 4 and 16 vCPU cases three times. Keep every failure. For the sustained
  CPU window require exactly matching parent and only-child reports.
  With G = 70,000 × min(N, 2), require at least ten contiguous full
  periods, minimum service ≥ G and total service × 100,000,000 ≥ G ×
  covered nanoseconds. A surplus cannot offset a deficient minimum.
  The older aggregate workload has separate tolerances including 75% on
  16 vCPUs. It cannot substitute for full-period evidence.

For CPU, head + covered + tail must equal 1,500,000,000 ns, with each
edge ≤ 125,000,000 ns. The longest duration L is truncated to µs and
must be in [100,000, 125,000]. For n complete periods, covered time must
fit [(n − 1) × 99,999,999 + L × 1000, n × (L × 1000 + 999)] ns.
The lower bound allows conversion rounding. Total service must cover
n × reported minimum because both use the same integer samples. These
are necessary consistency checks. Only the guest observes individual
intervals. Keep the [144,355 µs observation](../milestones/163-164-local.md)
as a failed duration check regardless of service or subsequent passes.

## M167 exclusive placement

[ADR 0167](../adr/0167-exclusive-capacity.md) tightens backing to equality
for the entire lifetime of an exclusive set. An attempted grant or quota
change with a larger or smaller reservation fails with overcommit and
leaves the existing allocation unchanged. Shared domains retain ordinary
hierarchical admission. Release before resizing.

## M169 in-flight reservations

For a newly lent task, compute the minimum of the AP quantum and
each finite non-root ancestor's limit less published and outstanding
cycles, flooring each difference at zero. Park on zero. There is no
reservation on an entirely uncapped path. All capped grants stay
outstanding across rollover until normal return, cancellation, recall,
failed start or exit. A partial grant shortens the timer. Never renew
a grant. Real consumption is charged independently of the grant size.
See [ADR 0169](../adr/0169-ap-budgets.md) for concurrency and tolerance.

## M176 rollover and returned tasks

After regular promotion, check outstanding loans for renewed entitlement.
Collect published returns through the same single-owner exchange and
placement checks as ordinary settlement. Do not recall a running task
or offer it replacement work during this scan. [ADR 0176](../adr/0176-returned-loans.md)
describes the ownership and timing observations.

An AP completes a permitted voluntary yield against its loan-local
program policy and saved frame. The normal return path still charges
the slice and serializes queue placement. See [M176 local yield](../adr/0176-local-yield.md).

Shared AP calls queue in the runtime FIFO. On a concurrent recall the
AP must publish the returned context before consuming its queued ticket
during settlement. It must not wait for the recalling holder to release
the runtime first. See [M176 mailbox transfers](../adr/0176-mailbox-transfers.md).

[BSP trap identity](../adr/0176-bsp-trap.md) is published at the tracked
root switch. Trap entry checks the stack and active root without
acquiring RUNTIME. A BSP yield observing empty queues returns zero
without a placement transaction. AP settlement and BSP replacement
selection still use RUNTIME.

Uncontested AP yields preserve the remaining timer budget and charge
elapsed cycles. The AP reports these separately from slice-ending
yields. Expired periods disallow local continuation. Contested yields,
caps, outstanding grants, recall and BSP idle retain settlement.

[Local AP dispatch](../adr/0176-local-dispatch.md) permits a direct
switch to one separately owned, uncapped ordinary successor following
a primary yield. The two loan records share a physical CPU but never
an execution claim. Timer preemption, parking, recall and replenishing
the pair retain the shared scheduling transaction.

[Resident AP queues](../adr/0176-resident-queues.md) replace the
one-successor rule. An AP can keep eight independently revocable
contexts, redispatch stopped contexts of the same payer and rotate
on a timer when no other AP-ready work is visible and the BSP is
active. Initial admission and refilling still require RUNTIME.

[AP task queues](../adr/0176-task-queues.md) retain ordinary task
contexts beyond the eight admission records. The queue's unlinker
owns the context. An eligible AP may requeue and claim the next slot
after a yield or timer without RUNTIME. Policy and CPU set writers
recall local work before returning. Admission, stealing, new shared
work and guaranteed or capped scheduling still use RUNTIME.

The BSP checks handoff in the selection transaction on a tick or
a contended yield. For uncapped work without
guarantees on its path, before requeue for AP placement it leaves the
outgoing root and releases the execution claim. The first replacement
or idle decision after this ordinary handoff uses the same guard.
Capped, guaranteed and throttled tasks retain separate selection
after peer wakeup.
Wakeups and any subsequent idle wait occur after
release. A [fixed BSP slot](../adr/0176-bsp-clock.md) charges its permanent
clock without RUNTIME on an uncontested tick in a current, uncapped
period when no shared placement or deferred write needs service.
The timer and yield paths activate a selected replacement under the
selection guard. AP retirement refills under the exit guard.

The BSP uses the role in its current trap snapshot for domain and
child dispatch. [Frame-window operations](../adr/0176-frame-window.md)
can keep one guard across both CR3 switches. These operations still
serialize access to the allocator and task metadata.

Ordinary AP admission can fill an empty per-task queue directly.
Initial placement still selects a task in the shared scheduler.
An AP notified of a local admission checks its queue before sleeping,
even when there is no primary loan in its bank.

[Retirement diagnostics](../adr/0176-runtime-diagnostics.md) defer BSP
buffer report output until after release of RUNTIME. Buffer mappings
and resource charges still change under the retirement guard.

The [local runtime watch](../adr/0176-local-runtime-watch.md) rejects
a runtime reservation or try-lock on a measured local return. The
coverage excludes slow transitions, including contested selection,
initial admission, policy change, blocking waits and retirement.

## M177 local dispatch in progress

[ADR 0177](../adr/0177-local-dispatch.md) extends permanent execution
clocks to the boot-selected slot capacity. An uncontested BSP renewal
also covers pinned desktop children and single-CPU dynamic tasks.
An AP checks its own and stealable placement queues before abandoning
ordinary local rotation. Guaranteed work still vetoes direct rotation.
Contested BSP selection and shared placement still acquire RUNTIME.

The placement report counts removals from shared AP queues. A transfer
from a persistent local queue consumes a local publication instead.
Requeue by the executing CPU continues that publication. Each successful
steal ends it. Compare steals with publications independently, and
include both sources in the aggregate steal count for locality checks.

For a program owned exclusively by the BSP, timer and yield switches
between different runnable tasks borrow the BSP slot through the root
switch. This mode covers a uniprocessor and programs restricted to
fixed slots or pinned desktop clients when observation is disabled.
No task can be lent out of that slot. The live observer and programs
with movable tasks on SMP retain shared selection. The BSP slot is
never consulted by APs for settlement.

Blocking selection commits the replacement or releases the old BSP
claim before leaving the scheduler. IPI delivery and HLT remain outside
the scheduling guard. The BSP counts late interrupts during bounded
recovery as a subset of initially unconfirmed halts. The host still
checks raw waits against actual gate totals.

A quota-only idle decision can survive intermediate PIT interrupts in
the same calibrated period. Require no AP loans, no runnable queue,
no reply and no deferred write. Keep rollover, retries and wakeups
under scheduler ownership. A spurious return alone cannot renew idle.

Cancellation holds scheduler ownership through recall of a live loan.
Completion that already won remains observable. Domain destroy counts
only cancellations it performed. Parent shutdown snapshots populated
slots and rechecks them before collecting each child.

The BSP publishes idle during selection, before the guard is released,
and retains the mark across reusable quota ticks. Late IRQ polling
allows up to two PIT intervals with an independent iteration limit.

### BSP rotation beside AP work

A domain supervisor yielding to a default-weight, unlimited worker can
retain a supervisor and up to eight ordinary workers during active loans (ADR 0177). The
PIT can also initiate it after shared selection. Expiration of the
period or an unrenewed admission window, BSP placements, queued
guarantees, a pending supervisor reply or deferred writes require shared
reconsideration. Ordinary remote work permits local switching until
placement expires or an idle AP needs refill. A timer charges before testing SYSTEM entitlement
and relative weight. A winning current task keeps its frame and original
deadline. A yield reports the identity of the selected task. Neither
local decision requires a Runtime ticket.

Placement normally expires after 4 ms. Two consecutive collected AP
returns requiring BSP restart permit one 8 ms admission. A subsequent
non-restart clears this preference. Local renewal requires two
successful service turns by each worker, no intervening worker turn
without service, stable membership and less than one window late. A single worker also requires
an 8 ms admission. Multiple workers may renew either placement length. The CPU
period and all per-turn checks still apply.

Open-period AP settlement may append eligible ordinary restarts under
PAIR. The original offer retains its first turn. Thereafter compare
workers using the hierarchical spare-time order. Ties favor the earlier
waiter. Charge before deciding whether a worker timer may switch directly
to another worker. Preserve the supervisor's entitlement. Detached members cannot migrate before withdrawal. Writers restore
the actual execution owner and requeue every waiter before mutation.
Snapshots validate N detached records under PAIR and count N live and
N - 1 waiting without requeueing. See ADR 0177.

### D16 execution handoff

BSP replacement uses adjacent half-open billing intervals sharing one
TSC boundary. Claim and residency lifetimes may overlap during CR3
transfer. Billing intervals on the same CPU may not overlap. See the
[handoff decision](../adr/0177-charge-boundary.md).

### D17 observer capacity

The root limit describes installed capacity. Its guarantee excludes the
AP reserved by a diagnostic observer. Child guarantees including SYSTEM
must fit the latter. See [D17](../adr/0177-observer-supply.md).

On voluntary supervisor yield, if no local replacement is selected,
the BSP can serve a guarantee from a peer AP queue subject to affinity
and normal throttle checks. See [D18](../adr/0177-guaranteed-assist.md).

### Direct BSP restart admission

An AP settling a returned BSP-only operation may transfer the worker
directly to the local rotation before publishing a shared queue entry.
The supervisor stays current until the BSP selects the worker. A first
BSP decision timestamps the placement window on its own CPU.
Withdrawal before acceptance requeues the pending restart on the BSP.
The lock profile counts offers, accepted first turns and withdrawals
before acceptance. The last two counts must sum to the first.

A direct restart offer may consume the final AP loan. The BSP does
not need an unrelated worker to keep running on another CPU. Empty
loan accounting does not imply empty BSP queues or quiescence.

### BSP worker-only dispatch

A voluntary handoff under remote pressure may select two uncapped
workers without guarantees. Keep the waiting worker local for up to
one AP quantum while no AP is idle. A yield switches workers and
a timer compares their weighted usage after charging the current
worker. No additional worker may append and no service vote may renew
the window. Wakeup, mutation and withdrawal preserve the same claim
and root rules as the supervised queue. Idle selection and PIT handoff
alone cannot create this pairing.
