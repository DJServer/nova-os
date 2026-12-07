# NovaOS 0.2.0 — Tenant Isolation Preview roadmap

Planning baseline as of 2026-12-07: `main` at Milestone 092, revised at Milestone 098 by [ADR 0098](adr/0098-target-server-profile.md). This roadmap replaces the [Desktop Preview roadmap](ROADMAP-DESKTOP-PREVIEW.md) for 0.2.0. That document remains the record of Milestones 067 to 092. The [milestone record](ROADMAP.md) tracks all completed work.

## Purpose

NovaOS is a server operating system for hosting. Each hosting client, a tenant, runs in its own resource domain. The provider controls the tenant's CPU time, memory, disk space and disk I/O with guarantees, limits or both, and tenants are isolated from each other as far as the hardware allows. [ADR 0093](adr/0093-tenant-resource-model.md) defines the model. 0.2.0 delivers that model on QEMU and on one reference server. [ADR 0098](adr/0098-target-server-profile.md) sets the server class: structures are designed for 256 logical CPUs, 4 TiB of memory, 64 TiB volumes and 1024 domains, and 0.2.0 must show 64 tenants on a reference server with 16 to 64 CPUs and 64 to 256 GiB.

## Starting point

- **Isolation mechanisms.** Separate address spaces, exact frame ownership with scrubbing, cross-CPU TLB shootdown, task residency and execution ownership, clean FPU state per task, capability-checked IPC and revocable shared buffers. [Architecture](ARCHITECTURE.md)
- **Execution.** The BSP schedules ordinary tasks in turn from a PIT tick. Application processors start, take timer interrupts and run startup probes from a shared queue, but they do not yet run ordinary tasks.
- **Storage.** A writable hierarchical volume with GPT discovery, Virtio-blk and ATA, a fixed-budget block cache, and a recoverable package registry.
- **Resource control.** None at the baseline. No kernel object stood for a tenant; Milestone 094 adds resource domains, Milestone 095 charges memory to them, Milestone 096 enforces memory guarantees and limits, and Milestone 097 bounds kernel table entries per domain. Per-task limits are fixed constants, CPU time is not measured, and disk limits are global.
- **Desktop.** A user-space display server with client applications, frozen at Milestone 092 and outside the 0.2.0 gates.

## Delivery order

Milestone numbers are assigned when each milestone's acceptance test is agreed. Each resource milestone has its own ADR within ADR 0093. It ends with a QEMU scenario that pits an adversarial domain against a victim domain and checks full reclamation at teardown.

1. **Milestone 093 — Tenant resource model.** Record the purpose, the domain tree, guarantees, limits and weights, the resource semantics and the threat model in ADR 0093. Replace the 0.2.0 roadmap. See the [acceptance record](milestones/093-tenant-resource-model.md).
2. **Milestone 094 — Resource domains.** Add the domain tree with a permanent root and system domain, per-task domain capabilities with rights, membership of every task and spawning into a domain. Teardown cancels every task below the destroyed domain and reclaims its frames and grants. See the [acceptance record](milestones/094-resource-domains.md).
3. **Milestone 095 — Memory accounting.** Charge every frame allocated at run time, address spaces with their page tables and shared buffers, to the domain that caused it. Report usage through the capability, check the counters against the frames held and verify that they return to zero at teardown. Kernel per-task state lives in fixed tables; item 5 bounds it per domain and item 6 moves it to per-domain charges. See the [acceptance record](milestones/095-memory-accounting.md).
4. **Milestone 096 — Memory guarantees and limits.** Reserve guaranteed frames, refuse allocations above the limit, and lend only unreserved frames above the guarantee. Admission control must reject guarantees the machine cannot back. Verify that a tenant that exhausts memory fails alone, while the victim allocates its whole guarantee. See the [acceptance record](milestones/096-memory-guarantees-and-limits.md).
5. **Milestone 097 — Kernel object limits.** Bound tasks, mailboxes, buffers and grants per domain, and allocate per-domain kernel objects from the domain's charge. Verify that a tenant that spawns and allocates without end cannot deny another tenant a task or a mailbox. Kernel objects are entries of fixed tables, so each table is charged in entries with the guarantees and limits of memory. Mailboxes sit in task slots and are bounded with them. See the [acceptance record](milestones/097-kernel-object-limits.md).
6. **Kernel object scale.** Allocate tasks, domains, capabilities, buffers, grants and mailboxes at run time from frames charged to their domain, within the per-domain entry limits of Milestone 097. Raise the domain table to the ceiling of [ADR 0098](adr/0098-target-server-profile.md), replace 32-bit domain sets, and replace the per-task ELF and heap constants with domain quotas. Verify on QEMU that 64 tenants with running tasks are created, charged and destroyed, and that an adversary still cannot take another tenant's guaranteed entries. Milestone 099 moved domain records to kernel object memory and raised the tree to 1024 domains ([ADR 0099](adr/0099-kernel-object-memory.md)); Milestone 100 moved capability tables there with 256 slots each ([ADR 0100](adr/0100-capability-tables.md)); Milestone 101 moved buffer records there with their grants, up to 512 buffers ([ADR 0101](adr/0101-buffer-records.md)); Milestone 102 removed the 416-frame bound on returned frames, which tearing down many tenants would pass ([ADR 0102](adr/0102-frame-recycling.md)); Milestone 103 moved the domain supervisor's task records there, up to 1021 tasks ([ADR 0103](adr/0103-task-records.md)); Milestone 104 added tenant mailboxes there with a Mailboxes quota ([ADR 0104](adr/0104-tenant-mailboxes.md)); Milestone 105 ran 64 tenants with running tasks and mailboxes on QEMU, charged, contested and destroyed ([ADR 0105](adr/0105-tenant-scale-scenario.md)); Milestone 106 replaced the per-task heap constant with the domain's frame quota and a 1 GiB heap region ([ADR 0106](adr/0106-heap-quotas.md)); Milestone 107 replaced the per-task ELF budget, so that only the file size bounds image pages and the domain's frame quota bounds zero-filled tails ([ADR 0107](adr/0107-image-quotas.md)). The item is complete on QEMU; its reference-server run waits for item 16.
7. **Ordinary tasks on every CPU.** Move ordinary tasks onto per-CPU run queues, with system calls, IPC and revocation served on the CPU that runs them. Use x2APIC and support up to 256 logical CPUs, and discover and report the NUMA topology. CPU guarantees on SMP depend on this.
8. **CPU time accounting.** Measure each slice with a calibrated invariant time source and charge task and domain usage, kernel work included. Verify the counters against a known busy loop.
9. **CPU guarantees and limits.** Schedule guaranteed budgets per period first, share spare time by weight and throttle domains at their limits. Verify on 1, 4 and 16 vCPUs that a victim keeps its guarantee within a stated tolerance while another tenant spins on every CPU. A limited tenant must stay under its limit on an idle machine.
10. **Exclusive CPU sets.** Dedicate cores to a domain, with hyperthread siblings kept out of other tenants. Verify that no other tenant's task runs on them.
11. **Scalable volume format.** Define volume format version 2 for the ceiling of ADR 0098: 64-bit block addresses, extents, a catalog indexed by a tree, and an owning domain and room for quotas in every record. Migrate version 1 volumes. Verify a volume that fills its device with many files, and recovery after interrupted writes.
12. **Tenant filesystem namespaces.** Give each tenant a directory capability for its own subtree and no path above it. Record the owning domain of every file and directory. Verify that every operation outside the subtree is refused.
13. **Disk space guarantees and quotas.** Charge blocks and catalog records to their owning domain, reserve guaranteed space and refuse writes past the quota. Verify that a tenant that fills its quota leaves the victim's reserved space writable.
14. **Disk I/O guarantees and limits.** Tag block requests with their domain, also through storage services, and schedule per-domain queues with guaranteed and limited request rates and bandwidth. Verify the victim's I/O rate while another tenant saturates the device.
15. **Resource manager and tenant lifecycle.** Run a resource manager in the system domain that creates, changes and destroys tenants from a persistent configuration. It starts each tenant's workload from the package store and reports usage. Verify a full lifecycle across reboot.
16. **Reference server.** Boot on one named server inside the release target of ADR 0098, and record its firmware, CPUs, topology, memory and PCI devices. Bring up its storage controller, NVMe or AHCI. Repeat the CPU, memory, disk and scale scenarios on that hardware with measurements.

Work that can proceed in parallel without blocking this order: SMP correctness (item 7), the volume format (item 11), storage drivers for the reference server (item 16), and fixtures for adversarial tenants.

## After 0.2.0

- **Network isolation.** Per-tenant bandwidth, connection counts, port ownership and inbound TCP.
- **Remote administration.** Managing the resource manager and tenants without a local console.
- **Installation and updates.** Install to a server disk and apply signed system updates with recovery.
- **Native SDK.** Build and package tenant applications out of tree against the published ABI.
- **Microarchitectural partitioning.** Cache and memory-bandwidth partitioning and flushes on domain switches.
- **Desktop.** Resume the frozen desktop track only if a hosting use needs it.

## NovaOS 0.2.0 acceptance criteria

Complete each gate on the same release candidate commit. Attach the results, logs and the machine configuration to its acceptance record.

| Gate | Required evidence |
| --- | --- |
| Domains | Create two tenant domains and a subdomain from the resource manager's configuration. Run workloads in each and destroy one tenant. Every task, grant, frame, file handle and reservation it held must be reclaimed, while the other tenant keeps running. |
| Memory | A tenant that allocates without end, through user pages, page tables and kernel objects, fails at its limit while the victim allocates its full guarantee. Admission control rejects an unbackable guarantee. Usage counters match the frames held and return to zero at teardown. |
| CPU | On 1, 4 and 16 vCPUs, and on the reference server, a victim keeps its guaranteed budget in every measured period within a stated tolerance while another tenant spins on every CPU. A limited tenant stays under its limit on an idle machine, spare time follows weights, and an exclusive CPU set runs no other tenant. |
| Disk | A tenant cannot reach files outside its subtree. A tenant that fills its quota or saturates the device leaves the victim's reserved space writable and its guaranteed I/O rate met. Space counters match the volume after reboot. |
| Isolation and security | Adversarial tests probe every domain and quota operation with stale, forged and ungranted capabilities, and exhaust each kernel table and service queue. The threat model, a review of kernel accounting paths and the documented side channels are recorded, with release-blocking findings closed. |
| Scale | No fixed table bounds tasks, domains, buffers, grants or mailboxes; 64 tenants with running tasks are created, charged and destroyed on QEMU and on the reference server. The data volume fills its device, and the CPU gate passes with every logical CPU of the reference server in use. |
| Reference server | The release image boots on the documented server. The CPU, memory and disk gates pass there with measurements, and its hardware matrix is published. |
