# 0004. Allocate frames from a kernel-owned boot map

**Status.** Accepted.

**Decision.** Copy the Limine map into a kernel-owned BSS buffer before allocation. Validate every descriptor and cross-check the kernel's physical extent using the Limine executable address response and linker bounds. Keep every non-usable region reserved while the loader's stack, tables and other resources can still be live. The bootstrap CPU constructs one allocator and walks usable extents in physical order.

**Consequences.** The copy can hold 4096 descriptors in 96 KiB without growing the boot stack. The allocator uses fixed-size state and no heap. It consumes frames until exhaustion. A later page-table and ownership design will define the conditions for reclaiming loader pages and returning individual frames.
