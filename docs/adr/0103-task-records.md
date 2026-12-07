# ADR 0103 — Task records in kernel object memory

A program's tasks lived in four fixed slots of the runtime: each slot's address space, its runnable context, the state of the child in it and the charges of its domain. The domain supervisor could hold at most two children at once, and the Tasks quota of the whole tree was 3. Roadmap item 6 needs 64 tenants with running tasks, and rule 1 of [ADR 0098](0098-target-server-profile.md) allows no build-time table to bound a scaled quantity. This milestone moves task records to kernel object memory, beside domain records, capability tables and buffer records ([ADR 0099](0099-kernel-object-memory.md), [ADR 0100](0100-capability-tables.md), [ADR 0101](0101-buffer-records.md)).

## One record per task slot

A program has 1024 task slots (`objects::MAX_TASKS`). Each slot's `Task` record holds:

- the task's address space;
- its saved runnable context;
- the state of the child in the slot: empty, pending, running or finished with its completion;
- the domain charges of the slot: the domain, the frames of its address space, its capability table frame and its record frame.

Slots 0 to 3 keep their records inline in the runtime. The services and their clients, every program's first task and the children of every program but the domain supervisor use only these slots, so those programs keep their slot numbers, serial reports and behaviour. Slots 4 to 1023 are paged: each one's record has its own page of kernel object memory, mapped when a child is admitted and returned scrubbed when its parent collects it. Only the domain supervisor's children use paged slots, so its tree now holds at most 1021 tasks, the supervisor and 1020 children, and its first child reports itself as task 5.

The record pages take object pages 1024 to 2047, one per task slot (`objects::task_page`). Capability tables move to pages 2048 to 3071, one per task slot as well, and buffer records to 3072 to 3583. The region grows from 2048 to 3584 pages, seven leaf tables, and still maps nothing until an object needs a page. A set of filled slots, the same one buffer records use, tracks which paged slots hold a record. Round-robin scheduling walks the live records after the current one.

## Charging and collection

A paged record costs its child's domain one frame. Spawn admits the task entry first, then the frames of the address space, the capability table and the record together, so a tenant's children are bounded by its own memory and Tasks quota. The charge is held from admission until the parent collects the child:

- waiting for a finished child, or a child finishing while its parent waits for it;
- cancellation, in which the parent never gets the completion;
- the parent's own exit, which cancels and collects every child left.

A cancelled or finished child that nobody has waited for keeps its record, because its completion lives there. When a destroy removes the child's domain, the record's charge is dropped with the domain's other charges, and the page stays with the supervisor until it waits for the child or exits. The frames come back to the pool then, and the kernel's final frame count includes them. A record page is scrubbed through the frame window, which only the bootstrap root maps, so collection enters that root and then returns to the caller's.

## Fixed-slot facilities

Some facilities stay keyed by the four fixed slots, and a task in a paged slot cannot reach them:

- service mailboxes and blocking IPC, which pair fixed clients with fixed services; the IPC gate denies a paged task (1);
- the shell's file handles; the VFS gate denies a paged task (1);
- channel grants, which only the init program's fixed children use;
- per-slot exit markers, which the domain supervisor's children do not use, because they report a status.

A buffer's grants were an array indexed by task slot, four entries in its record page. They are now a list of at most 16 grants keyed by the grantee's slot (`buffers::GRANTS`), so a grant may name any task slot. A second grant to the same task or a seventeenth grant of one buffer returns busy (3).

## Consequences

- No build-time table bounds the domain supervisor's tasks below 1021, and each one's kernel state is charged to its domain.
- The QEMU domain guest runs three children at once in one tenant until the next child's record and address space no longer fit in its 48-frame tree, then cancels all three and returns their records. The adversary of the object phase is now bounded by its pool's task limit instead of a full slot table.
- A tree of 1020 children costs 1020 record frames, 4 MiB, besides their address spaces and tables.
- Services, mailboxes and file handles remain fixed. Mailboxes move next, and the 64-tenant scenario waits for them.
