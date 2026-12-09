# ADR 0122 — CPU quotas and limits

Roadmap item 9 asks for CPU guarantees and limits. Guaranteed budgets are served first, spare time is shared by weight, and domains are throttled at their limits. The CPU time model of [ADR 0093](0093-tenant-resource-model.md) defines both quotas as a budget per period across the domain's CPU set: a domain at its limit waits for the next period even if CPUs are idle. Guarantees on a CPU set must sum to at most its capacity less the system domain's reserve.

The item is split. This milestone adds the CPU quotas with their admission rules and enforces limits on the CPU time counters of [ADR 0121](0121-cpu-time-accounting.md). Serving guarantees first and sharing spare time by weight come next. They need a change of the order in which CPUs take tasks, and the victim scenario on 1, 4 and 16 vCPUs.

## Quotas

A domain's CPU guarantee and limit are microseconds of CPU time per period of 100 ms (`time::CPU_PERIOD_US`), summed over every CPU that runs tasks.

- **The root's capacity** is one period per such CPU: the BSP and every AP that serves loans at the program's start. On the four-vCPU guests that is 400 000 µs.
- **The system domain** is guaranteed a tenth of one CPU, 10 000 µs, and is never limited.
- **A new domain** has no guarantee and its parent's limit.

`TASK_DOMAIN_CPU` (70) sets a domain's guarantee and limit with the admission rules of the other resources ([ADR 0096](0096-memory-guarantees-and-limits.md), [ADR 0097](0097-kernel-object-limits.md)):

- the guarantee must not exceed the limit;
- the limit must not exceed the parent's;
- the siblings' guarantees together must not exceed the parent's guarantee;
- a domain keeps at least the guarantees its children hold;
- no child keeps a limit above the domain's.

The root's capacity less the system domain's reserve therefore bounds the guarantees. A destroyed domain returns its guarantee to its parent. `TASK_DOMAIN_CPU_QUOTAS` (71) reads a domain's guarantee and limit. Both operations need the matching capability rights, and the root, the system domain and the caller's own domains cannot be configured. The tree's rules are host-tested.

## Period counters

Each domain slot has a counter of the cycles its subtree was charged in the current period, and its limit in cycles. The counter and the limit are kernel atomics beside a copy of the domain's parent. Charges reach the counters at three points:

- When a CPU releases a task's execution, it adds the cycles to the counters of the task's domain and of every domain above it. A task learns its domain when it is first queued.
- At each PIT tick, the BSP charges its running task so far without releasing it. This keeps the counters current before the BSP chooses the next task. Without that charge, a task taken while the outgoing one was still unreleased ran one more tick.
- When a period has ended, the next check under the kernel lock clears every counter and starts a new period at once. Skipped periods are not owed. A release that races the roll is counted in one of the two periods.

The period starts lazily. On an idle machine the next PIT tick notices that it ended, so a period lasts 100 to about 110 ms.

## Throttling

A task is throttled when its domain or any domain above it has used its limit in the current period. For the task that a CPU is running, the cycles since its claim count too. A throttled task keeps its saved context in its record, off every run queue, like a task that waits on a mailbox. The kernel checks for throttling at four points:

1. **Queuing.** When a task is queued, after a yield, a preemption, a return from an AP or an answered wait.
2. **Taking.** When a CPU takes a task off a run queue, because a domain may reach its limit while the task waits there.
3. **The BSP's tick.** The tick throttles the running task even when nothing else is runnable. The BSP then runs another task, or halts until a task becomes runnable.
4. **The period roll.** It queues every throttled task again, unless its domain is still over its limit.

While any task is throttled, the BSP idles instead of ending a mailbox wait that no task could answer ([ADR 0114](0114-mailbox-waits.md)): the throttled task may still send.

APs need no tick of their own. A lent slice ends at its one-shot timer, and the return queues the task through the first check. A domain can therefore run past its limit by up to one BSP tick or one AP slice for each of its running tasks in each period. The kernel does not arm a timer for the exact moment a domain reaches its limit.

## Reporting

`TASK_CLOCK` (72) returns nanoseconds since calibration, for scenarios that measure their own windows. Each program with domains reports the periods it rolled and how many times it throttled tasks:

`CPU limits: P periods of 100 ms rolled and tasks were throttled T times.`

## Alternatives

- **Charging domains only at release.** The BSP's running task is charged only when it is switched out, so the tick would choose with stale counters. Measured on one vCPU, the tenant used up to 40 ms per period against a 20 ms limit, versus 23 to 28 ms with the tick charge.
- **One-shot timers at the limit.** Throttling at the exact moment would remove the overrun. It needs a per-CPU timer reprogrammed at every switch and a calibrated LAPIC timer. That is left for the guarantee work if its tolerance needs it.
- **Domain records as the counters.** Releases happen on APs outside the kernel lock, while the records live in object pages under it. Atomics beside the records keep releases lock-free.
- **Per-CPU budgets.** They would need a CPU set per domain, which item 10 introduces with exclusive sets. Until then all CPUs form one set, as ADR 0093 allows.

## Threat model

- **Escaping a limit in a subdomain.** A tenant cannot do this, because a subdomain's charges reach every ancestor's counter.
- **Escaping a limit through kernel work.** That work is charged, since the counters include kernel time while the task is owned (ADR 0121).
- **Escaping a limit with more tasks.** That only widens the overrun to one tick or slice per task and period. The limit holds across them.
- **Starving others with a limit.** A tenant cannot do this: a limit only stops the limited subtree, and throttled tasks hold no CPU.
- **Configuring itself.** A tenant cannot change the quotas of its own domain or of anything above it.
- **Guarantees.** They are admitted but not yet enforced. A guaranteed tenant can still be crowded out by unlimited ones until the next milestone.

## Acceptance tests

- **Host test.** `domains::cpu_quotas_follow_the_tree` covers capacity and the system reserve, invalid and over-committed settings, children's limits and guarantees, inheritance, and a destroyed domain returning its guarantee.
- **`cargo xtask test-domains`, on one and four vCPUs.** A tenant limited to 20 ms per 100 ms runs two fixed-work `burn` tasks in a subdomain while the supervisor waits for them. In every period the run touched, its CPU time must stay within the limit plus a tick or slice per task, and the work must need at least three periods' limits. The kernel must report throttles. Settings above the limit, and guarantees that would take the system's reserve, are refused.
- **Mutations on the domain guests.** They must fail the domain harness when:
  - throttling never applies;
  - counters are never cleared;
  - throttled tasks are never queued again;
  - the tick ignores limits;
  - charges reach only the task's own domain;
  - the idle BSP ends waits while tasks are throttled.
