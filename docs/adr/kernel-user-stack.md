# Kernel decision — Larger user stacks

## Context

Every task had one 4 KiB stack page at 0x403000, with a guard page at 0x402000 and the first image's text and data at 0x400000 and 0x401000 below. The stack could not grow, because nothing was free below the guard. Desktop programs overflowed it twice in QEMU. Programs worked around it with `#[inline(never)]` and by keeping their state on the heap.

The task's address space must keep its frame count unchanged for programs that need no more. Around 50 test assertions and the tenant quotas pin the exact frames of a task, and every image's tables are counted. The kernel's exception path cannot resume a task after a page fault yet, so a stack cannot grow on demand.

## Decision

The stack moves into a reserved range of the leaf table that maps 0x400000. Every image already lists that leaf: small images load at 0x400000, the shell at 0x410000 and general images from 0x5ff000. Within it:

- `user::STACK_GUARD`, 0x41f000, is never mapped.
- The stack occupies the pages just below `user::STACK_TOP`, 0x5e0000, which is the initial stack pointer. `user::STACK_BASE` is its top page, which holds the initial argument stack. At most `user::MAX_STACK_PAGES` (448 pages, 1.75 MiB) fit down to `STACK_LIMIT`.
- The shared-buffer window, 16 pages, lies from `STACK_TOP` to `user::RESERVED_END`, 0x5f0000.

The loader refuses a load segment that overlaps the range from the guard to `RESERVED_END`.

An image asks for a larger stack with an ELF note: owner `NovaOS`, type 1, and an 8-byte little-endian byte count, in a `PT_NOTE` segment. The loader rounds the count up to whole pages and refuses more than `MAX_STACK_PAGES`. An image without the note gets one page, as before. `nova_user::stack_size!(bytes)` emits the note. `link-general.ld` keeps the note in the read-only segment and in a `PT_NOTE` header placed after `.rodata`, so existing read-only addresses do not move. The linker's own `-z stack-size` cannot be used, because LLD ignores it for a `PT_GNU_STACK` header that the linker script declares.

The top page stays the one listed stack frame. The pages below it are mapped when the address space is built, through the zero-tail mechanism of [ADR 0107](0107-image-quotas.md), and the whole stack lies in the listed leaf. `TaskTemplate::owned_frames` includes the extra pages, so the task's domain admits and is charged for them at spawn. Retirement scrubs and returns them with the other zero tails. The unmapped pages below the stack fault on an overflow, as the old guard did.

The desktop program and the window SDK example ask for 64 KiB. Every other program keeps one page.

The [task pool decision](kernel-task-pool.md) later grew the shared-buffer window to 64 pages and moved `STACK_TOP` to 0x5b0000, which leaves room for 400 stack pages. `RESERVED_END` stayed at 0x5f0000.

## Consequences

A task with the default stack has the same frames and tables as before. Only its stack address and its shared-buffer window move: the window is now always at `STACK_TOP`. A program that asks for N pages takes N − 1 more frames, all charged to its domain. The stack is reserved eagerly, so a program pays for its declared size even if it never uses it. Growing the stack on demand needs a resumable page-fault path and remains open.

Images linked with an older `link-general.ld` keep loading, because they lie outside the reserved range and have no note. A binary that loaded a segment between 0x402000 and 0x5f0000 is refused; none of the in-tree programs or SDK packages does. Older kernels refuse images with the new `PT_NOTE` header, because their parser accepted only load segments.
