# ADR 0102 — Recycled frames without a fixed pool

The frame allocator keeps returned frames in a last-in, first-out pool and reissues them before untouched frames. The pool was a fixed array of 416 entries inside the allocator, sized for four tasks of the largest address space. A frame returned to a full pool was handed back to the caller, and every kernel caller treats that as fatal. Roadmap item 6 needs 64 tenants with running tasks, which return far more than 416 frames when they are torn down, and rule 1 of [ADR 0098](0098-target-server-profile.md) allows no build-time table to bound a scaled quantity. This milestone removes the bound before tasks move to kernel object memory.

## One stack in two parts

The pool stays one stack, so every existing order of reuse is kept:

- **Inline part.** Positions 0 to 415 stay inside the allocator (`RECYCLED_FRAME_CAPACITY`). The allocator works before any kernel mapping exists, and the boot path returns no more than that before the kernel attaches its storage.
- **Storage.** Positions from 416 on live in storage that the kernel attaches once, with `FrameAllocator::extend_recycled`. Each position is one 64-bit frame address, so one 4 KiB page holds 512 positions (`RECYCLED_PER_PAGE`).

`recycled_storage_pages(frames)` is the number of pages that make the pool hold every one of `frames` usable frames: one word for each frame beyond the inline part, rounded up to pages. Release, reuse and `take_recycled` work across both parts. `take_recycled` still keeps the other frames in order. `recycled_capacity` reports the size of the whole pool. A frame returned to a full pool is still handed back, but with storage attached that cannot happen, because every frame the allocator can issue has a position.

`allocate_untouched` issues the next untouched frame even while the pool holds returned frames. Only the frame probe uses it.

## Storage mapping

`KernelPageTables::build` sizes the storage from the boot memory map, takes zeroed frames for it from the allocator among the table frames, and maps it at `0xffff_fc00_0000_0000`, in top-level slot 504. Every task root shares the slot through the copied kernel half. The pages belong to the allocator for the kernel's lifetime and are never returned. Right after the BSP switches to its own root, the kernel attaches the storage and reports it:

```text
Frame pool: 30624 returned frames, 59 storage pages
```

The storage costs one word per usable frame, 1/512 of memory: 59 pages, 236 KiB, for the 30186 usable frames of the 128 MiB guest, and 2 GiB on a server with 1 TiB. It grows with memory, not with a build-time constant. Per-node pools for NUMA placement, rule 5 of ADR 0098, will split it by node.

## Frame probe

The frame probe used to take every usable frame after the boot tables and check that the allocator then stays exhausted. It now returns each frame to the pool as soon as it takes it, so that the pool holds every frame at once. It then checks that the allocator reissues them all, the highest usable frame first, and stays exhausted again. The harness checks the pool report on every boot against `recycled_storage_pages`, and checks that the probe returned every frame but the tables, the storage and the two frame-window frames. Both the 128 MiB and the 256 MiB guests run the probe.

The host tests cover the storage arithmetic, a pool three times the inline size that is filled and drained in order across the boundary, `take_recycled` on both sides of it, and a second attachment, which is refused.

## Consequences

- No build-time table bounds returned frames. Tearing down any number of tenants returns their frames to the pool.
- The boot memory map fixes the size of the storage. Memory that appears later, by hot-add, would need more storage pages.
- Tasks, task-bound grants and mailboxes remain fixed tables. They move next, and the 64-tenant scenario waits for them.
