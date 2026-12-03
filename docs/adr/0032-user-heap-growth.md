# 0032. Grow a private user heap in page increments

**Status.** Accepted.

**Decision.** Add task-control operation 8 to append zero-filled pages to a task’s heap. Select a gap in the stack's existing leaf table and cap the heap at 16 pages. Reserve all requested frames before editing the inactive leaf through the scratch window. Keep the heap pages writable, user-accessible and NX.

**Consequences.** Existing ELF placements and the initial private frame count remain valid. Applications can implement allocators over the returned range. The heap grows until task retirement, which clears and reclaims all committed frames. A restarted service begins with an empty heap.
