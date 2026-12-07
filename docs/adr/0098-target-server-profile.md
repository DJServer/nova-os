# ADR 0098 — Target server profile

[ADR 0093](0093-tenant-resource-model.md) makes NovaOS a hosting server operating system, but no document says how large a server it must run. Every limit in the kernel is a constant chosen for QEMU tests. Without a target, nobody can tell whether a structure is a temporary bound or a design flaw. This ADR fixes the server class NovaOS is designed for and the scale each subsystem must reach. It also states the rules that keep later milestones on that path.

## Where the system stands

As of Milestone 097, on `main` at `a4c0f0c`:

| Area | Current bound | Where it comes from |
| --- | --- | --- |
| CPUs | 64 processors in the ACPI topology. Ordinary tasks run only on the BSP. | `acpi::MAX_PROCESSORS`, xAPIC with 8-bit APIC IDs, one PIT-driven scheduler |
| Tasks | 4 task slots per boot-console program, 2 of them children | `TASK_COUNT`, `CHILD_CAPACITY` |
| Domains | 8 table entries, so at most 6 tenants and subdomains | `MAX_DOMAINS`, domain sets in 32-bit masks |
| Shared buffers | 2 per program, 4 pages each | `buffers::CAPACITY`, `buffers::MAX_PAGES` |
| Task memory | 64 ELF pages and 16 heap pages per task | `elf::MAX_LOAD_PAGES`, `user::HEAP_MAX_PAGES` |
| Physical memory | No fixed ceiling: 64-bit frames and 4-level paging. Tests use 128 MiB. | Frame allocator over the firmware memory map |
| Disk | One 16 MiB volume with 64 catalog records and 504 KiB files, a 128-sector cache, and Virtio-blk and ATA only | VFS format version 1, `CACHE_SECTORS` |

Physical memory and the accounting arithmetic already scale. The other bounds are fixed tables and formats, sized for tests.

## Profile

There are two tiers. The design ceiling is what structures, identifiers, formats and the ABI must hold without a redesign. The release target is what 0.2.0 must show working on its reference server. Numbers between the two must work once the hardware is available, with no change to a format or the ABI.

| Resource | Design ceiling | 0.2.0 release target |
| --- | --- | --- |
| Sockets and NUMA | 2 sockets, up to 8 NUMA nodes | 1 socket, NUMA topology discovered and reported |
| Logical CPUs | 256, with hyperthread siblings | 16 to 64 on the reference server. 1, 4 and 16 vCPUs on QEMU |
| Memory | 4 TiB | 64 to 256 GiB on the reference server. Up to 8 GiB on QEMU |
| Block devices | 16 NVMe or SATA devices | 1 to 2 NVMe devices, or AHCI |
| Volume | 64 TiB per volume, at least 2^32 files and directories, files up to the volume size | One data volume that fills its device |
| Tenants | 1024 domains, tenants and subdomains together | 64 tenants, each with running tasks |
| Tasks | 65536 live tasks | 1024 live tasks |
| Network | 25 GbE, deferred until after 0.2.0 | Unchanged |

The reference server of roadmap item 16 must fall inside the release target. If a widely sold server class exceeds a ceiling, the ceiling is revised by a later ADR before code depends on it.

## Design rules

1. **No build-time table bounds a scaled quantity.** Tasks, domains, capabilities, buffers, grants, mailboxes and their kernel state are allocated at run time from frames charged to the domain that causes them. Each table type still has a per-domain entry limit (ADR 0097). Build-time constants remain only for hardware-defined sizes and for test fixtures.
2. **Identifiers have room.** CPU identifiers are 32-bit x2APIC IDs. Domain identifiers keep their generation and use a 32-bit index. Frame numbers, block addresses and byte counters are 64-bit. No identifier is a bit position in a fixed-width mask.
3. **Hot paths do not grow with the machine.** Scheduling, system calls, IPC and charge admission cost at most O(log n) in the number of tasks or domains. Walks up the domain tree are bounded by a maximum depth of 8. Work over every CPU or every domain happens only on configuration changes and teardown, and is accounted to the domain that asked for it.
4. **State is per CPU or has an owner.** The rule "the BSP with interrupts masked" gives way to per-CPU run queues and explicit locks, each with a documented owner as AGENTS.md requires. Shootdowns and revocation reach only the CPUs that may hold the state.
5. **Memory placement is NUMA-aware.** The frame allocator keeps per-node pools. A domain's charge stays one counter, and node affinity is a placement preference until a milestone makes it a guarantee. The kernel direct map uses 1 GiB pages where the hardware allows.
6. **Disk formats are sized for the ceiling from version 2 on.** They use 64-bit block addresses, extents, a catalog indexed by a tree and an owning domain in every record. Quotas and reservations are part of the format, not added to it later.
7. **Every scale claim has a test.** QEMU scenarios exercise each structure past its old fixed bound at a reduced size. The reference server runs the same scenarios at the release target with measurements and its machine configuration, as AGENTS.md requires.

## Roadmap changes

The [Tenant Isolation Preview roadmap](../ROADMAP-TENANT-ISOLATION.md) gains two items and widens two others:

- **Kernel object scale** (new, item 6). It replaces the fixed tables with run-time allocation charged to domains, lifts the domain table to the ceiling and replaces the per-task ELF and heap constants with domain quotas. It comes before CPU work, because CPU guarantees among six tenants prove little.
- **Ordinary tasks on every CPU** (item 7) also covers x2APIC, 256 logical CPUs, per-CPU run queues and NUMA topology.
- **Scalable volume format** (new, item 11). It defines volume format version 2 for the ceiling before tenant namespaces and disk quotas build on a volume format.
- **Reference server** (item 16) is chosen inside the release target.

The 0.2.0 acceptance criteria gain a scale gate.

## Consequences

- Each milestone can be checked against a stated target, and a fixed table is either a test fixture or a recorded gap.
- 0.2.0 grows by two milestones. In exchange, CPU and disk guarantees are built on structures that will not be replaced.
- The design ceiling is larger than what the project can test today. Claims above the release target remain design claims until hardware for them is measured.
- Network scale, multi-machine management and live migration are outside this profile.
