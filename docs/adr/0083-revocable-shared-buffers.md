# ADR 0083 — Revocable shared buffers

The desktop needs surfaces that a client and the display server both map, and the right to take such a mapping away when a task faults or exits. The kernel therefore manages shared buffers as kernel objects. A supervisor creates and owns each buffer and grants it to its children. Mailboxes still carry words, and the IPC grants of [ADR 0010](0010-capability-mailbox.md) are unchanged.

## Contract

- **Ownership.** Only the parent task of the `buffers` program may create a buffer in this milestone. A buffer has one to four zero-filled pages, and the kernel keeps at most two buffers. [ADR 0101](0101-buffer-records.md) raises this to 512 records in kernel object memory. The kernel maps the buffer read-write into its owner and returns the owner's address, which names the buffer in later calls.
- **Grants.** The owner grants a live child read-only or read-write access. Write access requires read access, and each child holds at most one grant of a buffer. The kernel maps the same frames into the child, without execute permission, and returns the child's address. A child finds its grants with the query operation, which returns each address with its rights and size.
- **Address window.** Each task has a 16-page shared window in the leaf table that also holds its stack and heap. The window is the next free 64 KiB range after the heap, outside every ELF segment. Mappings take the first free run of pages. A grant therefore needs no new page tables.
- **Revocation.** Revoke removes one child's mapping. Destroy revokes every grant, removes the owner's mapping and frees the frames. When a grantee exits, faults or is cancelled, its grant disappears with its page tables. When the owner exits or faults, retirement revokes every remaining grant and frees the buffer.
- **Stale access.** After revocation, an access to the old address faults only the task that made it. The supervisor and unrelated tasks keep running.
- **Frame reuse.** The buffer owns its frames. A page table entry only refers to them. The kernel removes every entry first, then scrubs the frames through the scratch window and only then returns them to the allocator.

## Translations and residency

The BSP changes page tables only for tasks that no CPU has pinned. Every map and unmap holds the root's exclusive edit gate from [ADR 0077](0077-address-space-residency.md) and refuses with busy if a CPU still uses the root. The BSP edits under the bootstrap root. A task's root is loaded again before the task runs. Without PCID, and with user pages not global, that reload removes any old translation of a revoked page. Ordinary tasks still run only on the BSP. Once they run on APs, revocation must also send the shootdown from [ADR 0076](0076-shared-tlb.md) to every CPU that holds the root before the frames are freed.

## Test program

`run buffers` starts a supervisor from the hello image with the health service from [ADR 0023](0023-user-service-supervisor.md). It grants one two-page buffer to five workers in turn:

1. A read-write worker's answer reaches the owner.
2. A read-only worker's write faults.
3. A revocation faults a worker that already reads the buffer.
4. A destruction faults a worker that already reads the buffer.
5. The supervisor exits while a worker holds a grant, and retirement revokes it.

Between the fourth and fifth workers, the supervisor creates the buffer again and finds the reused frames zeroed. Workers wait for their grant and set a start flag in the buffer. The order of the cases therefore does not depend on when the timer preempts a task.

The kernel validates rights, sizes and the window with host-tested functions in `nova_abi::buffers`.
