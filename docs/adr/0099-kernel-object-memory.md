# ADR 0099 — Kernel object memory

[ADR 0097](0097-kernel-object-limits.md) bounds kernel objects per domain, but every object sits in a fixed table sized for tests, and the domain table has eight entries. [ADR 0098](0098-target-server-profile.md) sets a ceiling of 1024 domains and requires kernel objects to come from frames charged to their domain. This milestone is the first part of roadmap item 6, kernel object scale. It moves domain records into kernel object memory, raises the domain table to the ceiling and makes every tree operation cost no more than the tree's depth.

## Kernel object region

The kernel reserves a region of 1024 pages at `0xffff_fd00_0000_0000`, in PML4 slot 506. Its two leaf page tables are built with the kernel half at boot, so every task root shares them through the copied upper half. The leaf tables are also mapped after the frame window's own pages, so the BSP writes object entries directly, without the scratch window.

Object page `i` is mapped only while it holds an object. Mapping takes a zeroed frame from the allocator. Unmapping clears the entry, invalidates the page and returns the frame scrubbed. Only the BSP changes object entries, with interrupts masked, under the same rules as the frame window. No other processor uses an object page before ordinary tasks run on it, so an unmap needs only a local invalidation.

## Domain records

`nova_abi::domains::Domains` keeps the tree in a store that the caller supplies. The store maps a slot index to a record. The host tests use a vector. The kernel keeps the root and the system domain inline, because they are permanent and charged to nobody. Every created domain's record lives in object page `i`, where `i` is its slot. The page holds the record and the frame that backs it.

A slot is filled from the record's insertion to its removal, and the store tracks filled slots in a bitmap. A page is mapped before its slot is filled and unmapped after it is emptied, so a mapped zeroed page is never taken for a record.

Each record holds its parent, its first child, its siblings, a generation, its depth, a live flag and one account per resource. The tree has these limits:

- **Size.** The tree holds at most 1024 domains (`MAX_DOMAINS`), the root and the system domain included. The Domains resource therefore has a capacity of 1022.
- **Depth.** The root has depth 0, and no domain is deeper than 8 (`MAX_DEPTH`). Creating a domain below depth 8 fails with busy (3).
- **Generations.** Generations come from one counter for the whole tree. A stale capability therefore never matches a new record in a reused slot.

## Charges

A created domain costs its parent one Domains entry and one frame for its record page. Create admits the entry, then the frame, before it takes a page. A refusal takes nothing. A full tree, or a frame that only other domains' unused guarantees still hold, answers as ADR 0097 says: busy for an entry and no memory (4) for a frame.

Destroy detaches the subtree at once. Its records stay in place, no longer live, until the kernel has cancelled their tasks. The kernel then frees the records leaves first. Each record returns its entry and its frame to its parent and unmaps its page. A record may be freed only when it holds nothing of any resource, and the kernel asserts that it does not. Domains that a program leaves are destroyed and freed the same way when the program ends. The tree must then hold nothing, and only the root and the system domain may remain.

The usage cross-check of ADR 0097 now counts record pages. Below any domain, the frames held must equal the task frames, the buffer pages and one frame for each domain created below it.

## Accounts in time proportional to depth

Each account keeps the fields the quota rules need: the units charged to the domain itself and to its subtree, the guarantee, the limit, the guarantees carved for children, the children's use beyond their guarantees, the domain's own spill to its parent, its unused guarantee and the unused guarantees of every domain below it. A charge, an uncharge or a quota change refreshes the domain and its ancestors only. Admission walks from the domain to the root. Every operation is therefore bounded by the depth limit, not by the size of the tree.

A host test applies 4000 random operations to a tree and, after each, compares every domain's reserve with one counted from scratch.

## Limited ancestors keep their children's guarantees

ADR 0096 checks the reserve, the units in use and the unused guarantees, only against the capacity at the root. Under an ancestor whose limit is below the capacity, one child could take units that the ancestor's limit kept for another child's guarantee, and the guaranteed child would then meet that limit. Admission now also checks each ancestor whose limit is below the capacity. The units in the ancestor's subtree, the request, the unused guarantees below it and its own unused guarantee must fit its limit. A guarantee inside a limited pool is therefore as firm as one under the root.

## Operations

- **Release (60).** Empties the caller's capability slot in RDI and leaves the domain alive. An empty or stale slot returns not found (2). A supervisor that keeps only some capabilities can therefore hold more domains than it has slots, and destroying an ancestor still removes them.
- **Query (56).** Returns the capability's rights in bits 7–0 of the auxiliary value and the domains in the subtree in bits 63–8. Eight bits could no longer count a subtree.

## Test program

`domains.elf` changes in these ways:

1. The memory phases of Milestones 095 and 096 count record pages. Tenant A holds 11 frames: A1's 10-frame task and A1's record. The adversary's guarantee limit drops by the two tenants' records, so a guarantee of 17 is refused and 16 frames remain to guarantee. The adversary's task grows 6 heap pages before memory runs out.
2. The object phase of Milestone 097 runs inside a pool under the root. The pool is guaranteed 1 task and 2 domains and is limited to 6 domains. The victim and the adversary are created inside it. The adversary's breeder stops with busy after 2 subdomains, while it still holds a free capability slot and the table has more than 1000 free entries. Only the victim's guaranteed domains stop it. The victim then creates its 2 subdomains and meets its limit as before.
3. A scale phase creates domains below one tenant and releases each new capability, until creation fails with no memory. In the 48-frame tree the tenant holds 38 domains in 37 record frames, and the tree holds all 48 frames. Destroying the tenant removes 38 domains and returns their frames.
4. A depth phase builds a chain of 8 domains below the root, keeping only the top and bottom capabilities. Creating a ninth level is refused with busy. Destroying the top removes 8 domains.

## Consequences

- The domain count is bounded by memory and by the ceiling of ADR 0098, not by a test-sized table. Every domain's record is charged to its parent, so a tenant pays for the domains it creates.
- A record takes a whole page, about ten times its size, so 1022 domains use 4 MiB. Packing several records into a page waits until other object types share the region.
- Tasks, capabilities, buffers, grants and mailboxes are still fixed tables. They move to the region in the next parts of roadmap item 6, which also verifies 64 tenants with running tasks.
- Capability tables still have four slots per task. Release lets a supervisor manage more domains than that, but a tenant's own view stays small until capabilities move to the region, which [ADR 0100](0100-capability-tables.md) does.
