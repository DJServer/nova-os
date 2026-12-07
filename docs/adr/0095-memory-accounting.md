# ADR 0095 — Memory accounting

[ADR 0093](0093-tenant-resource-model.md) charges every frame to exactly one resource domain, and [ADR 0094](0094-resource-domains.md) added the domains. This milestone charges memory to them and reports it. Nothing is bounded here: [ADR 0096](0096-memory-guarantees-and-limits.md) enforces guarantees and limits with these counters.

## What a frame is charged for

The kernel allocates frames at run time for two things, and both are charged:

- **Address spaces.** Every frame a task's address space owns: the root and the other page tables, program text and data, the user stack, the argument page and the heap. The task's domain pays for all of them, from the spawn to the last reclaimed frame.
- **Shared buffers.** A buffer's frames are charged to its creator's domain when it is created, however many tasks a grant maps it into. The charge stays with that domain until the buffer is freed, by destruction or after its creator retires.

Kernel per-task state, such as contexts, kernel stacks, mailboxes, capability slots and the domain tree, lives in fixed tables sized at build time and takes no frames at run time. It is not charged. Bounding how many of those entries a domain may hold is item 5 of the [roadmap](../ROADMAP-TENANT-ISOLATION.md), which will move them to per-domain charges. The ELF templates that every task of a program shares are system memory, and display mappings name the framebuffer, not RAM.

## Ledger

`nova_abi::domains::Ledger` keeps the frames charged to each domain itself. The total of a subtree is the sum over its domains. Uncharging more than a domain holds is a kernel bug and panics.

The kernel keeps the frames of each live task beside its domain membership and moves them in one step:

- **First tasks.** A program's first tasks join the system domain with their address spaces. A restarted service joins it again with its rebuilt address space.
- **Spawn.** A child joins its spawner's domain with every frame of its new address space. A domain spawn then moves the child, with its charge, to the target domain.
- **Heap.** Growing a heap charges the frames the address space gained, and shrinking returns the frames it lost.
- **Buffers.** Creating a buffer charges its pages to the creator's domain, recorded in the buffer. Freeing it uncharges that domain.
- **Retirement.** Reclaiming a task returns its frames, which must be exactly the charge recorded for the task; the kernel asserts it and uncharges the domain.

## Invariants

The kernel checks the counters against the memory itself:

- **Query.** Each memory query recomputes the frames that the subtree's tasks and buffers hold, from their address spaces and the buffer table, and asserts that the ledger matches.
- **Teardown.** After destroying a domain, the removed domains must hold nothing.
- **Program end.** When the last task of a program retires, every domain must hold nothing.

A missed charge, a double charge or a charge to the wrong domain therefore stops the kernel at the next query or retirement.

## Operation

Memory (57) is a task-control operation for the domain supervisor's tasks, like operations 53 to 56. It takes a capability slot with the read right. It returns the frames charged to the domain and its subtree, with the frames charged to the domain itself in the auxiliary value. A slot that is empty, out of range or stale returns not found (2), and a missing right returns denied (1). The domain destroy report adds the frames that the removed domains held.

The domain supervisor may now use the shared-buffer operations, so it can check that a buffer is charged to its domain.

## Test program

`domains.elf` extends the Milestone 094 scenario:

1. The root holds the supervisor's frames, charged to the system domain and none to the root itself.
2. Tenant A holds the frames of its task, all charged to subdomain A1, and destroying A reports the same number.
3. The root holds only the supervisor's frames again after tenants A and B are gone.
4. Tenant C's task grows its heap by three pages, and C's charge grows by three frames. Destroying C reports the larger number.
5. A two-page buffer raises the root's total by two frames, and destroying it returns them.
6. At the end the root holds what it held at the start.

Tenant B's task reads its own domain and finds every frame charged to that domain.

## Consequences

- Usage is exact and cheap to read, and guarantees and limits can be checked at the same charge points.
- The cross-check walks the subtree's tasks and buffers on each query, which is cheap with four task slots. A larger task table will keep it only in test builds.
- The ledger belongs to the running program, like the tree. A persistent ledger arrives with persistent domains.
