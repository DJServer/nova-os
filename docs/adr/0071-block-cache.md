# ADR 0071 — Write-through sector cache for /data

## Decision

Give the mounted writable volume 128 direct-mapped cache lines of 512 bytes, with 64 KiB of sector payload and separate tags and counters. Key entries by logical sector number within the bounded volume. Raw and GPT volumes use the same cache after extent selection. Boot-time media discovery and the independent legacy data disk continue to access their devices directly.

The bootstrap CPU owns the cache and its controller together. Interrupts are masked while a storage callback holds their exclusive borrow. The fixed-size cache lives in kernel data for the boot session. The selected controller and extent stay fixed for that session. The cache starts empty, and all subsequent access to that volume goes through the cache.

Read misses fetch one sector and publish it after a successful read. Every write goes through the bounded adapter to the current transport, which acknowledges the write and flush under the existing [block device contract](0044-block-device-contract.md) and [Virtio ordering](0069-virtio-block.md). The sector becomes visible in the cache after that acknowledgement. This preserves the ordering of data, allocation metadata, and root publication for file and package transactions. The cache has no dirty lines or deferred writes.

Any error returned by the bounded device invalidates all cache tags and propagates unchanged. A lost write or flush acknowledgement can leave the durable state ambiguous. Reopening the volume therefore reads its roots and catalogs from the device and selects a complete generation. In-memory counters persist across invalidation and record read hits, read misses, write attempts, and errors returned by the bounded device. The boot console exposes these through `block-cache`.

## Consequences

Repeated small working sets can avoid physical reads. A sector at the same index can evict a cached sector, so larger or conflicting working sets may get fewer hits. Write latency and flush frequency retain the existing policy. Cache hits assume exclusive access to the selected volume. Live image modification and hot-removal detection through cached reads are outside this contract. A later remount mechanism must drop the previous view and its cached tags before serving the new mount.
