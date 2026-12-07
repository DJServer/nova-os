# ADR 0106 — Heaps bounded by domain quotas

Roadmap item 6 asks for the per-task ELF and heap constants to be replaced with domain quotas. Since [ADR 0032](0032-user-heap-growth.md), every task could grow a heap of at most 16 pages, `user::HEAP_MAX_PAGES`. The kernel placed this heap in a free 64 KiB range of the stack's leaf table and kept its frames in the task's fixed frame array. The constant sized every address space alike: a tenant with a large memory guarantee still could not give one task more than 64 KiB of heap. Since [ADR 0095](0095-memory-accounting.md) and [ADR 0096](0096-memory-guarantees-and-limits.md), every heap frame is already charged to the task's domain and admitted against its limits. This milestone removes the constant, so that only the domain's frame quota bounds a heap.

## A heap region

The heap moves to a region of its own: `user::HEAP_BASE` (0x8000_0000, 2 GiB) onwards, for `user::HEAP_REGION_PAGES` pages (512 × 512, 1 GiB). The region is one page directory of the task's PDPT, so it lies inside the lower 4 GiB that user tasks map, and it does not depend on the executable's layout. The ELF loader rejects segments that overlap the region, as it rejects segments that overlap the stack.

The kernel allocates the region's page tables on demand:

- The first page links a directory into the PDPT.
- Every 512 pages take one leaf.
- Shrinking releases pages from the end. A leaf is released when its last page goes, and the directory when the heap is empty.

Only the page table entries record which frames hold the heap. The task's fixed frame array keeps the root, PDPT, ELF tables, image and stack frames. The heap's frames are not in it. Heap growth admits the pages and the tables they add, `heap_growth`, against the domain's limit and unused guarantees before it allocates any frame. The domain is then charged the frames the task actually gained, and the kernel asserts that a successful growth gained exactly what was admitted, so an admission that missed a table stops the kernel instead of passing the limit. It maps one page at a time, and a failure unmaps every page of the request, so nothing is left half mapped. A request beyond the region returns bad argument (12), as a request beyond the 16 pages did. As before, a request that passes a domain's limit returns over limit (39). A request that needs a frame reserved by an unused guarantee, or that the allocator cannot satisfy, returns no memory (4). Retirement releases the heap first. The page and table frames are scrubbed as they return, before the frames the fixed array lists. The reclaim line's count includes them. The kernel's check that a task's charge matches the frames it returned therefore covers the heap.

## The shared-buffer window

The shared-buffer window of [ADR 0083](0083-revocable-shared-buffers.md) used to be the free 64 KiB range after the heap's range. It is now the first free 64 KiB range above the stack in the stack's leaf table, outside every ELF segment. Packages and executables no longer need a free heap range to load.

## The user runtime

The user library's bitmap allocator keeps a fixed arena of 16 pages, now named `nova_user::heap::RUNTIME_HEAP_PAGES`. It is a property of that allocator, not of the kernel: a program may grow the heap further through operation 8.

## Checks

- `run domains` counts the tables. Tenant C's three heap pages now take a directory and a leaf too, so the tenant grows to 17 frames. Within the 48-frame tree the adversary grows 1 heap page before memory runs out, and the victim grows its heap a page at a time to its 20-frame guarantee.
- `run tenants` ends with a heap quota phase. A tenant with a frame guarantee and limit of 1024 spawns a task that grows its heap a page at a time until the limit refuses with over limit (39). The task's 12 frames, a directory, two leaves and 1009 pages fill the limit exactly. Teardown returns 1025 frames, the domain record included.
- The shell probe faults on the heap at `HEAP_BASE` instead of above the stack. A task that exits or faults with one heap page returns 15 frames: its 12, the page and two tables.

## Consequences

- No per-task constant bounds a heap. A heap is bounded by its domain's frames and by the 1 GiB region.
- Each heap pays for its tables: a directory, plus a leaf per 512 pages. A small heap costs two frames more than before.
- The per-task ELF budget, 64 load pages, remains. It is the last per-task constant of roadmap item 6.
- [ADR 0098](0098-target-server-profile.md) lists `user::HEAP_MAX_PAGES` among the bounds to replace. That list stays as written, and this ADR records the replacement.
