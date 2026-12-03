# 0035. Allocate Rust objects from the user heap

**Status.** Accepted.

**Decision.** Provide one process-wide GlobalAlloc implementation in the NovaOS user library. Track occupancy in a fixed bitmap with 64-byte blocks. Select an aligned free run, commit any required pages through heap growth, and return whole free tail pages through heap shrink. Keep the bitmap in the program’s data segment. Serialize allocator operations and use the heap gates as its sole source of memory.

**Consequences.** Freestanding Rust programs can use alloc collections and report a failed allocation through their fallible APIs. A free interior block can serve a later allocation. Per-allocation rounding and fragmentation reduce the usable portion of the 64 KiB process heap. An application using this allocator leaves direct heap resize calls to it.
