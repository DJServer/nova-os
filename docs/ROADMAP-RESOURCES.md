# One tenant budget across hosting models

Sequence revised after the architecture review of ab02b67. Only the [0.2.0 gates](ROADMAP-TENANT-ISOLATION.md)
are active. Numbers identify planned work, and closure requires the evidence
below. Hardware and independent review remain required even when local
development proceeds. Each change to ownership needs an ADR, migration
rules, regression tests and review before deployment.

## Isolation and accounting foundations

| Milestone | Deliverable and evidence |
| --- | --- |
| [M165](milestones/165-cpu-contract.md) | Specify CPU admission, service, throttling and tolerated overrun. Exercise exact boundaries and reject inconsistent period evidence from host tests. |
| [M166](milestones/166-reference.md) | Build a deterministic reference scheduler. Replay arrivals, exhaustion, wakeups and delayed ticks against hand-computed schedules and conservation invariants. |
| [M167](adr/0167-exclusive-capacity.md) | Check feasible reservations under overlapping CPU sets, ancestor ceilings and system reserve. Distinguish promised capacity from insufficient runnable parallelism. Reject impossible placement updates atomically. |
| [M168](milestones/168-dispatch.md) | Separate local dispatch from global lifecycle locking. Reproduce the four-CPU relay wake variation, verify recall and teardown, compare M159 wait and hold distributions. |
| [M169](adr/0169-ap-budgets.md) | Lease bounded budgets to CPUs. Reconcile spent, outstanding and returned time across migration, rollover and cancellation. Test simultaneous last-slice claims. |
| [M170](adr/0170-urgency.md) | Compare urgency based on remaining budget, parallelism and time to deadline against guaranteed-first scheduling. Replay M164 outliers, measure starvation and keep the simpler policy if equivalent. |
| [M171](adr/0171-delegation-prototype.md) | Prototype scoped charge delegation over IPC. Two tenants alternate on one worker. Check nesting, reply, revocation, cancellation and crash restore the payer without changing service permissions. |
| [M172](adr/0172-domain-timing.md) | Measure runnable wait, throttling, service deficit, p99 and p99.9 request latency and scheduling cost by domain. Reconcile totals without logging payloads. |
| [M173](adr/0173-periods.md) | Compare 5–10, 10–20, 20–50 and 100 ms periods and bounded burst policies under interactive, server and batch demand. Keep defaults until overhead and tail data justify changes. |
| [M174](milestones/174-linux.md) | Run matched workloads against default Linux, configured cgroups and dedicated CPUs. Publish scripts, configurations, raw samples and unsuccessful runs. Separate emulation from hardware. |
| [M175](adr/0175-ap-probe.md) | Validate SMT sibling placement, NUMA locality and migration cost with synthetic topology then real inventory. Measure cache and bandwidth interference separately. |
| [M176](milestones/176-local.md) | Repeat all original release gates on one candidate including physical 64-tenant tests, object growth, driver containment, restart, disk recovery, review and a 24-hour soak. Record every unresolved gate. |

M171 is preparatory. Production service integration belongs to 0.3.
M173–175 research cannot waive existing gates. For M174 vary clients
(1, 16, 128 where supported), 1024 tasks, CPU, IPC, mixed disk pressure,
short requests and changing demand. Compare equal work on identical
hardware with warmup, repetitions and uncertainty. Exploratory targets
include at least 99.99% served eligible periods, under 3% scheduler cost,
98% busy capacity under saturation, at most 5% throughput loss and 20%
lower competing-load p99 against tuned Linux. Report every missed period.
These hypotheses cannot replace per-period acceptance, exact ledger
reconciliation or isolation. No comparative results exist yet.

## Architecture review before M177

**M177 resumed after D16–D18.** The [source audit](audit/ARCHITECTURE-AUDIT.md)
and AR1–AR3 development evidence are recorded. Preserve the baseline.
The local D16–D18 corrections and residual scope are recorded in the
[M177 log](milestones/177-local.md#resume-after-d16-through-d18).

| Step | Deliverable | Exit condition |
| --- | --- | --- |
| [AR1 Ownership review](architecture/HANDOFF.md) — design recorded | Trace local, fallback, error, policy and teardown paths against the [owner map](architecture/OWNERSHIP.md) and [wait graph](architecture/LOCKING.md). | Record a reviewed handoff design with generation, commit, rollback, lifetime and bounded progress for D01–D05. Identify each existing exception and independent escape path. |
| [AR2 Concurrency validation](architecture/INTERLEAVINGS.md) — bounded models passed | Implement deterministic small models for [I1–I6](architecture/INVARIANTS.md). Prioritize recall with a reserved ticket, simultaneous last-slice claims and close during wait. | Replay both event orders, show each oracle catches a deliberately invalid transition, archive minimized traces and map transitions to kernel probes. |
| [AR3 Baseline and automation](measurements/ar3/README.md) — recorded with failures | Add bounded automated checks for the [scale matrix](audit/SCALABILITY-AUDIT.md), with phase markers, attempted and missed decisions, waits by cause and reproducible inputs. | Publish a 1/2/4/8 baseline where applicable, label AP-only cases, preserve failures and verify CI rejects a missing sample or invalid conservation result. No unlabelled aggregation across images. |

AR3 establishes a baseline even when existing performance gates fail.
It does not authorize loosening any threshold. Record the resumption
decision and outstanding findings in the milestone log. Keep the
[register](audit/TECHNICAL-DEBT.md) current through M184.

## Runtime lock removal for 0.2.0

M177–M184 supersede the provisional numbering of the post-isolation
work below, now M185–M201 in the original order. All eight gates are open.
Keep the M176 release criteria. Limit local runs to at most eight vCPUs.

| Stage | Required evidence before advancing |
| --- | --- |
| M177 CPU-local dispatch (D01, D16, D18) | BSP and AP queues own runnable contexts. Switch competing tasks on timer and yield with zero runtime attempts. Choose further slices by [hold time and equal work](adr/0177-lock-holder-work.md), not by acquisition counts alone. Check single execution ownership and root pins. |
| M178 CPU accounting (D03, D09, D16, D17) | Charge hierarchical leases and renew periods independently of task selection. Race exhaustion, rollover and cancellation and reconcile every ancestor. |
| M179 Remote wake and migration (D02, D04) | Transfer a generation-tagged execution claim exactly once. Race idle entry, steal, affinity changes and recall. Check lost wakes and duplicate starts. |
| M180 IPC (D07, D19), [started](milestones/180-local.md) | Synchronize endpoints independently. Race send, receive, close and revocation under pressure. Preserve capability checks and payer identity. |
| M181 Lifecycle (D02, D05, D06, D08) | Separate task and domain registries. Grow object and grant storage beyond the old layout limits with failure rollback. Race exit, join, fault, restart and slot reuse. Reject stale references and drain execution pins. |
| M182 Reclamation (D05, D06, D09) | Bound deferred cleanup of frames, buffers and I/O. Retain charges until release. Test backlog saturation and failed teardown while a victim progresses. |
| M183 Remove Runtime Lock (D01–D09) | Remove the global guard and accessors including administrative paths. Review lock ordering, interrupt safety and absence of equivalent global serialization. |
| M184 Regression (D10, D13–D15) | Repeat 1/2/4/8 CPU isolation, wake, IPC, churn and disk pressure on one candidate. Compare matched AR3 distributions with instrumentation off and on. Retain M176 comparisons only for identical workloads. Publish failures, accounting checks and outstanding hardware gates. |

## Proposed releases after tenant isolation

This revision removes duplicate future identifiers by shifting the
0.6–1.0 proposals from M185–M193 to M193–M201. M185–M192 retain the
0.3–0.5 scope. D11 spans those integrations. D12 requires a compatibility
and rollback matrix before any stable ABI commitment.

| Release | Milestones and acceptance |
| --- | --- |
| 0.3 Shared hosting services | M185 authenticates bindings and atomically enforces database, connection and site quotas under concurrent creation. M186 carries charges through pools, parallel workers, queued disk and network work and delayed frees. M187 reconciles private, shared and maintenance costs across two tenants and a service restart. Complete [hosting requirements H145–H150](ROADMAP-HOSTING-SERVICES.md) including network, installation and recovery. |
| 0.4 Native environments | M188 isolates namespaces, storage, IPC and package lifecycle. M189 compares per-tenant instances with pooled services under a common parent cap. Test actual PostgreSQL and Nginx adapters when runtimes exist. Record native compatibility separately from protocol tests. |
| 0.5 Virtual machines | M190 defines HAL and capability boundaries for Intel VT-x/EPT and AMD-V/NPT. M191 tests vCPU scheduling, guest memory isolation, interrupts, VM exits and teardown. M192 boots a named UEFI guest with virtual console, VirtIO storage and network beside a native victim. Qualify each vendor separately. |
| 0.6 MicroVMs | M193 reduces the device set and boot path. M194 compares startup, resident memory, density and crash recovery with full VMs. Require verified IOMMU isolation before direct device assignment. |
| 0.7 Cloud management | M195 supplies scoped operator APIs, audit and tenant metrics. M196 resizes mixed shared, native and guest workloads under one cap with rollback on failure. |
| 0.8 Storage | M197 coordinates service and guest snapshots. M198 verifies backup restoration, interrupted writes and quota reconciliation across recovery. |
| 0.9 Reliability | M199 runs prolonged contention and fault recovery on supported hardware. M200 requires independent review and retests findings. |
| 1.0 Production | M201 publishes the supported matrix, upgrade and rollback procedures, evidence and known limitations for the exact release image. Require explicit release approval. |
