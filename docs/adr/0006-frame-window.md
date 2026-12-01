# 0006. Temporarily map owned frames through a single kernel page

**Status.** Accepted.

**Decision.** Build a dedicated leaf table under an unused higher-half branch. Map that table through its own first entry and reserve the next entry as a temporary mapping. Transfer the existing frame allocator and kernel-owned map across the stack and CR3 switch. A callback borrows one owned frame through the window. Access is supervisor-only, writable and NX. On the bootstrap CPU, update the PTE and execute INVLPG whenever the mapping changes.

**Consequences.** The callback can read and write initialized words without reusing the loader's direct map. Its guard clears the entry when it returns. Physical ownership outlives the mapping. Only one frame can be mapped through the window at a time, with one active CPU and masked interrupts. Concurrent address spaces require separate synchronization and invalidation rules.
