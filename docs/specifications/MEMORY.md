# Physical memory

Each descriptor has three unsigned 64-bit fields in C layout for physical base, byte length and Limine memory type. The adapter reads descriptors one at a time. All intervals must have nonzero length and a representable exclusive end. Usable intervals must be 4 KiB aligned, ascending and mutually disjoint. Only type zero contributes to the sum. Reserved, executable, bootloader-reclaimable, device and unknown types contribute only to the descriptor count.

The ordered, disjoint usable extents bound the sum by the last checked end. Startup requires at least one usable byte. Validation takes one pass and constant auxiliary space. The report describes the loader's classification at handoff. It grants no frames and makes no ownership transitions. Consistency between reserved and usable entries still relies on the trusted loader. A future allocator must establish explicit reservations before handing frames to clients.
