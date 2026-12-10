# Writable data volume

Create an empty volume with `cargo xtask vfs-create VOLUME.img`. Import an offline Milestone 066 image with `cargo xtask vfs-import LEGACY.img VOLUME.img`. Pass `--volume VOLUME.img` to mount it at `/data` over Virtio-blk, or pass `--volume-ata VOLUME.img` to use dedicated ATA. The independent `--disk LEGACY.img` option continues to provide the note and flat text-file interfaces. Without a writable volume, the legacy disk also provides binary execution and package state.

The version-one filesystem occupies exactly 16 MiB with 512-byte logical sectors. Its sectors are relative to the selected volume extent. The catalog has 64 records shared by paths, including system files and directories. The root is implicit, with identity zero. File data draws from shared free blocks. A file can address 516,096 bytes (504 KiB). An allocation must leave enough blocks for the copy-on-write data and metadata while the current generation is live. A full disk, full catalog, and oversized file return an error before the requested transaction begins.

## GPT container

Append `--gpt` to the create or import command to place the filesystem in a fresh 20 MiB GPT image. The formatter uses LBAs 2048–34815 for the data partition and writes mirrored GPT tables. The console and host package tools discover either layout automatically. A typed partition on an existing GPT image must contain a valid volume header and at least 16 MiB. The filesystem uses only its first 32768 sectors. See [ADR 0070](../adr/0070-gpt-data-partition.md) for accepted GPT geometry and error handling.

## Filesystem layout

| Sector | Layout |
| --- | --- |
| 0 | Sealed volume header. Bytes 0–7 are `NOVA-V01`, bytes 8–15 are version 1, and bytes 16–17 record 32,768 sectors. |
| 1 and 26 | Sealed root records with magic `NOVA-VRT`, generation, next inode identity and a checksum of the following 24 sectors. |
| 2–25 and 27–50 | Catalog bodies. The first 16 sectors contain 64 fixed 128-byte records. The following eight sectors are the bitmap indexed by absolute sector number. |
| 51–32767 | Sector maps and data. The allocator shares this space across all files. |

All integers are little-endian. A seal is the existing 32-bit FNV-1a checksum of the first 508 bytes at bytes 508–511. In a catalog record, the 64-bit inode and parent identities are followed by a 32-bit file length, one-byte kind (1 file or 2 directory), one-byte basename length, a 24-byte zero-padded name and sixteen 16-bit sector-map pointers. The rest is zero. An unused record is all zero. The root stores the next available identity at bytes 16–23 and the catalog checksum at bytes 24–27.

A sector map starts with `NOVA-VMP` and its 64-bit inode identity. Byte 16 is the logical map index. Starting at byte 17, 63 entries store a two-byte physical sector and four-byte data checksum. Entries beyond EOF are zero. The map is sealed. Catalogs with inconsistent trees, maps or allocation bitmaps are rejected on open and an older valid generation can be selected. Read operations verify data block checksums before returning bytes to the calling application. The block interface acknowledges a sector write only after its cache flush. [ADR 0069](../adr/0069-virtio-block.md) specifies the Virtio write, flush and device-error behavior. After publication, the prior catalog remains available for recovery until the next transaction.

The running kernel caches up to 128 logical sectors of the selected extent. Each successful write updates the corresponding cache line after the device acknowledges its flush. A block error invalidates all entries, allowing the next open to read the latest durable generation from the device. Discovery reads the media directly, and the independent legacy disk bypasses this cache. [ADR 0071](../adr/0071-block-cache.md) defines ownership and error ordering.

## Version 2

Volume format version 2 ([ADR 0126](../adr/0126-volume-format-v2.md)) uses 4 KiB blocks with 64-bit addresses, up to 64 TiB per volume and files of up to 2^62 bytes. Create one with `cargo xtask vfs-create VOLUME.img --v2 [--size BYTES] [--gpt]`, 64 MiB by default, or copy a version-1 volume into a new one with `cargo xtask vfs-migrate V1.img V2.img [--size BYTES] [--gpt]`, which compares every path and file before publishing the image. The kernel and the tools recognize either format from the volume's first sector. A version-2 volume fills the raw disk or the GPT partition, and the kernel logs `VFS volume: format F, sectors A-B.` ([ADR 0127](../adr/0127-volume-v2-mount.md)). Block devices use 64-bit sector numbers; the ATA driver still refuses sectors beyond 2^28.

A tenant namespace ([ADR 0128](../adr/0128-tenant-namespaces.md)) is a directory of a version-2 volume and an owner, bound to a domain by `TASK_DOMAIN_NAMESPACE` with a `/data/...` path in the namespace the domain has in effect. Missing directories are created: the last owned by the new owner, those above by the namespace in effect. The domain's tasks see the directory as `/data`. They may read any record there, but change only records of the owner, and every record they create is the owner's. A version-1 volume refuses bindings.

| Block | Layout |
| --- | --- |
| 0 | Header sealed with CRC-32C at bytes 4092–4095. Bytes 0–7 are `NOVA-V02`, then the version 2, the volume's blocks, the blocks R per bitmap region and the block size 4096, as 64-bit integers. |
| 1 and 2 | Superblocks: `NOVA-VS2`, generation, root, height (byte 24), next identity, used blocks, inodes, allocation hint, the volume's blocks, the count of changed bitmap blocks (bytes 72–73) and their indexes from byte 80. |
| 3 to 3 + 2R − 1 | Two bitmap regions, one per superblock slot. Each block has 4080 bytes of bits for 32,640 data blocks, its index at bytes 4080–4087 and its seal. |
| 3 + 2R onward | Tree nodes and file data. |

A tree node starts with `N2`, its level, its item count and the generation that wrote it, and is sealed. A leaf's items are 17-byte keys (identity, kind, offset) with the offset and length of a value of up to 256 bytes packed from the block's end. An internal node holds up to 163 keys with 64-bit child addresses. Items are inodes (kind 1), directory entries (2) keyed by a 56-bit name hash, file chunks (3) of up to 16 blocks as extents with a CRC-32C per block, owners' quota records (4) and orphans (5). A transaction writes only free blocks, then its changed bitmap blocks to the alternate region, then the alternate superblock, which it zeroed when it began. A VFS write of up to 512 bytes is one transaction. A package registry update writes the registry and removes displaced sources in one transaction. New records are owned by the system until tenant namespaces. `v2::migrate` copies a version-1 volume into a new version-2 volume, owned by the system.

## Package state

`/data/system/sources` holds immutable packages and raw executables. New staging accepts an existing name only for identical bytes, or to resume an empty file left by a failed stage. `/data/system/registry` holds two independent 2048-byte records. Each begins with `NOVA-VPK`, a 64-bit generation and a one-byte entry count. From byte 24, each entry uses the 60-byte legacy registration followed by its 55-byte dependency record. The final four bytes seal the preceding bytes. One update publishes a single record with up to 16 registered packages. It makes all changed entries visible together. A corrupted or incomplete record falls back to the other complete generation. The registry reads as empty only while both records are blank. If no recorded generation survives validation, the service reports the volume invalid instead of treating every package as uninstalled. Every referenced binary must match the registry length and checksum. An ordinary application can read system paths. Only the package service and offline tools have write access to those paths.

Use `cargo xtask binary-put VOLUME.img NAME INPUT` to stage a named binary. The existing `repo-stage` and `repo-fetch` commands also accept the writable volume. In the guest, use the existing `pkg install`, `pkg update`, `pkg list`, `pkg run`, `pkg remove` and `run-disk` commands. `cargo xtask binary-remove VOLUME.img NAME` reclaims an unreferenced source and refuses sources held by either registry generation. Repository authentication and the four-changed-package limit per guest transaction are documented in [the package specification](PACKAGES.md).

Guest registry publication also reclaims verified sources referenced only by the displaced record. It keeps all sources named by the incoming or retained record. The updated registry and reclaimed sectors become visible at the same catalog commit. A busy source prevents publication until the handle is closed. An unregistered staged file remains available for manual install or removal. See [ADR 0072](../adr/0072-package-source-reclamation.md).

## Imported archive

The importer creates `legacy/note.txt` when a note exists and copies saved text and named binaries into `legacy/files` and `legacy/binaries`. It keeps readable current and previous package metadata in `legacy/registry`, including the version, source length and checksum, and the minimum version of each dependency. The current and previous registries are also activated under `system` on the new image. A 1 MiB pre-binary source carries only the note and text data. The `legacy/source-id` file holds the 32-byte SHA-256 hash of the entire original image. A retry verifies the archived contents and leaves any subsequent live package changes in place.
