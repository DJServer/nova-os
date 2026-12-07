# ADR 0094 — Resource domains

[ADR 0093](0093-tenant-resource-model.md) charges every resource to a resource domain. This milestone adds the domain itself: the tree, membership of every task, domain capabilities and teardown. No resource is charged or bounded yet. [ADR 0095](0095-memory-accounting.md) charges memory; guarantees and limits follow in their own milestones.

## Tree

`nova_abi::domains::Domains` keeps up to eight domains. Slot 0 is the root and slot 1 the system domain, a child of the root. Neither can be destroyed. Each domain has a parent and a generation. A slot that a destroyed domain frees gets a new generation when it is reused, so an identifier of the old domain stays stale. Destroying a domain removes it and every domain below it.

The tree belongs to the running boot-console program and starts fresh with each program, like the program's task table. A persistent tree arrives with the resource manager, once domains outlive one program.

## Membership

Every task belongs to exactly one domain for its whole life:

- **First task.** The first task of a program belongs to the system domain.
- **Spawned child.** A child joins its spawner's domain, unless it is spawned into another domain.
- **Retirement.** A retired task leaves its domain and loses its capabilities.

The kernel records membership for every program. Only the domain supervisor below uses domain operations.

## Capabilities

Each task has four capability slots, `nova_abi::domains::Capabilities`. A task names a domain only by one of its own slots. It cannot reach a domain whose capability the kernel did not place in its table, and a capability for a destroyed domain is refused as not found even after the domain slot is reused.

A capability carries rights:

- **Read (1).** Query the domain's usage.
- **Create (2).** Create a child domain.
- **Spawn (4).** Start tasks in the domain.
- **Destroy (8).** Destroy the domain with everything in it.
- **Configure (16).** Set the domain's guarantees and limits, added by [ADR 0096](0096-memory-guarantees-and-limits.md) for memory and extended by [ADR 0097](0097-kernel-object-limits.md) to kernel tables.

The capabilities a task receives:

- **Domain supervisor.** Its first task receives the root's capability with every right in slot 0.
- **Other children.** A child receives a member capability for its own domain in slot 0: read, create and spawn, but not destroy.
- **Created domains.** Creating a domain places a capability with every right for the new domain in the creator's first free or stale slot.

Two rules hold beyond the rights. A task cannot destroy the domain it belongs to or one above it. Only the program's first task spawns, because only it manages children.

## Operations

Task-control operations 53 to 56 are available to the tasks of the domain supervisor and denied elsewhere:

- **Create (53).** Takes a slot with the create right. Returns the new capability's slot, with the new domain's index in the auxiliary value.
- **Destroy (54).** Takes a slot with the destroy right. Cancels every task in the domain and below it, removes those domains, and returns the tasks cancelled, with the domains removed in the auxiliary value.
- **Spawn (55).** Takes a slot with the spawn right and an argument line, like spawn with arguments (10). Starts a child from the supervisor's own image in that domain.
- **Query (56).** Takes a slot with the read right. Returns the live tasks in the domain's subtree, with the subtree's domains in bits 7–0 of the auxiliary value and the capability's rights in bits 15–8.

Statuses:

- **Not found (2).** An empty, out-of-range or stale slot.
- **Denied (1).** A missing right, a domain the caller runs in, the root or the system domain.
- **Busy (3).** A full domain table or capability table.

## Teardown

Destroy cancels each task of the removed domains through the path that ends a program's children. Its IPC grant and stream are released, its frames are scrubbed and returned, and its shared-buffer and display grants are revoked. A parent that waits for a cancelled child receives the new outcome cancelled (3). Otherwise the parent collects that outcome later. Teardown allocates nothing and cannot fail once the capability is checked.

## Test program

The domains image carries `domains.elf`, and the boot console starts it with `run domains`. The supervisor:

1. Finds the system domain and itself under the root.
2. Creates tenants A and B and subdomain A1 in A. It starts a spinning task in A1 and a probing task in B.
3. Destroys A, which removes A1 and cancels the spinning task. The A1 capability is then stale.
4. Destroys B after its task exits.
5. Creates tenant C, starts a task there and destroys it again. C's task reuses the frames of the cancelled one.
6. Fails to destroy the root, and finds only the system domain left.

B's task finds its own domain with member rights and one task. It cannot destroy that domain, reach another slot or spawn. It can create subdomains until its slots or the table fill, and destroy them.
