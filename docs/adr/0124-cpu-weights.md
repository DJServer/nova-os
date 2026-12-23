# ADR 0124 — Sharing spare CPU time by weight

Roadmap item 9 asks that guaranteed budgets be served first, that spare time be shared by weight and that domains be throttled at their limits. [ADR 0122](0122-cpu-limits.md) added the limits and [ADR 0123](0123-cpu-guarantees.md) the guarantees. This milestone shares the time beyond the guarantees by weight and completes the item.

## Weights

Every domain has a CPU weight from 1 to `domains::MAX_CPU_WEIGHT`, 10 000. A new domain starts at `DEFAULT_CPU_WEIGHT`, 100, whatever its parent's weight. Weights only compare siblings, so they have no admission rule.

`TASK_DOMAIN_CPU_WEIGHT` (75) sets a domain's weight, or reads it when the requested weight is zero, and returns the weight in effect:

- Setting needs the configure right. As with `TASK_DOMAIN_CPU`, the root, the system domain and the caller's own domains cannot be set.
- Reading needs the read right.
- A weight of zero or above the maximum is refused with bad argument.

The tree records the weight beside the guarantee and limit, and its bounds are host-tested. The kernel keeps a copy in atomics beside the period counters.

## Spare time and its order

A domain's **spare time** in a period is what its subtree was charged beyond its guarantee. The comparison uses the period counters of [ADR 0122](0122-cpu-limits.md).

Two ordinary tasks are compared where the paths from the root to their domains part. The two domains there are siblings, and the one with less spare time for its weight runs first: `spare(a) * weight(b) < spare(b) * weight(a)`. Tasks of one domain tie. So do tasks of a domain and of its descendant, and tasks without a domain.

- A tenant's weight covers every task of its subdomains. Below it, the subdomains' weights divide the tenant's share.
- Guaranteed time is not spare, so a guaranteed tenant does not lose its place among its siblings for what it was guaranteed.
- The counters restart every period, so the shares are per period.

## Taking ordinary tasks

The guaranteed band of ADR 0123 is unchanged and still taken first. In the ordinary band:

- **Own queue.** A CPU takes the best of the first 16 tasks of its ordinary queue rather than the head. Of equal tasks it takes the earliest, so tasks of one domain keep their FIFO order. `CpuQueues::pop_best` scans the window under the queue's lock, and its rules are host-tested.
- **Other queues.** Before it takes its own best, a CPU compares the best of up to four other APs' ordinary queues. The probes start at a different AP each time. It steals a task that runs before its own best. Without that step, the tasks of a domain placed on one AP stay there: each returns to its AP after its slice, and a CPU steals only when its own queue is empty. On four vCPUs the heavy tenant below then got 63% instead of 72 to 74%.
- **Nothing left.** With nothing of its own and nothing better among the probes, a CPU steals the head of another AP's queue as before.
- **The BSP's tick.** It keeps an ordinary task running when that task runs before the best queued one. Otherwise the task would alternate with tasks that are ahead of it.

The window and the probes bound the work under the kernel lock. A task beyond the window waits until the tasks before it leave. A domain behind its share on an AP that no probe reaches waits until a probe does.

## Reporting and the scenario

`run cpu` adds a weights phase after the guarantee phase:

1. It sets a light tenant's weight to 100 and a heavy tenant's to 300, after reading the default and having a weight above the maximum refused.
2. The light tenant spins two tasks per CPU.
3. The heavy tenant runs one task of fixed work per CPU, in a subdomain of the default weight, while the supervisor waits for them.

The supervisor reports both tenants' CPU time over the window:

`CPU: tenants weighted 100 and 300 used L us and H us of CPU time in W us with S and T tasks on C CPUs.`

By weight, the heavy tenant gets three quarters of the time. By task count it would get a third.

## Alternatives

- **A sorted structure per CPU, as in fair schedulers.** Virtual-time trees give exact shares, but every queue operation becomes logarithmic and needs a key that changes as counters grow. A window over the FIFO queues keeps the operations bounded, and ties keep the order.
- **One global ordinary queue.** It would share time exactly across CPUs, but it gives up the per-CPU queues and their locality ([ADR 0118](0118-ap-run-queues.md)).
- **Weights as slice lengths.** Longer slices for heavier domains would need per-domain timers on every AP, and they would weigh tasks, not domains.
- **Probing every queue.** That is exact across CPUs, but it costs a scan of every AP for each take under the kernel lock. Probing at every fourth take only lowered the four-vCPU share to 69%, with no measurable change in lock waits.

## Ranking by one reading

Added in M180. A pick reads the parent, the spare time and the weight of
each candidate's domain once and compares those readings. Before, every
comparison looked up both task records and read both accounts again.
The domain comes from the task's permanent clock row, which is the value its
address space reports, so ranking no longer visits the page of each queued
task. Queue membership keeps the slot's occupant live, and RUNTIME covers the
shared queues. Payers of local loans come from their loan records as before.

The order is unchanged. Other CPUs may charge a domain during a pick, as
they could between two comparisons, but one pick now ranks all candidates
by the same reading. An AP that found its best task takes that one without
ranking the queue again. See the
[measurements](../measurements/180-task-ranking.txt).

## Threat model

- **More tasks.** A tenant gains no spare time by running more tasks. The comparison uses its domain's counter, not its tasks.
- **More subdomains.** A tenant gains nothing by creating subdomains. Siblings are compared where the paths part, so a tenant's subdomains share its weight.
- **Raising its own weight.** A tenant cannot do this. Only the holder of a configure capability for the domain can, and never for the caller's own domains.
- **Starving a light domain.** A heavy weight cannot do this. A domain's spare time grows while it runs, so lighter siblings come first again within the period. A weight of 10 000 against 1 still leaves the light domain its share.
- **Guarantees and limits.** Weights affect neither: entitled tasks are taken first and throttled ones not at all.

## Acceptance tests

- **Host tests:**
  - `domains::cpu_weights_are_bounded_and_kept` covers the default, the bounds, weights kept across quota changes, and children starting at the default.
  - `smp::the_best_slot_in_a_window_leaves_the_queue_first` covers the window, ties in FIFO order, a kept best and the peek.
  - `smp::a_pick_by_key_reads_each_slot_once_and_agrees_with_pairwise_ranking` compares picks by key with pairwise ones on random shares, weights and lanes.
- **`cargo xtask test-cpu-isolation`.** On 1 and 4 vCPUs the heavy tenant must get at least two thirds of the two tenants' time. On 16 vCPUs the share is reported only.
- **The ADR 0123 checks.** The guarantee checks are unchanged on 1 and 4 vCPUs. On 16 vCPUs they now require three quarters of the guarantee; see the milestone record. The count of tasks moved ahead at a period's start is now required on 1 vCPU only. With more CPUs the probes take the victim's tasks before they wait in an ordinary queue, and runs on 4 vCPUs reported none.
- **`cargo xtask test-domains` and `cargo xtask test-tenants`** still pass.
- **Mutations on the isolation guests.** These must fail the harness:
  - weights ignored;
  - a weight never recorded;
  - leaves compared instead of the siblings where the paths part;
  - no probes of other queues;
  - the tick switching an ordinary task that runs first.

  A mutation that counts guaranteed time as spare survives. No tenant in the scenario has both a guarantee and siblings competing for spare time.
