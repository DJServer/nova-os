# ADR 0104 — Tenant mailboxes

Until now every mailbox was fixed. Service mailboxes belong to the four service pairs and the system domain, and a child channel's two mailboxes sit in an init child's slot ([ADR 0097](0097-kernel-object-limits.md)). A tenant could hold a mailbox only through a task slot and could not create one. Roadmap item 6 lists mailboxes among the kernel objects that must be allocated at run time from frames charged to their domain, within a per-domain entry limit. Rule 1 of [ADR 0098](0098-target-server-profile.md) allows no build-time table to bound them. This milestone adds mailboxes that the domain supervisor's tasks create in a tenant's domain, kept in kernel object memory beside domain records, task records, capability tables and buffer records. The fixed service mailboxes stay as they are.

## Objects and charges

A mailbox record holds:

- its handle;
- its creator's task slot;
- the domain it is charged to;
- one pending value;
- a list of at most 16 grants (`mailboxes::GRANTS`), each with the grantee's slot, task ID, rights and the domain charged for it.

Each record has its own page of kernel object memory, mapped at creation and returned scrubbed when the mailbox goes. The region gains pages 3584 to 4095, one per mailbox entry (`objects::mailbox_page`), and grows to 4096 pages, eight leaf tables. The program holds at most 512 mailboxes (`objects::MAX_MAILBOXES`).

A new resource, Mailboxes (5), joins the domain quotas. Creating a mailbox admits one Mailboxes entry and then one frame for the record against the domain it is created in. The kernel charges both when the record is in place. A grant charges one unit of Grants to the grantee's domain, as a buffer grant does. Guarantees and limits apply as for every other resource ([ADR 0096](0096-memory-guarantees-and-limits.md), ADR 0097):

- passing the limit of the domain, or of a domain above it, returns over limit (39);
- needing an entry that another domain's unused guarantee reserves returns busy (3).

The supervisor's tree offers 512 mailboxes, and its Grants capacity grows by 16 for each of them. Other programs have no mailbox capacity.

## Operations

The operations are open to the domain supervisor's tasks only. Other callers are denied (1).

- **Create (61)** takes a domain capability slot that carries the create right. It returns a handle. Handles count up from 1 and are never reused, so a handle of a destroyed mailbox stays unknown, not found (2).
- **Grant (62)** takes a handle, a live child's task ID and the rights: send (1), receive (2) or both (3). Only the creator grants. A second grant to the same task, or a full grant list, returns busy (3).
- **Send (63)** takes a handle and a value and needs the send right. A mailbox that already holds a value returns busy (3).
- **Receive (64)** takes a handle and needs the receive right. It returns the pending value, or empty (41) when there is none.
- **Destroy (65)** takes a handle. Only the creator destroys, and destroying revokes every grant.

The creator holds both rights. Send and receive do not block: a task that waits for a value yields between receives. Blocking receive and queues of more than one value are left for later.

## Lifetime

A mailbox goes:

- when its creator destroys it or retires;
- when the domain it is charged to is destroyed, after that domain's tasks are cancelled and before the removed domains' records are freed, so that no charge outlives its domain.

A grantee that retires loses its grants, and the charges of those grants return to its domain. All of this runs under the bootstrap root, which the scrub of a record page needs. The kernel's checks that charges match the objects held, at every query and teardown, now count mailbox records as frames, mailboxes as Mailboxes and mailbox grants as Grants.

## Verification

The domain guest creates two mailboxes in a tenant limited to two and is refused a third. It grants a tenant task the receive side of one and the send side of the other. The task answers the request 41 with 42 and is denied a send on its receive grant. Destroying the tenant releases the grants, destroys both mailboxes and leaves their handles unknown. A second phase limits a pool to three mailboxes and guarantees a victim one. An adversary in the pool is refused its third mailbox with busy (3), and the victim still gets its guaranteed one.

## Consequences

- Tenants hold mailboxes of their own, bounded by their memory and Mailboxes quota, and no build-time table bounds them below 512.
- The service mailboxes and init's child channels stay fixed and belong to the system domain. They serve the demonstration services, not tenants.
- With domains, tasks, capability tables, buffers, grants and mailboxes in kernel object memory, the remaining part of roadmap item 6 is the scale scenario: 64 tenants with running tasks, created, charged and destroyed.
