# ADR 0123 — Serving CPU guarantees first

Roadmap item 9 asks that guaranteed CPU budgets be served first, that spare time be shared by weight and that domains be throttled at their limits. [ADR 0122](0122-cpu-limits.md) added the quotas, their admission and the limits. This milestone serves guarantees first and adds the item's victim scenario on 1, 4 and 16 vCPUs. Weights are the next step.

## Entitlement

A task is **entitled** while a domain on its path has guaranteed time left in the period. The path runs from the task's own domain up to, but not including, the root. A domain has time left when it has a nonzero guarantee and its period counter is below that guarantee.

- The counters of ADR 0122 hold the subtree's charges. A tenant's guarantee therefore covers the tasks of all its subdomains, and a subdomain with a guarantee of its own stays entitled after the tenant's guarantee is used up.
- The root's guarantee is the whole capacity. Counting it would make every task entitled, so the root is excluded.
- The system domain's reserve of a tenth of one CPU (`time::SYSTEM_CPU_US`) is a guarantee like any other, so the supervisor is entitled while it has used less.
- A task without a domain, as in programs without a domain supervisor, is never entitled. Those programs schedule as before.

The guarantees are kept in cycles beside the limits, as atomics written under the kernel lock when `TASK_DOMAIN_CPU` succeeds and cleared when a domain slot is recorded again.

## Two bands

Every CPU has two run queues: a guaranteed band and the ordinary one. Both are `CpuQueues` with the locking and stealing rules of [ADR 0109](0109-per-cpu-run-queues.md) and [ADR 0118](0118-ap-run-queues.md), and a slot is in at most one of them.

- **Queuing.** A task joins the guaranteed band of its CPU if it is entitled when it is queued, and the ordinary band otherwise.
- **Taking.** A CPU takes from the guaranteed band before the ordinary one. An AP first takes its own guaranteed queue, then steals from other APs' guaranteed queues, and only then turns to its own ordinary queue and to stealing ordinary tasks. The BSP takes its own guaranteed queue, then its ordinary queue, and when both are empty it steals in the same band order.
- **The BSP's tick.** A tick switches an entitled task only for another entitled task. Otherwise the entitled task alternates with ordinary tasks, which can halve its time on one CPU.
- **The period roll.** It moves every queued ordinary task whose domain is entitled again to the guaranteed band of the same CPU. That walk is the same as the one that unthrottles tasks.

A task in the guaranteed band may have used its domain's guarantee while it waited. It runs for one more slice. The kernel checks entitlement only when it queues a task, not when it takes one. That bounds the excess like the overrun of a limit: one tick or slice per task and period.

The guarantees are served only as fast as the CPUs notice them. A CPU switches tasks at a BSP tick or at the end of an AP slice. A victim that becomes runnable while every CPU runs ordinary tasks therefore waits for at most one tick or slice. That is the tolerance of the scenario below.

Admission keeps the guarantees within the capacity less the system reserve. A tenant with enough runnable tasks therefore gets its guarantee whatever else runs. A tenant with fewer tasks than its guarantee needs, such as one task against a guarantee of more than one CPU, gets what its tasks can use.

## Reporting

The CPU limits line now also counts tasks moved ahead at a period's start:

`CPU limits: P periods of 100 ms rolled, tasks were throttled T times and entitled tasks were moved ahead M times.`

## The CPU isolation scenario

`run cpu` starts the domain supervisor with the argument `cpu`:

1. It reads the CPU capacity and creates a victim tenant with a subdomain. The victim runs one task on one CPU and two with more CPUs. It is guaranteed 70 ms per 100 ms for each task: 70 ms on one CPU, 140 ms otherwise.
2. It starts eight `churn` tasks per CPU, at most 64, in an adversary tenant without a guarantee. Each one works out checksums forever without a system call.
3. It starts the victim's `work` tasks in the subdomain, so that only the tenant's guarantee covers them. Each works out 30 checksums. The supervisor waits for them.
4. It reports the victim's CPU time, the window and what the adversary used meanwhile, and then tears both tenants down.

The victim's tasks need more than its guarantee, so in every full period they must get at least the guarantee. The numbers are chosen so that weaker schedulers fail:

- Strict alternation with the adversary would give one task only half of a CPU, below 70 ms.
- Two tasks need more than the BSP alone, which steals guaranteed tasks when its own queue is empty.

## Scenarios that waited by polling

Serving the system domain first changes which task runs first when the supervisor polls for a tenant's progress. The tenant scale scenario waited until the adversary held every free mailbox and then tore it down. The adversary's report comes after its last mailbox, and the entitled supervisor now often ran before it. The adversary therefore creates a subdomain once it has reported, as the heap grower already did, and the supervisor waits for that subdomain.

## Alternatives

- **Deadline or virtual-time scheduling per domain.** It is exact, but it needs a sorted structure across CPUs, or a lock per domain, in place of the constant-time FIFO queues. Two bands keep every queue operation constant-time. The period roll walks the slots once, as the unthrottling walk already does.
- **Checking entitlement when a task is taken.** That would demote stale entries. It adds a second walk or a requeue at every take, and the slice it saves is inside the tolerance.
- **Pushing entitled tasks at the head of a single queue.** That needs no second queue, but it turns the entitled tasks of one CPU into a stack and starves the older ones.
- **Reserving CPUs for guaranteed domains.** That is exclusive CPU sets, roadmap item 10. It wastes the reserve when the guaranteed tenant idles.

## Threat model

- **Claiming guaranteed time.** A tenant cannot claim guaranteed time it was not given. Only a holder of the parent's configure right sets a guarantee, under the admission rules.
- **Starving a guaranteed tenant with many tasks or subdomains.** The adversary's tasks are all ordinary while its domains have no guarantee, so the bands do not depend on how many tasks it runs.
- **Starving others with a guarantee.** A guaranteed tenant can take its guarantee and no more ahead of others. After that its tasks are ordinary. Its limit still throttles it.
- **Starving the supervisor.** The system domain is entitled within its reserve, so a spinning tenant cannot keep the supervisor from tearing it down.
- **Exploiting the tolerance.** A tenant cannot use the tolerance beyond one slice per task and period. A guaranteed tenant with many tasks can run that much past its guarantee in the guaranteed band, as with a limit.

## Acceptance tests

- **`cargo xtask test-cpu-isolation`**, which `cargo xtask test` runs after the tenant scale guest. It boots guests with 1, 4 and 16 vCPUs and runs `run cpu` in each.
  - The victim's CPU time must reach its guarantee in every full period of the window. A period may last 100 ms plus one 10 ms tick or slice, so the window holds at least one full period fewer than it would hold such periods.
  - The victim and the adversary together must have kept the CPUs that run tasks at least half busy. In probe builds one AP observes the runtime instead.
  - At least one entitled task must have been moved ahead at a period's start.
- **`cargo xtask test-domains` and `cargo xtask test-tenants`** still pass. The limited tenant, the 64 tenants and the runtime observer are unchanged.
- **Mutations on the isolation guests.** Each of these must fail the harness:
  - no task is ever entitled;
  - the guarantee is never recorded;
  - entitlement ignores the domains above the task's own;
  - a tick switches an entitled task for an ordinary one;
  - an AP takes its own ordinary queue before the guaranteed band;
  - the BSP takes its ordinary queue first;
  - the period roll moves no task ahead. The victim's time alone does not catch this, because a victim left in the ordinary band runs late and then stays in the guaranteed band. The harness requires the report's count of tasks moved ahead.
