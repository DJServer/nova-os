# Kernel decision — Desktop clients in paged task slots

## Context

The kernel has four fixed task slots for every program. Slot 0 is the program's first task. The desktop server put each client window's task in fixed slots 1 to 3, so the desktop could show at most three windows. [ADR 0103](0103-task-records.md) added paged slots, whose records live in kernel object pages charged to the child's domain, but only the domain supervisor's children used them. Several paths still assumed that a desktop client lived in a fixed slot:

- the child spawn path chose a fixed slot for every program but the supervisor;
- the VFS refused every caller in a paged slot unless the program was the supervisor;
- loans to APs took any paged task, though only the supervisor's tasks are served there (ADR 0112);
- a spawn's argument line had to lie in the caller's top stack page, which the 64 KiB desktop stack of the [user stack decision](kernel-user-stack.md) no longer kept it in;
- each task's shared-buffer window had 16 pages, room for four 4-page surfaces.

## Decision

The desktop server's children use paged slots, as the domain supervisor's do. `desktop::WINDOWS` becomes 8. The spawn path refuses a ninth uncollected client with status 3. The desktop's root domain admits as many tasks as its capacity, so every client and its paged record frame stay charged to it.

A paged record carries a `pinned` flag. The desktop's children are pinned, and a pinned task stays on the BSP like a task in a fixed slot or one that must restart a call there. Run-queue placement, lending, set changes and the runtime check use one test for this. Running desktop clients on APs is a separate change.

The VFS no longer checks the slot. Every task record keeps its own VFS handles, and the desktop's clients pass the same access checks as before: only the Terminal and Files grants open `/data`.

A spawn's argument line is copied with the checked user-memory copy of the [user buffer decision](kernel-user-buffers.md), from any memory the caller may read. The stack-page helpers it used are removed.

`buffers::WINDOW_PAGES` becomes 64. The window's allocation mask becomes 64 bits wide, and a static check requires room for a surface of every window. `user::STACK_TOP` moves from 0x5e0000 to 0x5b0000 so that the window still ends at `RESERVED_END`, 0x5f0000, below the general images' text at 0x5ff000. The largest stack becomes 400 pages.

## Consequences

The desktop can show eight windows. Each client costs one more frame, its record, charged to the desktop's domain. The kernel's own log names a client's task by its slot, from 5 up, while the desktop names it by its child id from 2 up. Tests now read the slot from the log instead of deriving it from the child id.

The fixed slots stay for the other programs and for IPC service connections. Moving the shell's, the launcher's and init's children to paged slots, and lending desktop clients to APs, remain open. The desktop's 8 surfaces use 32 of the window's 64 pages; buffers larger than 4 pages remain a separate change.
