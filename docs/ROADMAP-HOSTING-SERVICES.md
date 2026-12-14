# Proposed NovaOS 0.3.0 — Hosting Services Preview

See [M140–144 local results and remaining work](milestones/140-144-local.md) before scheduling the next release.

Planning proposal after M139. The active release is still
[0.2.0 Tenant Isolation Preview](ROADMAP-TENANT-ISOLATION.md).
Numbers below are proposed work packages. No release date, ABI or
hardware support is implied. Follow the [vision](VISION.md) and
[design principles](DESIGN_PRINCIPLES.md).

**Operator outcome.** On one supported server, deploy two independently
packaged native tenant services, expose each on its assigned TCP port,
limit one under load, restart it, and recover an interrupted update while
the other keeps serving. Boot and recover offline with no AI, mandatory
telemetry or external control plane.

## Finish 0.2.0 first

These tasks address the [review](audits/2026-12-14-release-readiness.md).
Do not move unmet 0.2.0 conditions into a later release to declare success.

| Proposed work | Required outcome and test |
| --- | --- |
| M140 — Accounting evidence | R1/R2. Reconcile CPU accounting at every tested boundary, report coverage and absolute service, reject missing intervals and near-zero progress. Preserve fixed work and both weight directions. |
| M141 — Storage delivery | R3. Run virtual and wall clocks separately. Sweep cold and conflicting cache workloads, mixed sizes, reboot and interruption. Report bytes acknowledged, durable readback, latency and all misses. Resolve the wall-clock failure before admission claims. |
| M142 — Object growth and lifetime | R4. Replace fixed admission ceilings with charged growth and explicit operator budgets. Exercise sparse reuse and exhaustion with 64 tenants and 1,024 workers on 1/4/16 CPUs. Verify progress, reclamation and unchanged neighbor guarantees. |
| M143 — Idle and recovery | R5. Block idle input, verify serial and keyboard wakeups. Document controller ownership, DMA containment and service restart boundaries. Demonstrate bounded recovery with an unrelated workload running. |
| M144 — Candidate acceptance | R6. Build a manifest mapping every test to its artifact. Repeat the public lifecycle on the shipped image. Complete independent accounting, queue and isolation review, the physical server matrix and all existing gates on one revision. |

Start M140 and obtain a reference machine in parallel. M141 and M142
use M140 instrumentation. M143 can start with the console independently.
M144 requires all previous evidence. Select the controller from actual
inventory. If hardware or review is unavailable, keep M144 pending.

## 0.3.0 delivery sequence

The post-0.2 backlog prioritizes network isolation, administration,
installation and native tooling. Deliver a narrow vertical slice of each.

| Work | Depends on | Demonstration required to close |
| --- | --- | --- |
| M145 — Service contracts | M144 | Record ADRs for endpoint ownership, lifetime, quotas, audit retention and compatible ELF/NPKG versions. Build an echo service outside the workspace and run it against a declared compatible image. Reject an incompatible package before activation. |
| M146 — Network resource domains | M145 | Charge traffic, buffers, queues and connections to owners. Enforce per-tenant port assignment, bandwidth and connection budgets. Reconcile totals after close, cancellation and restart. |
| M147 — Inbound TCP and continuity | M146 | Serve two clients on separately assigned endpoints. Saturate one tenant, measure the other's throughput and p95/p99 latency. Restart the affected service, reclaim its resources and verify continued peer progress without a machine reboot. |
| M148 — Operator access and privacy | M147 | Provide opt-in authenticated remote management with separate read, propose and apply authority. Require explicit approval for destructive changes. Demonstrate revocation, bounded local audit retention, scoped visibility and offline console recovery. |
| M149 — Installation and recovery | M145, M148 | Install on a designated disposable disk. Verify signed updates, atomic activation, health checks and compatible rollback. Interrupt each publication stage. Reboot into the previous or confirmed new state with tenant data intact. |
| M150 — Hosting acceptance | M146–149 | Repeat the operator scenario on QEMU and the reference server using the same source revision. Include 64-tenant background load, the full 0.2 suite, independent review and reproducible image comparison. Publish failures and residual risks. |

## Measurement and release decision

Before implementation of each service, record baseline hardware, clock,
workload mix, sample counts, acceptable rate and latency bounds, restart
deadline and measurement uncertainty in an ADR. Derive budgets from
measured capacity and the provider contract. Freeze them before validation.
Capture per-tenant useful bytes, denied work, queue depth, CPU, memory,
storage, idle cost and recovery time. Report worst periods alongside
percentiles and keep emulation and physical results separate.

Block release on unexplained ownership drift, cross-tenant effects,
unrecoverable updates, unapproved changes, missed agreed budgets or missing
required evidence. Publish migration and rollback instructions for 0.2
users. Keep the local console usable throughout.

## Explicit deferrals

Track cache and memory-bandwidth partitioning against measured hardware
support. Document residual shared-resource interference and restrict
support claims until verified. Full desktop work, compatibility runtimes,
distributed execution, general snapshots and AI remain separate research.
The update recovery work is deliberately limited to system activation and
compatible tenant state. It does not promise arbitrary filesystem rollback.
