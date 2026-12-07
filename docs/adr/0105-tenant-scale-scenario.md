# ADR 0105 — The 64-tenant scale scenario

Roadmap item 6 ends with a check on QEMU: 64 tenants with running tasks are created, charged and destroyed, and an adversary still cannot take another tenant's guaranteed entries. Milestones 099 to 104 moved every kernel object kind of the item into kernel object memory: domain records, capability tables, buffer records, task records and mailboxes ([ADR 0099](0099-kernel-object-memory.md) to [ADR 0104](0104-tenant-mailboxes.md)). This milestone adds that check. It needs no new kernel object, only a way to run the domain supervisor on a tree that holds the machine's memory.

## A second supervisor scenario

The domain guest's tree holds 48 frames, so that its phases can exhaust memory and the domain table quickly ([ADR 0096](0096-memory-guarantees-and-limits.md)). 64 tenants with tasks need about a thousand frames. The boot console therefore gains `run tenants`, which starts the same supervisor image as `run domains` in a new program mode, `Program::Tenants`:

- The first task starts with the argument vector `domains tenants` on its stack, the process argument layout of [ADR 0034](0034-process-arguments.md), and the supervisor runs its scale scenario instead of its phases.
- The tree holds every frame the allocator can supply. The 48-frame cap stays a fixture of `run domains` alone.
- Everything else is the domain supervisor's: paged task slots, capability tables, buffers and mailboxes, under the same quotas and admission.

`Program::supervises_domains` names both modes, so every kernel check that served the domain supervisor serves both.

## The scenario

The supervisor creates 64 tenant domains below the root. It gives each tenant three guarantees, each equal to its limit except for frames:

- 16 frames, with a limit of 32;
- 1 task;
- 3 mailboxes.

In each tenant it then:

1. creates a request mailbox and a reply mailbox;
2. spawns an echo task with their handles;
3. grants the task receive on the request mailbox and send on the reply mailbox.

All 64 tasks run at once in paged slots 5 to 68. The supervisor sends tenant `i` the value `1000 + i`, and every task answers with its successor. Every tenant must then be charged the same:

- 14 frames: its task's 10, the task's capability table and record, and two mailbox records;
- 1 task, 2 mailboxes and 2 grants.

The root must hold its own frames plus 15 for each tenant, the 15th being the tenant's domain record.

Next, an adversary domain without guarantees spawns a task that creates mailboxes until the kernel refuses. The supervisor's tree offers 512 mailboxes, and the tenants' guarantees reserve 192 of them. The adversary must get exactly 320 and then busy (3), and so must the supervisor when it tries one more for the adversary. Every tenant must still create its guaranteed third mailbox. Teardown destroys the adversary and every tenant. It must cancel 65 tasks, destroy every mailbox and return the root to its starting frames, with no task, domain, mailbox or grant left charged. `cargo xtask test-tenants` runs the scenario twice in one boot, so a second run starts from the state the first one left. `cargo xtask test` runs it after the domain guest.

## Consequences

- Roadmap item 6's QEMU check passes: no fixed table bounds tasks, domains, capabilities, buffers, grants or mailboxes at the scale of 64 tenants. Its entry guarantees hold when the whole mailbox table is contested.
- The per-task ELF and heap constants, which size every address space alike, remain. Replacing them with domain quotas is the last part of item 6. The reference-server run of the scale gate waits for the reference hardware.
- The scenario runs on the 128 MiB guest. Its tree reports 29001 frames, 1021 tasks and 512 mailboxes.
