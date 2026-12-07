# ADR 0093 — Tenant resource model

**Status** Accepted by the project owner on 2026-12-07 as the direction for NovaOS 0.2.0. Each implementation milestone specifies its resource in its own ADR within this model.

## Context

NovaOS is a server operating system. Its purpose is to host the workloads of many hosting clients, called tenants, on one machine. Each tenant gets resources that the provider can control strictly, and tenants are isolated from each other as far as the hardware allows. The provider must be able to sell both guaranteed resources and plain limits.

As of Milestone 092 the system has the isolation mechanisms this needs, but no resource model:

- **What exists.** Every task has its own address space. Frames are owned exactly, scrubbed before reuse and shot down from every CPU before they are freed ([ADR 0004](0004-physical-frame-ownership.md), [ADR 0076](0076-shared-tlb.md)). Authority is conveyed through capabilities and revocable grants ([ADR 0001](0001-kernel-architecture.md), [ADR 0010](0010-capability-mailbox.md), [ADR 0083](0083-revocable-shared-buffers.md)). A faulting task releases everything it holds.
- **What is missing.** No kernel object stands for a tenant, and no resource is charged to anyone. Limits are fixed per-task constants: 64 ELF pages, 16 heap pages and two children per parent. The scheduler takes the next runnable slot in turn and does not measure CPU time. The data volume has global limits only: one catalog of 64 records and shared free blocks.

[VISION.md](../VISION.md) and the [Desktop Preview roadmap](../ROADMAP-DESKTOP-PREVIEW.md) did not state this purpose. This ADR records the model. The [Tenant Isolation Preview roadmap](../ROADMAP-TENANT-ISOLATION.md) replaces the Desktop Preview roadmap for 0.2.0.

## Resource domains

- **Domain.** A resource domain is a kernel object that accounts for resources and enforces their bounds. Every task belongs to exactly one domain for its whole life. Every frame, every kernel object, every nanosecond of CPU time, every byte stored and every I/O request is charged to exactly one domain.
- **Tree.** Domains form a tree. At boot the root domain holds the whole machine. The provider's resource manager creates one domain per tenant under the root. A tenant may divide its domain into child domains for its own services, within what it was given.
- **System domain.** System services, such as the resource manager, storage, network drivers and supervisors, run in a system domain under the root with its own guarantees. Tenants therefore cannot starve the services that serve them.
- **Capability.** A domain is reached only through a domain capability, with rights to read usage, set child parameters, create and destroy child domains, and spawn tasks into the domain. A tenant holds the capability of its own domain and never one of its parent or of another tenant.
- **Teardown.** Destroying a domain cancels every task in it and in its children and revokes their grants. It then reclaims every resource they were charged for and returns their guarantees to the parent. Teardown cannot fail for lack of resources.

## Guarantees, limits and weights

For each resource, a domain has three parameters:

- **Guarantee.** What the domain gets whenever it asks, however loaded the machine is.
- **Limit.** What the domain never exceeds, however idle the machine is.
- **Weight.** Its share of the capacity that guarantees leave unused.

Rules:

1. `0 ≤ guarantee ≤ limit`. A plain limit is guarantee 0, and a dedicated resource is guarantee equal to limit. Guarantee with burst sets a limit above the guarantee.
2. **Guarantees are carved out, never overcommitted.** The guarantees of a domain's children sum to at most its own guarantee, after its own reserve. Admission control rejects any creation or change that would break this, and nothing else can.
3. **Limits may overcommit.** A child's limit is at most its parent's limit. The sum of the children's limits may exceed the parent's, if the provider's policy allows it.
4. **Spare capacity is shared, not wasted.** Capacity not used by guarantees goes to domains below their limits, in proportion to their weights. A domain that uses less than its guarantee lends the rest until it asks for it again. Lent CPU time returns at the next scheduling decision. Lent memory and disk space return only in the forms set out below.
5. **Running out affects only its domain.** A domain that reaches its limit, or that asks for more than its guarantee when no spare capacity is left, gets an error or waits. No other domain loses anything it was guaranteed. The kernel never kills a task of one domain to satisfy another.

## Resources

### CPU time

- **Accounting.** The kernel measures the CPU time of each slice with a calibrated invariant time source, not in timer ticks, and charges it to the task's domain. Kernel work done for a system call is charged to the caller. Interrupt work is charged to the system domain within a bounded budget.
- **Guarantee and limit.** A budget per period on the domain's CPU set, for example 150 ms of CPU time every 100 ms across the set. The scheduler serves guaranteed budgets first, then shares spare time by weight among domains below their limits. A domain that exhausts its limit waits for its next period even if CPUs are idle.
- **Exclusive CPU sets.** The strongest guarantee dedicates whole cores to a domain. No task of another tenant runs on them, and hyperthread siblings of those cores are either in the same set or left idle.
- **Admission.** Guarantees on a CPU set sum to at most its capacity less the system domain's reserve.

The scheduling algorithm is chosen in the CPU milestones' ADR. It must bound the delay to the start of a guaranteed budget, so that a guarantee holds over every period and not just on average.

### Memory

- **What is charged.** Every frame a domain causes to exist: user pages, page tables, kernel stacks and saved contexts, mailboxes, shared buffers and the kernel metadata of its tasks. Per-domain kernel objects come from the domain's charge, not from a shared kernel pool. Kernel object counts, such as tasks, mailboxes, buffers and grants, also have per-domain limits.
- **Guarantee.** Frames reserved for the domain. The allocator keeps free at least the unused part of every guarantee, so an allocation within its guarantee always succeeds.
- **Above the guarantee.** An allocation between guarantee and limit succeeds only from free frames that no guarantee reserves. Otherwise it fails with no memory for that domain alone. The kernel does not reclaim frames from another domain's tasks. Only reclaimable memory, such as caches with their own bound, may shrink to give frames back.
- **Shared memory.** A shared buffer is charged to the domain of its creator for its whole life. A grant gives access, not ownership, and moves no charge. A service that allocates memory for a client must allocate it in the client's domain or charge it to its own.
- **Reuse.** Frames are scrubbed before any domain receives them, as today.

### Disk

- **Namespace.** Each tenant receives a directory capability for its own subtree of the writable volume and no path above it. System files and the package store belong to the system domain.
- **Space.** Every file and directory is owned by the domain that created it and charges its data blocks and catalog record to that domain. The guarantee reserves blocks and records on the volume. The limit is the quota. A write that would exceed either fails with a quota status for that domain only.
- **I/O.** Every block request carries the domain that caused it, including requests a storage service makes for a client. The block layer schedules per-domain queues with guaranteed and limited requests and bytes per second for each device. Cache hits charge no I/O. The cache memory is charged like any other memory.

### Network

Network bandwidth, connection counts and port ownership follow the same model. They come after the 0.2.0 gates.

## Isolation and threat model

- **Tenants are mutually untrusting.** A tenant may run arbitrary native code in its domain, try to exhaust any shared resource and probe any kernel interface.
- **Required properties.**
  - **Confidentiality and integrity.** No tenant reads or changes another tenant's memory, files or kernel state.
  - **Performance isolation.** Every guarantee holds whatever the other tenants do.
  - **Availability.** No tenant can exhaust kernel memory, kernel object tables, the system domain's resources or a shared service on behalf of others.
- **Shared services.** A service that serves several tenants accounts its work to the requesting domain and bounds the state it keeps per client. A failure for one client does not stop it for others.
- **Microarchitectural sharing.** Caches, TLBs, branch predictors and memory bandwidth remain shared unless the tenant has an exclusive CPU set. 0.2.0 offers exclusive cores without shared hyperthreads as the mitigation and documents the remaining side channels. Cache and memory-bandwidth partitioning, for example Intel RDT, and flushes on domain switches are later hardware work.

## Mechanism and policy

The kernel provides the mechanism: domains, accounting, admission checks, enforcement and usage counters. A resource manager in the system domain provides the policy. It holds the root domain's capability, creates tenant domains from the provider's configuration, changes their parameters and reports usage. Tenants manage their own subdomains with their own capability. A domain's usage counters are readable through its capability, so the provider and the tenant see the same numbers.

## Consequences

- The fixed per-task constants become defaults within domain limits. The ABI gains domain operations and quota statuses, each specified with its milestone.
- Until domains land, every task runs in the root domain and behaves as today.
- Existing designs must name who pays. The desktop server of [ADR 0086](0086-client-surfaces.md) creates its clients' surfaces, so under this model they are charged to the server, not to the clients. The desktop is frozen at Milestone 092 and outside the 0.2.0 gates.
- Every resource milestone must show three things under QEMU: an adversarial tenant in one domain, a victim domain that keeps its guarantee, and full reclamation at teardown. CPU guarantees are measured with the guest's own time source. Claims about precision state the machine configuration, because TCG does not keep real time.
