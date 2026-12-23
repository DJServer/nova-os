# Technical debt and release obligations

Baseline ab02b67 with AR3 observations D16–D19. Items are open unless marked locally verified. P0 blocks the corresponding
isolation or release claim. P1 requires evidence before enabling the
affected scope. Owners are responsible subsystems. A source observation
establishes the dependency, not its cost. A risk is an unproven failure
mode. Record the commit, test, configuration, counterexample or result
and remaining limits before closing a row.

| ID | Priority and evidence | Owner and problem | Exit evidence and milestone |
| --- | --- | --- | --- |
| D01 | P0 measured at [138c922](../measurements/177-tickets.txt) | Scheduler. [Remote AP placement](../adr/0177-local-dispatch.md#separate-ap-dispatch-from-remote-stealing) permits independent resident switches. [Home wake](../adr/0177-local-dispatch.md#publish-a-parked-receiver-to-its-active-home-ap) skips shared placement for an eligible parked receiver. [Committed arrivals](../adr/0177-execution-ownership.md) can join active APs beyond the ranking window. [Preempted service](../adr/0177-preempted-ready.md) now competes across local backlogs. Shared fallback, refill and withdrawal of BSP queues still couple execution. | M177 trace all dispatch outcomes under continuous contention. Zero runtime attempts on ordinary competitive timer and yield decisions, with independent progress on BSP and AP. |
| D02 | P0 source and unresolved stall | AP loans. Recall depends on peer progress and reserved ticket settlement on the recalling task’s AP stack. Cancellation stall cause unknown. A separate [stack regression](../milestones/177-local.md#bsp-fifo) exceeded AP capacity. Whole-path stack bounds remain unverified. | M179/M181 replay delayed peer, pending ticket, exit and cancellation. Bound detection and retain pins safely on timeout. Check stacks and no stranded tickets. |
| D03 | P0 source and historical misses | Accounting. Gate closure and account scan couple CPUs, with outstanding leases across periods. | M178 reconcile all ancestors on simultaneous exhaustion, migration and rollover. Preserve coverage edges and existing period ceilings. |
| D04 | P0 observation | Wake path. Unconfirmed halts remain after recovery. Mixed wake ratio can miss while the required gate passes. | M179 trace idle epochs, enqueue and IRQ delivery, explain unmatched events and demonstrate bounded progress with and without loans. |
| D05 | P0 dependency and risk | Memory. Shared frame window and persistent slot metadata depend on quiescence before reuse. | M181/M182 exercise stale translations, forced reuse, failed mapping, delayed remote departure and exact charge return. |
| D06 | P0 source | Objects. Boot geometry clamps population. Sparse grants depend on the task ceiling. | M181/M182 grow each class past the old bound under quota, fail partial growth cleanly and reconcile memory. |
| D07 | P0 source | IPC. [Queued receive](../adr/0177-mailbox-receivers.md) avoids idle retry traffic for cooperating receivers. [Endpoints](../adr/0180-ipc-endpoints.md) replace the shared TABLE, and a sole worker waits without RUNTIME. [Equal work](../measurements/180-ipc-endpoints.txt) now gains from CPUs, with a loss on 2 vCPUs. Waiter groups, reserved payers, BSP tasks and teardown still couple endpoints to scheduling. | M180 independent endpoints progress during contention. Race send, wait, close and revocation. No duplicate delivery. |
| D08 | P0 migration risk | Lifecycle. Multi-stage destruction and slot snapshots depend on current restrictions on reuse. | M181 generation-aware teardown, one terminal result, no stale completion after immediate reuse. |
| D09 | P0 historical miss and source | Storage. Synchronous device path and shared accounting period. Historical disk period overrun. | M178/M182 repeat delivery and recovery with a competing tenant. Reconcile physical work and quota, including interrupted operations. |
| D10 | P0 qualification gap | Drivers. Privileged device and network paths lack evidence of independent restart and DMA containment. | M176/M184 preserve hardware and fault gates. Demonstrate reset, quiescence, reconnect, retained charges and victim progress. |
| D11 | P1 prototype | Services and VM. Host delegation model cannot establish live shared-service or guest accounting. | M185–M192 prove authenticated payer binding, asynchronous completion, guest and host conservation and enforceable fallback budgets. |
| D12 | P1 contract gap | Boot and ABI. Compatibility and recovery across revisions need a supported matrix. | Before ABI freeze, test previous clients, incompatible handoffs, old volumes and interrupted upgrade with rollback on the exact artifacts. |
| D13 | P0 evidence gap | Test tooling. Phase totals, observer effects and different probe images limit comparisons. CI lacks a dedicated profile-lock invocation. | Review gate and M184. Phase-specific measurements, bounded automated regression, reproducible candidate and published failures. |
| D14 | P1 hypothesis | Platform. Packed clock and account rows may cause cache-line contention. Inventory cannot qualify NUMA locality. | M175/M184 matched native local/remote runs and counters before changing alignment or claiming topology benefit. |
| D15 | P0 evidence gap | Release. No complete reference-server acceptance, independent review and 24-hour soak on one candidate in reviewed evidence. | M176/M184 preserve exact image provenance, physical matrix, independent findings and soak logs. |
| D16 | [Locally verified](../measurements/177-d16.txt) | Execution clocks. On 1 and 2 vCPUs the BSP can be charged more time than elapsed despite balanced retired and domain totals. | M177/M178 establish one charge boundary per switch, trace overlapping intervals, enforce per-CPU elapsed bounds and replay AR3. |
| D17 | [Locally verified](../adr/0177-observer-supply.md) | Probe capacity. A two-vCPU observer occupied the sole AP while the supervisor requested 140 ms per 100 ms. | M178 reconcile advertised capacity with actual available execution CPUs under observation. Keep the unobserved control and require rejection of infeasible admission. |
| D18 | [Locally verified](../measurements/177-d18.txt) | Sustained CPU demand. Freeing the only AP did not restore 140 ms of service per 100 ms. Minimum 93,665–95,519 us across three boots. | M177/M178 trace BSP supervisor polling, task placement, budget and migration. Require service in every eligible period under the unchanged AR3 workload. |
| D19 | P1 measured signal | Storage competition. Median IPC p99 exceeded 16 ms on both 4 and 8 CPUs. Cause unassigned. | M180/M182 correlate device polling, AP restarts, BSP queue delay and endpoint contention using equal work. |

Use [the concurrency review](CONCURRENCY-AUDIT.md) for D01–D08 and
[the scale review](SCALABILITY-AUDIT.md) for D06, D13 and D14.
[Architecture boundaries](ARCHITECTURE-AUDIT.md) cover D09–D12 and D15.
The [release criteria](../ROADMAP-TENANT-ISOLATION.md#novaos-020-acceptance-criteria)
remain authoritative. Documentation alone closes none of these items.
