# Milestones 132–139 — Tenant isolation stabilization

**Status** Milestones 132–134 have local acceptance evidence: [132](132-resource-accounting.md), [133](133-transactional-manager.md). [134](134-tenant-cleanup.md) covers teardown. [135 Isolation regressions](135-isolation-regressions.md) records local results and limitations. [136 Kernel timing](136-kernel-timing.md) records local results and limitations. [137](137-storage-dispatch.md) and [138](138-manager-scale.md) have local regression evidence. [139](139-release-acceptance.md) records the common candidate and open release blockers. [Audit and reproduction evidence](../audits/2026-12-12-tenant-isolation.md) · [Active release roadmap](../ROADMAP-TENANT-ISOLATION.md)

Each section names the audit IDs it addresses. Start regression coverage with the corresponding fix. Record the failing baseline, fixing commit, tests, serial evidence, exit status and any remaining limitations in each milestone's completion record. Keep the historical audit intact. Record changes to authority, storage formats, accounting or synchronization in an ADR before implementation. The release gates still apply to one candidate revision.

<a id="m132"></a>
## 132 — Resource accounting hardening

**P0-01, P0-02.** Review admission, mutation and recovery for request, sector, block, record, CPU and frame budgets. Check arithmetic before committing state, including tree reserves, ancestor totals and changes to existing guarantees. Define safe handling of invalid reservations already on disk.

**Acceptance**

- Run the audit's overflow cases in both test and release profiles. Reject impossible requests with a defined error. Preserve the previous quota, parent totals, free space and volume generation on refusal.
- Cover zero and unlimited semantics, exact capacity, one above capacity, near-maximum values and sibling updates. Compare randomized operations to a wider-integer model.
- In QEMU, refuse an overcommit while a victim consumes its full reservation. Reopen the volume and verify the same counters. Reject or explicitly recover an inconsistent legacy record without silently losing data.

<a id="m133"></a>
## 133 — Transactional resource manager

Implemented under [ADR 0133](../adr/0133-manager-publication.md). See the [acceptance record](133-transactional-manager.md).

**P0-04, P1-01, P1-02, P1-06.** Build on 132. Define a commit point across live settings, manager state and persistent configuration. Validate all fields before making changes visible. Preserve a complete recoverable generation through the next successful commit. Support the existing tenants.conf and replacement-only recovery states.

**Acceptance**

- Repeat the rejected frame/CPU change. Query actual kernel quotas, compare list output and persisted bytes, then reboot. Every view must retain 48:256. Test failure at each field, including the second capacity unit.
- Reject zero and out-of-range weights on create, set and restore with explicit diagnostics. Verify both valid endpoints using kernel readback. Distinguish queries from updates.
- Inject write errors, full media, short writes and consecutive interruptions at each save boundary, including a second crash after replacement-only recovery. Recover one complete generation. A failed creation must leave no unmanaged workload, capability, namespace or reservation. Reconcile interrupted operations idempotently.

<a id="m134"></a>
## 134 — Tenant teardown and recovery

[Local acceptance](134-tenant-cleanup.md) under [ADR 0134](../adr/0134-tenant-cleanup.md).

**P0-03, P1-05.** Use the recovery protocol from 133. Persist pending cleanup until tasks, grants, handles, frames, owner records and reservations have been reclaimed. Bound cleanup work per step and support the full legal path depth without exhausting the user stack. Preserve owner identity through retries.

**Acceptance**

- Extend test-manager to check the deleted owner's quota, aggregate reservations and free capacity after every boot. Owner 1001 must have zero records, used blocks, guarantee, limits and reserved blocks. Let another tenant claim the released capacity.
- Exercise failed creates, empty and deep trees, paths at the byte limit, interrupted cleanup and repeated create/destroy cycles. Reboot between steps and repeat the same cleanup safely. Check an unrelated workload's progress and data.
- Reconcile historical orphan reservations against live configuration and pending operations. Require explicit operator review for ambiguous ownership. Never infer that an unknown owner's data is disposable.

<a id="m135"></a>
## 135 — Isolation regressions and privacy

**P1-03, P1-04, C1, C5.** Consolidate the preceding regression tests in CI. Specify the guarantee a child retains under parent and sibling contention. Establish a recorded baseline for 137. Keep desktop work confined to the reported privacy defect.

**Acceptance**

- Exercise stale, forged, revoked and missing rights, table exhaustion and recovery. Assert actual counters and persisted records independently of serial wording. Include the release-profile boundary tests in CI.
- Test two active children with 50 requests each under a parent with 100. Repeat for sector budgets and idle siblings. Record admission and per-period delivery separately. Keep any unmet guarantee open through 137.
- After shortening or clearing history, reopen the file and verify that the previous payload is absent from its logical contents. Test direct VFS reads and the dedicated operation from an unauthorized child. Cover a failed save and document the limits of physical erasure.
- Force a transmit-lock timeout with another writer active. Only the owner may release the lock. Verify bounded panic output, normal line integrity and progress with multiple CPUs.

<a id="m136"></a>
## 136 — Kernel performance instrumentation

**C2, C3.** Establish a repeatable baseline before changing synchronization. Measure runtime-lock waits and hold times, scheduler and IPC latency, admission cost, storage service time, polling and orphan cleanup. Bound and account for instrumentation memory. Exclude tenant payloads from diagnostics.

**Acceptance**

- Publish workload definitions, firmware, machine, CPU topology, commit, build flags, sample counts, warm-up and repeated measurements. Include p50, p95, p99, maximum, throughput, per-domain progress and instrumentation overhead.
- Run 1, 4 and 16 vCPU cases under QEMU with idle, CPU-bound and storage-heavy neighbors. Use a host model for 8, 64, 256 and 1,024 domain admission costs. Distinguish emulation from hardware measurements.
- Agree on regression tolerances before 137. Identify the longest critical sections and record evidence for each proposed optimization.

<a id="m137"></a>
## 137 — Storage concurrency and hierarchical I/O

**P1-03, C2, C3, C6.** Use the policy from 135 and measurements from 136. Separate device waits from shared runtime state. Specify operation ownership, cancellation, lock order, bounded queues, backpressure and fair cleanup. Evaluate incremental reservation totals against a reference model. Define how to reserve and settle sector costs before dispatch.

**Acceptance**

- Demonstrate progress of unrelated CPU and IPC workloads during slow I/O, timeouts, large deletes and recovery. Compare against 136 using the same workload. Verify revoked handles and cancelled requests cannot complete against reused objects.
- Under saturation, verify each active sibling's guaranteed delivery and ancestor limits in both units. Cover mixed request sizes, a final request larger than the remaining budget, idle capacity reuse and period rollover. Check aggregate totals against the reference model.
- Document the privileged storage boundary and a staged path to isolated services. Exercise device failure and bounded recovery. Record which faults still require kernel restart and track any remaining driver separation work explicitly.

<a id="m138"></a>
## 138 — Manager scale and maintainability

**C4, C5.** Exercise the complete operator workflow at release scale. Account for tenant records, configuration buffers, capabilities and stack usage. Support configured subdomains and reliable reporting of long settings. Keep refactoring changes reviewable and preserve the published ABI.

**Acceptance**

- Create, configure, reboot, query and destroy 64 running tenants through the manager. Include a subdomain, long valid records and an over-capacity request. Verify full readback, no silent truncation, explicit failure on exhaustion and complete reclamation while a victim remains active.
- Separate scenario orchestration from assertions in xtask. Extract cohesive task scheduling, syscall, paging, accounting and volume responsibilities in small changes. Map ABI contracts separately from storage, desktop and domain implementation helpers. Record deferred splits with rationale.
- Verify behavior before and after each extraction with focused tests, the complete host and guest suites and compatibility checks for existing images, configurations and volumes.

<a id="m139"></a>
## 139 — Reference hardware and release acceptance

**C6 and all open release gates.** Complete item 16 of the release roadmap after the stabilization work. Select one named server within [ADR 0098](../adr/0098-target-server-profile.md). Bring up its NVMe or AHCI controller and record firmware, CPU and NUMA topology, memory, PCI devices and storage configuration.

**Acceptance**

- Run the [full gate matrix](../ROADMAP-TENANT-ISOLATION.md#novaos-020-acceptance-criteria) on one candidate commit. Include the 64-tenant manager scenario, adversarial CPU, memory and disk workloads, recovery and full teardown. Record independent QEMU and physical results.
- Publish the hardware matrix, measurements, reproducibility checks, failed or skipped cases and residual risks. Link every audit ID to its fix and regression evidence or a reviewed disposition. Keep the release blocked while a P0 finding or required gate remains open.
