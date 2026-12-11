# Kernel decision — System call buffers anywhere in user memory

## Context

Every system call that moves bytes between a task and the kernel requires its buffer to lie in the task's single stack page (`user::stack_offset`). The kernel maps that one frame through its scratch window and copies at an offset. Ten call sites follow this rule: VFS transfers, paths and bind, legacy file and listing calls, UDP and TCP exchanges and streams, package listing, staging and disk launch.

The rule made the copy trivially safe, because the kernel owns the stack frame's identity in the task record. It also forced every buffer onto a 4 KiB stack that is shared with the program's own frames. Desktop programs already overflowed it in QEMU. A heap buffer is impossible, so file contents, network payloads and package chunks are carried in small pieces through the stack. Each new system call written this way makes the rule harder to remove.

## Decision

A system call buffer may lie anywhere in the caller's lower-half address space that the caller itself could access. `user::UserRange` checks the arithmetic: no overflow, and the range ends at or below `elf::USER_END`. The kernel checks the mappings when it copies. `TaskAddressSpace` walks the caller's own page tables through the scratch window for each page of the range:

- every level must be present and user-accessible, and for a copy into the task also writable;
- a large page at the directory or PDPT level is refused, because ordinary task memory uses 4 KiB pages only;
- a leaf with any cache-type bit (PWT, PCD or PAT) is refused, so the kernel never creates a cacheable alias of uncacheable memory such as the framebuffer a display grant maps.

A refused range returns `TASK_BAD_ARGUMENT`, as a stack range outside the page does today. A copy into the task checks the whole range before it writes any byte. A call that changes kernel state before it writes its result, such as a VFS read that advances the file cursor, checks the destination before it acts. The stack page is ordinary user memory, so every existing caller keeps working without a change to the ABI.

## Invariants

The copy runs under the bootstrap root while the caller holds the kernel lock, as the stack copy did. The caller is suspended in the call, so it cannot change its own heap. The kernel lock serializes the other changes to its tables: shared buffer revocation, display grants and retirement. The tables and frames found by the walk therefore stay allocated and mapped as found until the copy ends. The scratch window maps one physical frame at a time, read-only for a table, and is cleared before the next mapping.

The walk reads only the caller's tables, and a frame is reached only through an entry that grants the caller the same access. A task therefore cannot use a system call to read or write memory it could not access with its own instructions. Tenant isolation is unchanged.

## Consequences

Programs may pass heap buffers, and later decisions can raise per-call limits such as `vfs::MAX_READ` and `MAX_WRITE`. Each limit remains part of its call's contract, and raising one is a separate change. The [VFS transfer decision](kernel-vfs-transfer.md) raised the VFS ones. Each copied page now costs up to five scratch mappings instead of one: four table reads and the data frame. This slice does not measure that cost. The per-call limits keep a copy to at most two pages today. `stack_offset` remains only for the initial argument stack that the kernel itself builds.
