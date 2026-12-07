# ADR 0100 — Capability tables in kernel object memory

[ADR 0099](0099-kernel-object-memory.md) moved domain records into kernel object memory and raised the tree to 1024 domains. Each task still held its domain capabilities in a fixed array of four slots inside the runtime. A supervisor could therefore reach only three domains at once besides the root, and could manage more only by releasing capabilities and destroying an ancestor. This milestone, the second part of roadmap item 6, moves each task's capability table into kernel object memory, charges it to the task's domain and gives it 256 slots.

## Tables

`nova_abi::domains::Capabilities` has 256 slots (`SLOTS`), and each slot holds an optional capability of 16 bytes. A table therefore fills one 4 KiB page. Operations 57–59 carry the slot in bits 7–0 of RDI, so every slot can be named there. Insertion takes the first empty slot, or the first slot whose domain is destroyed, as before.

## Object pages

The kernel object region grows to 2048 pages, with four leaf tables built at boot. Pages 0 to 1023 hold domain records. Page 1024 + *s* holds the capability table of task slot *s*. The rules of ADR 0099 apply to table pages unchanged: only the BSP maps and unmaps them, with interrupts masked; mapping takes a zeroed frame, and unmapping invalidates the page and returns the frame scrubbed.

Only the domain supervisor's program has capability tables, because only its tasks may use domain operations. Children of other programs still join their spawner's domain, and take no table or extra frame.

## Charges

A table costs its task's domain one frame, charged beside the frames of the task's address space:

- **Program start.** The supervisor's table is allocated after its address space and filled with the root capability. It is charged to the system domain and covered by the system domain's guarantee, which is the supervisor's first frames.
- **Spawn.** A child of a task with a table gets its own table. The target domain must admit one task slot, then the address space's frames and the table's frame, before the table is allocated. A refused or failed spawn takes nothing. The table then holds the child's member capability in slot 0.
- **Retirement.** The table's frame is uncharged with the task's address space. The table returns after the address space, the buffers and the display grant, so the smoke check still finds the address space's frames first in the recycled pool.

The usage cross-check of ADR 0097 counts table frames. Below any domain, the frames held must equal the task frames, one table frame per supervised task, the buffer pages and one record frame per created domain.

## Test program

`domains.elf` changes in these ways:

1. Every number of frames includes the tables. The root holds 11 frames at the start: the supervisor's 10 and its table. Tenant A holds 12: its task's 10 frames, the task's table and the record of A1. Tenant C grows to 14. A guarantee of 16 is refused, 15 frames remain to guarantee, and the adversary grows 4 heap pages before memory runs out.
2. Tenant B creates five subdomains, which take capability slots 1 to 5, and destroys them. With four slots, the fifth create was refused.
3. The scale phase keeps every capability. The supervisor holds 38 capabilities, the last in slot 37, while one tenant holds 37 domains in 36 record frames and the tree holds all 48 frames. Releasing the last capability works once, and a second release of the same slot returns not found (2).

A host test fills all 256 slots, reaches slot 255, reuses a released slot and reuses the slots of a destroyed domain.

## Consequences

- A supervisor can now hold one capability for each domain it manages, up to 256. A table larger than one page waits until a workload needs it.
- A supervised task costs one more frame. A tenant pays for its tasks' tables as it pays for their address spaces.
- Table pages are fixed per task slot, because task slots are still a fixed table of four. When tasks move to kernel object memory, the table pages move with them.
- Buffers, grants, mailboxes and tasks remain fixed tables, and the 64-tenant scenario waits for tasks.
