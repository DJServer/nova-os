# ADR 0125 — Exclusive CPU sets

Roadmap item 10 asks that cores be dedicated to a domain, with hyperthread siblings kept out of other tenants, and that no other tenant's task run on them. [ADR 0123](0123-cpu-guarantees.md) and [ADR 0124](0124-cpu-weights.md) share CPU time on every CPU. This milestone adds sets of whole cores that only one tenant's tasks run on.

## Sets of whole cores

A **set** belongs to a tenant, a child of the root other than the system domain. It holds whole cores: every hardware thread of each. Only tasks of the tenant's subtree run on its CPUs, and those tasks run on no other AP. A thread left idle in a set stays idle, so no other tenant shares a core's caches, execution units or branch predictors with the tenant through a sibling thread.

`TASK_DOMAIN_CPU_SET` (76) dedicates a number of cores to the tenant in a capability slot, or releases its set when the number is zero. It returns the logical CPUs of the set in effect. The rules of `TASK_DOMAIN_CPU` apply: it needs the configure right, and it cannot set the root, the system domain or the caller's own domains.

- **Which cores.** The kernel chooses cores with the lowest CPU slots among those whose every thread is an AP that serves loans, outside other sets. APs that serve loans are those idle or running a lent task now, or that ran a lent slice in the program. A probe build's observer AP is excluded. The BSP's core stays shared: the BSP runs the system tasks and serves calls that APs return to it. Too few such cores is TASK_BUSY. `smp::choose_cores` makes the choice and is host-tested.
- **Threads.** The threads of a core are the CPUs whose APIC IDs agree above the SMT level's bits in CPUID leaf 0x1F or 0xB. The BSP reads the shift once, at boot. Without either leaf every CPU is a core of its own.
- **Guarantee.** A set gives its tenant a period of CPU time per logical CPU in each period. That time counts as part of the tenant's CPU guarantee, which must already cover it, or the set is refused as overcommitted. The guarantee cannot then fall below the set. The set's time is carved from the root like any guarantee, so other tenants' guarantees fit in the shared CPUs. The tree records it as `CpuQuota::dedicated`.
- **Changes.** A tenant holds one set at a time. It releases a set before taking another, and a second request is a bad argument. Destroying the tenant releases its set.

## Keeping tasks to their CPUs

The kernel keeps the owner of each CPU, a tenant or none, in atomics that only the kernel lock's holder writes. A task's set is its tenant's, found from the domain path of the period counters.

- **Placement.** A runnable task joins the queue of an AP that may run it: its tenant's set, or a shared AP. With no such AP serving loans, a task with a set joins the shortest queue of its set, and another task the BSP's queue.
- **Stealing.** An AP steals only from APs with the same owner: in the guaranteed band, in the ordinary band's probes and when its own queue is empty. The BSP steals only from shared APs, so tasks with a set stay on it.
- **Lending.** An AP of a set never takes from the BSP's queue. A shared AP skips any task there that it may not run. An idle AP with nothing to run no longer ends the lending round while sets exist: an AP of a set may have work when a shared one has none.
- **Changing a set.** Under the kernel lock, the kernel first calls back the tasks lent to the CPUs that change owner and the tenant's tasks lent elsewhere. Then it changes the owners. Then it places again every queued task that its CPU no longer allows. So no AP starts a task after the change on a CPU that the change closed to it.

The BSP is shared and may run any task. Calls that an AP returns to the BSP, such as spawning and faults ([ADR 0112](0112-ap-task-loans.md)), run there for tenants with sets too. Their user time runs on their set.

## Verifying it

Each AP checks every task it runs, independently of the scheduler's choices. After it claims the task's execution, it compares its CPU's owner with the task's set, and it compares them again as the slice ends. It counts:

- a start on the task's own dedicated CPUs;
- a start or a slice end on another tenant's CPUs;
- a start or a slice end on a shared AP by a task that has a set.

The check at the slice's end catches a task that started before its CPU changed owner and kept running after the change.

The BSP reports the counts after a program that used sets:

`CPU sets: S sets held at most M CPUs; tasks started on their own dedicated CPUs O times, ran on another domain's F times, and ran on shared APs outside their set E times.`

The domain supervisor logs each set's APIC IDs, so the harness can check that they are whole cores:

`Domain configure: id=D cpu set=N apic=A,B,...`

`run cpu` adds a set phase after the weights phase. With one CPU, the request for a core must be refused as busy. With more, the harness starts the guest with two threads per core, and the phase runs as follows:

1. A crowd tenant spins eight tasks per CPU, at most 64. It runs until it has used 50 ms, so that its tasks have run on every AP.
2. An owner tenant asks for a quarter of the cores and is refused as overcommitted.
3. The owner is guaranteed two periods per core and asks again. It must get every thread of its cores while the crowd runs on them.
4. The owner runs one task of fixed work per core in a subdomain, half the set's threads. The rest of the set idles beside the crowd.
5. The owner releases the set, takes the same cores again, and is destroyed.

The supervisor reports:

`CPU: a tenant with N dedicated CPUs used U us of CPU time with T tasks in W us beside K spinning tasks, which used R us.`

## Alternatives

- **Affinity masks per task.** They are more general, but a tenant could then spread its tasks over any CPUs, and keeping other tenants off a core would need every other task's mask. A set per tenant states the isolation directly.
- **Sets of logical CPUs.** These are simpler, but a sibling thread shares the core's caches and execution units with another tenant. Whole cores close that channel.
- **Moving tasks lazily.** The kernel could leave queued and lent tasks where they are and stop them at their next take. But a CPU would then start another tenant's task after the change. The AP's check counts exactly that start.
- **Sets in nested domains.** A tenant's subdomains could carve sets from their tenant's set. That is left for later: the tenant's tasks already share its set by weight and guarantee.
- **Dedicating the BSP's core.** The BSP serves the system and returned calls, so a tenant on its core would share it anyway.

## Threat model

- **Reaching another tenant's cores.** A tenant cannot reach them by spawning, yielding, waiting or creating subdomains. Every path that queues or lends a task applies its set, and the AP's own count would show a breach.
- **Sharing a core through a sibling thread.** Another tenant cannot do this. A set holds every thread of its cores, and the harness checks the APIC IDs.
- **Taking cores without the right.** Only the holder of a configure capability for a tenant can give it a set, never a task for its own domains. The set must fit in a guarantee that the admission rules of [ADR 0122](0122-cpu-limits.md) already allowed.
- **Starving the shared CPUs.** A tenant cannot claim the BSP's core. The guarantees left for other tenants fit in the shared CPUs.
- **Leaving cores behind.** A destroyed tenant's set returns to the shared pool, and a program's start clears every set.
- **Out of scope.** The kernel's own work for a set's tenant still runs on the BSP for calls served there. Interrupts are still routed to the BSP. Caches shared between cores, memory bandwidth and the kernel lock remain shared resources.

## Acceptance tests

- **Host tests:**
  - `domains::exclusive_cpu_sets_are_part_of_the_guarantee` covers the guarantee rule, replacement, the guarantee floor, the children of the root only, and the carve.
  - `smp::exclusive_sets_take_whole_cores` covers the BSP's core, partly taken cores, absent slots, and one and four threads per core.
  - `smp::cpu_masks_intersect_and_subtract` covers the mask operations.
- **`cargo xtask test-cpu-isolation`:**
  - **One vCPU.** A set must be refused.
  - **Four and sixteen vCPUs, two threads per core.** The set must be given twice with the same whole cores off the BSP's. Tasks must start on it, no other domain's task may start on it, and no task with a set may start on a shared AP. The owner's tasks must run at least half the window each.
- **The ADR 0123 and 0124 checks.** They still pass in the same guests, now with two threads per core.
- **Mutations on the isolation guests.** See the milestone record.
