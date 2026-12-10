# ADR 0127 — Mounting volume format version 2

[ADR 0126](0126-volume-format-v2.md) defined volume format version 2 as a host-tested library. This milestone completes roadmap item 11. The kernel mounts either format at `/data` over a 64-bit block interface, the tools create and migrate version-2 volumes, and the guests use one beyond version 1's limits.

## A 64-bit block interface

`BlockDevice` addresses 512-byte sectors with 64-bit numbers, and so do extents, the sector cache, slices and the GPT reader and writer.

- **Virtio-blk.** The request header already carries a 64-bit sector. The driver now passes it on whole.
- **ATA.** The driver still uses 28-bit LBA commands and refuses sectors beyond 2^28 (128 GiB). The reference server's storage controller is item 16.
- **GPT.** It reads and writes LBAs as 64-bit numbers. The protective MBR's 32-bit size saturates at 2^32 − 1 for larger disks, as the specification requires.
- **Version 1.** Its formats keep their 32-bit sector numbers on disk and widen them at the device.

## One data volume, either format

`storage::data_volume::DataVolume` opens a volume of either format from its first sector. It presents both with version 1's operations, nodes and errors, so the VFS, the package service, the desktop settings and the tools use either format unchanged.

- **Where the volume lies.** `media::discover` recognizes a raw volume or a typed GPT partition. A version-1 volume is the fixed 16 MiB region of its format. A version-2 volume fills the disk or the partition. The kernel logs the format and the extent: `VFS volume: format F, sectors A-B.`
- **Listing.** A directory cursor is version 1's child identity, or version 2's entry offset plus one. Version 2 now allows 255 names per 56-bit name hash, so that cursor never overflows.
- **Writes.** A version-2 write takes one transaction per 64 KiB. The VFS writes at most 512 bytes per call, so each call is still one transaction.
- **Package publication.** The registry's new snapshot and the removal of the sources it displaces commit together. Version 2 gains `write_and_remove`, which removes the sources' names in the transaction of the write and frees their data afterwards.
- **Path limits.** Version 2 now refuses a create or rename that would make a path longer than the VFS allows below `/data`, as version 1 does, including every path below a moved directory.
- **Ownership.** New records are owned by the system. Persistent tenant identities, and records owned by them, come with tenant namespaces in item 12.

## Working memory

A version-2 volume needs about 300 KiB of buffers, more than a kernel stack should hold. `v2::Buffers` now holds them apart from the volume, which borrows them while it is open.

- **Kernel.** The buffers are a static in kernel data, beside the sector cache. Like the cache, the BSP owns them: it serves every writable-volume call with interrupts masked and drops the volume before returning to user space.
- **Tools.** Each open version-2 volume gets its own buffers.

## Tools

- `cargo xtask vfs-create VOLUME.img --v2 [--size BYTES] [--gpt]` creates an empty version-2 volume, 64 MiB by default, raw or in a GPT partition.
- `cargo xtask vfs-migrate V1.img V2.img [--size BYTES] [--gpt]` copies a version-1 volume into a new version-2 volume. It compares every path and file of the result with the source before it publishes the image.
- `binary-put`, `binary-remove`, `repo-stage` and the package tests accept either format.

## Alternatives

- **Separate code paths for each format.** These would leave the kernel VFS and the package service with two implementations to keep equal. A wrapper keeps one of each.
- **Converting in place at boot.** The kernel could migrate a version-1 volume when it mounts it. But a failed migration would then risk the only copy. The host tool writes a new image and verifies it before publishing it, as the version-1 importer does.
- **Larger VFS transfers.** The 512-byte write limit makes a large file many transactions. Raising it is an ABI change, which is left for when measurements need it.
- **Buffers on the heap.** The kernel's writable-volume path has no allocator. Static buffers have the same owner as the cache they sit beside.

## Threat model

- **A volume larger than its device.** Media discovery bounds the extent by the device's capacity. The version-2 header's block count must equal the extent's, or the volume is refused.
- **A damaged volume.** The version-2 rules of ADR 0126 apply in the kernel. The guest test damages the newest superblock and requires the previous generation.
- **Sectors beyond a controller's reach.** ATA refuses sectors beyond 28 bits. Virtio-blk refuses sectors beyond the device's capacity.
- **Long paths.** A path that the VFS could not name cannot be created or reached by renaming.
- **Out of scope.** Tenant ownership and quotas (items 12 and 13), concurrent writers, and the reference server's controller.

## Acceptance tests

- **Host tests.**
  - `gpt::finds_a_partition_beyond_32_bit_sector_addresses`.
  - The widened virtio request test.
  - `volume_v2::paths_stay_within_the_vfs_limit` and `volume_v2::a_write_and_removals_commit_together`, with an interruption at each write.
  - The xtask test `migrates_a_version_one_volume_to_version_two`, raw and GPT, with the package registry read through version 2.
  - Every version-1 test through the wrapper.
- **`cargo xtask test-volume-v2`.** A version-1 volume written by a guest is migrated to 64 MiB. Guests mount it over Virtio-blk and ATA, and write 100 files in one directory and a 600 KiB file, beyond version 1's 64 records and 504 KiB. The host checks the whole volume. The guests recover the previous generation after damage to the newest superblock.
- **`cargo xtask test-package-reclamation`.** It runs on a version-1 and a version-2 volume. On version 2 the old package's data blocks are freed exactly.
- **Mutations.** See the milestone record.
