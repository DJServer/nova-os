# Scalability audit at ab02b67

## D06 — What grows today

[Layout::for_frames](../../abi/src/objects.rs) rounds the frame count up
in units of 8,192 frames, clamped to 4 through 12. These are layout
capacities. They do not predict the number of simultaneous applications.

| Resource | Per unit | Four units | Twelve units |
| --- | ---: | ---: | ---: |
| Task slots in the layout | 320 | 1,280 | 3,840 |
| Domains | 256 | 1,024 | 3,072 |
| Buffers | 128 | 512 | 1,536 |
| Mailboxes | 128 | 512 | 1,536 |

[Object records](../../kernel/src/tasks/objects.rs) can grow within the
layout. [Grants](../../kernel/src/tasks/grants.rs) use 16 inline entries
and sparse 64-entry leaves with a frame array dimensioned by the task
maximum. Raising one constant also affects link storage, masks, grant
addresses and slot widths. [Domain depth](../../abi/src/domains.rs) is
bounded at eight. Depth is an explicit bound on accounting work and
should be reviewed separately from object population.

[Scheduler storage](../../kernel/src/scheduler_storage.rs) reserves
48 bytes per account in the non-benchmark build, 24 per task clock and
two 6-byte links per task. At twelve units this is 285,696 bytes, or
70 pages rounded up, excluding the actual task records, stacks, grant
pages, CPU-local banks and mapping overhead. Benchmark accounts are 96
bytes each. Dense arrays may share cache lines. Only a matched native
counter experiment can quantify false sharing.

The [scale gate](../ROADMAP-TENANT-ISOLATION.md#novaos-020-acceptance-criteria)
still requires eliminating fixed table bounds. Test growth across the
old ceiling, failed expansion, quota rejection, return to baseline and
reuse under load. Preserve enforceable configured limits. Do not turn
memory exhaustion into unbounded allocation.

## D01–D04 — Distinct dimensions of scale

[ACPI](../../abi/src/acpi.rs) exposes a 256-processor representation.
[AP loans](../../kernel/src/ap/loans.rs) define eight bank lanes per CPU.
[Per-slot ready records](../../kernel/src/ap/loans/ready.rs) are separate.
A bank size is not an overall queue capacity. Inventory, simultaneous
runnable tasks, live parked tasks and delivered service are four different
measurements. A 100,000-task workload would exceed today's geometry.
Neither that population nor 256-way service is certified.

[Recorded M177 measurements](../measurements/177-mixed.txt), second
matrix, Apple M3 Pro arm64, QEMU 11.1.4 x86_64 TCG q35, 256 MiB.
One guest per cell, each exited 59.

| vCPUs | Observer | BSP yield / timer | Switches with AP progress | Admissions | Inspections | Unconfirmed minus late |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 4 | off | 133 / 6 | 126 | 1,027 | 0 | 1 |
| 4 | on | 246 / 24 | 139 | 950 | 2,603 | 1 |
| 8 | off | 150 / 13 | 147 | 1,009 | 0 | 3 |
| 8 | on | 342 / 19 | 220 | 904 | 4,266 | 0 |

Unobserved waits were 7,749 of 74,198 tickets and 11,505 of 74,428.
The profile includes the two-owner phase before the 1,280-worker scale
phase. Counts span the whole program. The AP progress counter records a
change in AP local yields since admission or the previous turn. It cannot
attribute progress to a particular tenant. Two switches can occur per
admission. These counts establish path coverage only. The earlier
[M176 measurements](../milestones/176-local.md) use different workloads.
Do not derive a speedup or assign historical 24/32-CPU misses to one lock.

## D13 — Required experiment before a performance claim

Keep local QEMU at 1, 2, 4 and 8 vCPUs maximum. Use a single-CPU
reference where AP-specific assertions cannot apply. The existing
[profile command](../../tools/xtask/src/console/tenants.rs) covers 4 and
8 in local mode. The full matrix below is proposed work.

| Workload | Vary independently | Record alongside throughput |
| --- | --- | --- |
| CPU | Fixed total work, then fixed work per CPU | Runnable delay, preemptions, migrations, deadline misses, scheduler time |
| IPC | One hot endpoint vs disjoint pairs | Round-trip p50/p95/p99, wait and hold by lock, retries |
| Task churn | Live vs runnable count, cancellation during migration | Spawn to first service, recall and reclaim latency, outstanding pins |
| Memory | Warm reuse vs new pages, low free frames | Allocation and zeroing cost, mapping work, retained charges |
| Disk | Disjoint tenants, queue depth and recovery | Wall-clock service, period edges, physical attempts and completed bytes |
| Mixed | CPU, IPC and disk aggressors beside a stable victim | Per-tenant eligible periods, minimum service, p99 delay and starvation |

Freeze source, features, firmware, memory, host load, seed, topology,
work units and timeout. Label each phase. Schedule warmup and at least
five independent repetitions per comparable cell as a starting protocol.
Alternate baseline and candidate. Retain raw samples and failures. Report
sample counts, spread and insufficient tail resolution. Compare equal
completed work per second and tickets per operation. Measure observer
overhead separately. Reject any conservation, isolation or release-gate
failure regardless of aggregate throughput. Hardware cache, NUMA, SMT,
DMA and guest-exit costs remain physical gates.
