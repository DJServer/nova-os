# 0012. Reclaim private task frames from the bootstrap root

**Status.** Accepted.

**Decision.** Keep ownership of each task's root, three lower paging tables and stack in its runtime record. Close its mailbox sides, load the bootstrap CR3, remove the task from lookup, and clear all five frames through the supervisor scratch page before returning them to the allocator. Use a fixed-size LIFO pool for returned frames.

**Consequences.** The bootstrap root and shared supervisor mappings remain usable while task pages are cleared. PCID and global pages are disabled and the bootstrap CPU is the sole user, so the CR3 switch ends use of the retired translations. The fixed pool covers both task records and preserves ownership on overflow. Service exit and fault use the same retire path. Client failure also cancels an unstarted service.
