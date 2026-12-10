# ADR 0126 — Volume format version 2

Roadmap item 11 asks for a volume format sized for the ceiling of [ADR 0098](0098-target-server-profile.md): 64 TiB per volume, at least 2^32 files and directories, and files up to the volume size. It also asks for 64-bit block addresses, extents, a catalog indexed by a tree, and an owning domain and room for quotas in every record. Version 1 ([ADR 0068](0068-writable-data-vfs.md)) has a fixed 16 MiB layout, 64 catalog records, 16-bit sector pointers and 504 KiB files. The disk items that follow, tenant namespaces (item 12) and disk quotas (item 13), need a format they will not have to replace.

This milestone defines version 2 as a host-tested library in `nova_abi::storage::v2`, with migration from version 1. Milestone 127 will mount it in the kernel and tools over a 64-bit block interface and accept it in QEMU. The split keeps the on-disk format, its crash rules and its checker reviewable alone, before any driver or service depends on them.

## Layout

A volume is an array of 4 KiB blocks with 64-bit addresses. All integers are little-endian. Every metadata block is sealed with a CRC-32C (Castagnoli) of its first 4092 bytes, stored in its last four.

| Blocks | Contents |
| --- | --- |
| 0 | The volume header: `NOVA-V02`, version 2, the volume's blocks, the blocks per bitmap region and the block size. The header is written last when formatting. |
| 1 and 2 | The two superblock slots. |
| 3 to 3 + R − 1 | Bitmap region A, for the generation in slot 1. |
| 3 + R to 3 + 2R − 1 | Bitmap region B, for the generation in slot 2. |
| 3 + 2R onward | Data blocks: tree nodes and file data. |

A bitmap block holds 4080 bytes of bits, 32,640 data blocks (127.5 MiB), then its own index and the seal. An all-zero block is an empty bitmap block. R is the smallest count whose regions cover the data blocks: R = ⌈(N − 3) / 32,642⌉ for N blocks. A 64 TiB volume needs 2 × 526,312 bitmap blocks, 0.006% of it.

A superblock holds `NOVA-VS2`, its generation, the tree's root and height, the next object identity, the data blocks used, the inode count, an allocation hint, the volume's blocks and the indexes of the bitmap blocks its transaction changed, at most 32.

## One tree

Every record is an item of one copy-on-write B+-tree. A key is an object identity (64 bits), an item kind (8 bits) and an offset (64 bits), ordered in that sequence. A leaf holds items with values of up to 256 bytes, packed from the block's end. An internal node holds up to 163 children with their first keys. Each node records its level, its count and the generation that wrote it. Nodes split by bytes and are dropped when empty. A root with one child is collapsed.

| Kind | Key | Value |
| --- | --- | --- |
| Inode | (id, 1, 0) | Kind, parent, length, owning domain, data blocks charged, the offset of its directory entry. 56 bytes. |
| Entry | (parent, 2, hash) | Child identity, kind and name. The offset is a 56-bit FNV-1a hash of the name with eight low bits for colliding names. |
| Chunk | (id, 3, index) | Up to 16 blocks (64 KiB) of a file as extents of start and length, then a CRC-32C of each block. |
| Quota | (owner, 4, 0) | Guarantee, limit and blocks used of an owning domain. 32 bytes; 48 bytes with record counts since revision 1 ([ADR 0129](0129-disk-quotas.md)). |
| Orphan | (2^64 − 1, 5, id) | Empty: a removed file whose data is still being freed. |

The root directory is identity 0, owned by the system (owner 0). Identities are never reused. Every inode records its owning domain, so item 12 can bound a tenant's subtree and item 13 can charge it. Each owner's quota record holds the data blocks charged to its files; the volume maintains it, and its guarantee and limit are stored but not enforced until item 13. [ADR 0129](0129-disk-quotas.md) enforces them, adds a revision and the sum of reservations to the superblock, and makes volumes of this first revision read-only until migrated.

## Transactions

Each operation is one transaction, except removal, below. A transaction never overwrites a block that the committed generation uses.

1. **Begin.** The alternate superblock slot is zeroed. From now on the blocks that the committed generation freed may be reused, so the generation before it must not be opened again.
2. **Work.** Nodes and data go to blocks that are free in both the committed bitmap and the transaction's own. A node written earlier in the same transaction is rewritten in place. A block the committed generation uses is freed only in the transaction's bitmap, so it stays readable until the commit.
3. **Commit.** The changed bitmap blocks are written to the alternate region. So are the blocks that the committed transaction changed and this one did not: the alternate region held the bitmap of two generations ago. Then the superblock goes to the alternate slot.
4. **Abort.** Any error drops the transaction's state in memory. The store still holds the committed generation.

Opening reads both superblocks and takes the valid one with the higher generation whose root node verifies, and otherwise the other. A write that fails or is torn before the superblock leaves the previous generation; a torn superblock fails its seal.

A transaction holds at most 32 changed bitmap blocks. A write of up to 64 KiB needs a few. Removing a file takes several transactions: the first removes its name and turns its inode into an orphan, and the following ones free its chunks from the last, as many as fit, and drop the orphan. An interrupted removal leaves an orphan that the next mutation finishes before its own work. Removal may use 64 reserved blocks, so that a full volume can always free space.

## Checking

`Volume::check` walks the committed generation. It verifies every node's seal, level and key order; every inode's directory entry, every entry's inode and the name hash; every chunk's extents and each data block's checksum; that no chunk lies beyond a file's end; that each file's charge equals its blocks; that the quota records' usage equals the files' charges; the inode count; and that the bitmap marks exactly as many blocks as the tree references. It reports each referenced block to a visitor, so tests also check that no block is referenced twice and that every one is marked. Reads verify each data block's checksum.

## Migration

`v2::migrate` copies a version-1 volume below the root of a freshly formatted version-2 volume, depth first with a bounded stack, in 4 KiB writes. The copies are owned by the system. A name that already exists is refused. Tools and the kernel use it in Milestone 127.

## Limits

- **Volume.** 2^64 blocks are addressable. The 64 TiB ceiling needs 2^34. Allocation scans bitmap blocks from a hint, so on a large, nearly full volume it may read many; a summary of free blocks per region is left for when measurements need it. `Sectors` adapts a 512-byte-sector `BlockDevice`. Its sector addresses were 32-bit, up to 2 TiB, until [ADR 0127](0127-volume-v2-mount.md) widened the interface.
- **Files.** Up to 2^62 bytes, written without gaps: a write starts at most at the file's end.
- **Identities.** 2^64 − 2. The tests create thousands of files, not 2^32: the limit follows from the key and value sizes.
- **Names.** Those of the version-1 VFS. Up to 255 names in one directory may share a 56-bit hash; [ADR 0127](0127-volume-v2-mount.md) reserved the last offset of each hash so that a directory cursor never overflows.
- **Memory.** A volume keeps a path of eight nodes and up to 32 bitmap blocks in place, about 300 KiB, and no heap.

## Alternatives

- **Extend version 1.** Its fixed catalog, 16-bit pointers and 512-byte metadata would each need replacing; the result would be a new format behind the old name.
- **A log of changes.** A journal makes small updates cheaper, but replay is a second path to verify, and copy-on-write already gives atomic commits with the same two-superblock scheme as version 1.
- **A tree per directory and per file.** Separate trees limit a large directory's effect on others but multiply roots to commit. One tree with typed keys keeps a commit to one root.
- **A free-space tree.** It scales to sparse use better than a bitmap but changes on every allocation inside the tree being changed. Two bitmap regions with a per-transaction bound are simpler to make crash-safe.
- **Per-block pointers instead of extents.** They are simpler, but a 64 KiB chunk would take 16 eight-byte pointers. Runs keep contiguous chunks to one extent.

## Threat model

- **A damaged or forged volume.** Every metadata block is sealed and checked when read, data blocks are checked against their chunk's sums, and values are bounded before use. A consistent forged tree is still accepted: a volume is trusted not to lie about ownership, as in version 1.
- **Interrupted writes.** A power loss at any block write, including a torn block, leaves the generation before or after the operation, which the tests check at every write of a workload.
- **A tenant filling the disk.** Without item 13 any owner may fill it, but the reserve lets the system always remove files. Each file's charge and its owner's quota record are kept from the start.
- **Out of scope.** Encryption, authentication of the volume's contents, and concurrent writers. One writer owns a volume.

## Acceptance tests

Host tests in `tests/tests/volume_v2.rs`:

- `files_and_directories_round_trip` covers creation, names, writes across chunks, overwrites, reads, renaming across directories, cycles, removal, quota records and reopening.
- `random_operations_match_a_model` runs 1500 random creates, writes and removals against an in-memory model and reopens.
- `an_interrupted_write_leaves_the_state_before_or_after` fails each block write of an eleven-step workload in turn, whole and torn after four of eight sectors, and requires the state before or after the failing step, a clean check and a working volume.
- `a_volume_fills_its_device_with_many_files_and_empties_again` fills a 32 MiB volume with files until it is full, reads them back and removes them all.
- `a_64_tib_volume_uses_its_last_blocks` formats a sparse 64 TiB volume, the ceiling, and writes, checks and reads 96 KiB in its last bitmap block, above block 2^33.
- `a_large_removal_takes_several_transactions_and_survives_an_interruption` and `an_orphan_left_by_an_interruption_is_reaped` cover removal in batches.
- `a_torn_superblock_falls_back_to_the_previous_generation` and `damaged_data_and_nodes_are_refused` cover damage.
- `a_version_one_volume_migrates` and `sector_devices_address_blocks_within_32_bits` cover migration and the sector adapter.

Mutations of the library are listed in the milestone record.
