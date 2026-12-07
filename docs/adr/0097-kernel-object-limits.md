# ADR 0097 — Kernel object limits

[ADR 0093](0093-tenant-resource-model.md) charges every kernel object to one domain and bounds kernel object counts per domain. Domains already have guarantees and limits for frames ([ADR 0096](0096-memory-guarantees-and-limits.md)). This milestone applies the same rules to the kernel tables that tenants can fill.

## Kernel objects take table entries, not frames

Every kernel object in NovaOS is an entry of a fixed table, sized when the kernel is built, so it allocates no frame at run time:

- **Task slots.** Each slot holds a task's saved context and kernel state. A program has four slots. Its first tasks hold some of them, and a program that manages children has two child slots.
- **Domain table.** It has eight entries, two of them the permanent root and system domain.
- **Shared buffers.** There are two buffer entries per program.
- **Buffer grants.** Each buffer has one grant entry per task slot.
- **Mailboxes.** Service mailboxes are fixed per service pair and belong to the system domain. A child channel's two mailboxes sit in that child's slot, and only the init program grants them. A tenant therefore holds mailboxes only through its task slots, and bounding tasks bounds them.

A domain is charged for an object as one entry of its table, not as frames. When a later milestone allocates kernel objects dynamically, their frames are charged as frames as well.

## Resources

`nova_abi::domains::Resource` names five resources. Each has its own ledger and its own `Quotas`:

| Resource | Value | Charged to | Capacity |
| --- | --- | --- | --- |
| Frames | 0 | As in ADR 0095 | As in ADR 0096 |
| Tasks | 1 | The task's domain | The program's first-task slots and child slots |
| Domains | 2 | The new domain's parent | Six: the table less the root and the system domain |
| Buffers | 3 | The creator's domain | Two, in programs that share buffers |
| Grants | 4 | The grantee's domain | Two buffers times two child slots, in programs that share buffers |

The system domain is guaranteed its first tasks' slots, and nothing else. As for frames, a new domain has no guarantee and its parent's limit for every resource. Each resource's capacity is the number of entries its table can actually hold for the tree. A guarantee is then always an entry that no other domain can take, so a guaranteed domain never meets a full table.

## Charges and admission

The rules of ADR 0096 apply unchanged to every resource: guarantees are carved from the parent's, limits hold at every level, and unused guarantees reserve entries at any depth. The charge points are these:

- **Spawn.** A child's domain must admit one task slot, then the frames of its address space. If it cannot, the address space is returned as before. Retirement returns both.
- **Domain create.** The parent must admit one domain entry before the table is touched. Destroy returns the entry of every removed domain to that domain's parent.
- **Buffer create.** The creator's domain must admit one buffer, then its pages.
- **Buffer grant.** The grantee's domain must admit one grant. Revocation, destruction of the buffer and the grantee's retirement return it. The grant records its domain, so the return goes to the domain that was charged.

A refused request takes nothing. A request over the limit of its domain, or of a domain above it, fails with over limit (39). A table entry that is free only inside other domains' unused guarantees fails with busy (3), the same answer as a full table. Memory keeps no memory (4).

The root's limit is the capacity, and so is the default limit of the system domain and of every new domain. Such a limit bounds nothing that the reservation check does not, so since this milestone admission checks only limits below the capacity. A full table therefore answers busy, as it did before quotas, rather than over limit for a domain that was never limited. This also corrects the frames case of ADR 0096, which no earlier scenario reached.

The kernel asserts after every charge that the units in use and the reserved units of that resource fit its capacity. At every usage query, the ledger must match a count of the objects themselves: live tasks by domain, domains in the subtree, buffers by charged domain and grants by charged domain. After a destroy, the removed domains must hold nothing of any resource. At program end, nothing may stay charged except domains the program did not destroy, each charged once to its parent.

## Operations

Operations 57, 58 and 59 take the resource in bits 15–8 of RDI and the capability slot in bits 7–0. Resource 0 is frames, so earlier callers are unchanged. An unknown resource returns bad argument (12).

- **Usage (57).** Returns the units charged to the subtree, with the units charged to the domain itself in the auxiliary value.
- **Configure (58).** Sets the guarantee and limit of the named resource, with the refusals of ADR 0096.
- **Quotas (59).** Returns the guarantee and limit of the named resource.

The kernel's reports name the resource: `Domain configure: id=2 tasks guarantee=1 limit=1`. A refusal is reported as `Domain configure refused: tasks guarantee=2 limit=3 status=40`.

## Test program

`domains.elf` adds a phase after the memory phase of Milestone 096:

1. The root's task and domain quotas are the tables, 3 tasks and 6 domains, with the supervisor's task charged and no domain.
2. The victim is guaranteed and limited to 1 task and 2 domains, and limited to no grants. The kernel refuses an adversary guarantee of 2 tasks.
3. The adversary's `breeder` task creates subdomains until refused. It stops with busy after 2, while it still holds a free capability slot and the table has two free entries.
4. One adversary task starts. A second is refused with busy, although a child slot is free, and the refusal keeps no slot.
5. A one-page buffer, charged to the system domain, is granted to the adversary's task and charged to the adversary.
6. The victim's `claimant` task creates its 2 guaranteed subdomains, filling the table. A third is refused with over limit. A second victim task starts in the victim's guaranteed slot. Granting it the buffer is refused with over limit.
7. Destroying the adversary cancels its task, releases its grant and removes 3 domains. Destroying the victim does the same, without a grant. The root then holds only the supervisor's task again, with no domain, buffer or grant.

## Consequences

- A tenant that creates domains without end cannot deny another tenant a guaranteed domain entry, and spawns into one tenant cannot take another's guaranteed task slot.
- The tables stay tiny: three tasks, six domains and two buffers per program. Guarantees can be exercised, but no workload of real size fits yet. [ADR 0098](0098-target-server-profile.md) moves the tables to run-time allocation in the next roadmap item, and [ADR 0099](0099-kernel-object-memory.md) starts with domain records.
- Tenant tasks still cannot spawn, so only the supervisor fills task slots on a tenant's behalf. The limits apply the same way when tenants gain that right.
- Mailboxes have no separate counter while each is tied to a task slot. A mailbox a tenant could create on its own would need one.
