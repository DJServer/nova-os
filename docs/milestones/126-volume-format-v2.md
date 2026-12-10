# Milestone 126 — Volume format version 2 acceptance

Built on `main` at `f8a3414`. [ADR 0126](../adr/0126-volume-format-v2.md) defines volume format version 2 for the ceiling of [ADR 0098](../adr/0098-target-server-profile.md) as a host-tested library, the first half of roadmap item 11:

- `nova_abi::storage::v2` formats, opens, checks and changes volumes of 4 KiB blocks with 64-bit addresses, with one copy-on-write B+-tree of inodes, directory entries, file chunks as extents, quota records and orphans.
- Every inode records its owning domain and the data blocks charged to it, and each owner's quota record keeps its usage.
- `v2::migrate` copies a version-1 volume into a version-2 volume.

Milestone 127 mounts it in the kernel and tools over a 64-bit block interface and accepts it in QEMU.

## Criteria

| Criterion | Evidence |
| --- | --- |
| 64-bit block addresses at the ceiling. | A sparse 64 TiB volume, 2^34 blocks, was formatted and checked, and a file's 24 blocks were written, checked and read back at blocks 17,179,843,667 to 17,179,843,691, in its last bitmap block. |
| Extents and a catalog indexed by a tree. | Chunks hold extents with a checksum per block. Inodes, names and chunks are items of one B+-tree. The model test ran 1500 random operations on two directories and matched the model before and after reopening. |
| An owning domain and room for quotas in every record. | Each inode holds its owner and charge, and the checker requires the quota records' usage to equal the files' charges after every test. Removal returned each owner's usage to zero. |
| A volume that fills its device with many files. | A 32 MiB volume took 7,603 files of 3,000 bytes in 39 directories until it refused with `Full`, with 69 blocks left for the 64-block removal reserve. Every file read back. All were then removed, and the free count returned to that of the empty volume. |
| Recovery after interrupted writes. | Each of the 100 block writes of an eleven-step workload failed in turn, whole and torn after four of eight sectors: 200 interruptions. Each reopened to the state before or after the failing step, checked clean, finished any interrupted removal and accepted new writes. |
| Migration of version-1 volumes. | A version-1 volume with nested directories, an empty directory and a 40,000-byte file migrated with identical contents; a second migration into the same volume was refused. |

## Reproduce

- `cargo test --locked --test volume_v2`. The `nova-abi` and `nova-tests` packages are built at `opt-level = 2` in the dev profile so that these tests take seconds.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-10, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4 for the existing guests.

| Check | Result |
| --- | --- |
| `cargo test --locked --test volume_v2` | 11 passed in 16 to 17 s. |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0: 284 host tests in 36 suites passed, and every QEMU guest passed, ending with the ordinary image's acceptance. The run preceded the final change of one test, from a 16 TiB to a 64 TiB volume, which passed alone. |
| `cargo xtask image` | Exit 0. |

Mutations of the library, each run against the whole test file:

| Mutation | Result |
| --- | --- |
| The commit does not copy the previous transaction's bitmap blocks to the alternate region. | Caught. |
| Every node is rewritten in place. | Caught. |
| A block the committed generation uses is reusable once freed. | Caught. |
| Data checksums are not checked. | Caught. |
| Opening prefers the older superblock. | Caught. |
| An internal node's child search is off by one. | Caught. |
| Orphans are not reaped after opening. | Caught. |
| Writes do not charge the owner. | Caught. |
| Nodes read are not verified. | Caught. |

## Findings

- A transaction holds at most 32 changed bitmap blocks, of 127.5 MiB of data blocks each. Removing a file spread over 40 bitmap blocks took three transactions: the name, then two batches of chunks.
- Allocation scans bitmap blocks from a hint. On the 64 TiB volume this was instant because the hint was given; a nearly full large volume may read many bitmap blocks per allocation. No free-space summary is kept yet.
- The library uses about 300 KiB of fixed buffers per open volume, so host tests run it on threads with larger stacks. The kernel will need to keep the volume in its own memory, not on a task stack.
- A test helper restored mutated sources with their old modification time, so Cargo once kept a mutated build. The mutation script now touches restored files.

## Scope

The library is not used yet by the kernel, the VFS service or the tools: the volume mounted at `/data` is still version 1. Owners' quotas are kept, not enforced; enforcement is item 13. Path lengths across renames and open handles are checked by the VFS, as for version 1, in Milestone 127. The 2^32-file target follows from the key sizes and was not exercised.
