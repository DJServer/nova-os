# Milestone 127 — Mounting volume format version 2 acceptance

Built on `main` at `5fe98e3`. [ADR 0127](../adr/0127-volume-v2-mount.md) completes roadmap item 11:

- The block interface, extents, the sector cache, GPT and the Virtio-blk driver use 64-bit sector numbers.
- The kernel mounts a version-1 or version-2 volume at `/data` through one wrapper, and serves the VFS, packages and desktop settings from either.
- `cargo xtask vfs-create --v2` and `cargo xtask vfs-migrate` create and migrate version-2 volumes.

## Criteria

| Criterion | Evidence |
| --- | --- |
| 64-bit block addresses end to end. | Host tests find a GPT data partition above sector 2^32 on a disk of 2^33 + 4096 sectors, with the protective MBR saturated. They also build a Virtio-blk request for sector 2^33 + 5. In the guests a 64 MiB version-2 volume mounted over Virtio-blk and ATA. QEMU disks beyond 2 TiB were not booted. |
| Version 1 volumes migrate. | A guest wrote a file to a version-1 volume. `vfs-migrate` copied the volume to 64 MiB and compared every path and file before publishing it. The guest then read the file back through version 2. The xtask test migrated the Milestone 066 import, raw and GPT, with its package registry readable through version 2. |
| A volume beyond version 1's limits in the kernel. | Guests created 100 files in one directory, beyond version 1's 64 records, and wrote and read a 614,400-byte file, beyond its 504 KiB. The files survived a reboot over ATA. The host's full check of the volume then found 102 files, 5 directories and no orphans. |
| Recovery after an interrupted write. | The host zeroed the newest superblock, generation 1413. The next guest mounted generation 1412 without the last directory, read the other files, and created the directory again. The host check then passed. Host tests interrupt every write of a combined write and removal. |
| Package state on version 2. | `test-package-reclamation` installed and updated packages on a version-2 volume. The guest reclaimed the displaced source with the registry update. The host check found exactly its 5 data blocks freed, 21 to 16. |

## Reproduce

- Host tests: `cargo test --locked --test volume_v2 --test gpt --test virtio_block --test data_vfs` and `cargo test --locked -p xtask`.
- `cargo xtask test-volume-v2` and `cargo xtask test-package-reclamation`. Serial logs are in `target/genesis/serial-console-vfs-probe.volume-*.serial` and `target/genesis/serial-console-vfs-probe.reclaim-*.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-10, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB.

| Check | Result |
| --- | --- |
| `cargo xtask test-volume-v2` | Passed in 24 s: four guests, each exiting 59. |
| `cargo xtask test-package-reclamation` | Passed on both formats in 24 s. |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | The first run exited 1. The domain SMP guest's wake check failed, with 39 wakes by APs against 79 PIT ticks where it requires more than half. That check is a timing heuristic outside storage, and three separate runs of `cargo xtask test-domains` passed. The second full run exited 0: 290 host tests in 36 suites, and every guest, the version-2 and reclamation guests included. |
| `cargo xtask image` | Exit 0. |

Mutations, each run against the named tests:

| Mutation | Tests | Result |
| --- | --- | --- |
| Discovery gives a version-2 volume version 1's 16 MiB extent. | Host tests | Caught. |
| The wrapper's directory cursor omits the plus one. | `test-volume-v2` | Caught. |
| Version 2 does not check a new path's length. | `volume_v2` | Caught. |
| Version 2 does not check paths below a moved directory. | `volume_v2` | Caught. |
| `write_and_remove` keeps the sources it should remove. | `test-package-reclamation` | Caught. |
| The protective MBR's size truncates instead of saturating. | `gpt` | Caught after the test's disk size changed. A disk of 2^33 sectors truncates to the saturated value by chance. |
| The kernel opens a version-2 volume with version 1's sector count. | `test-volume-v2` | Caught. |
| Virtio-blk requests keep only a sector's low 32 bits. | `virtio_block` | Caught. |

## Findings

- The first recovery check assumed that removing a file was the last transaction. Removal names the file and frees its data in further transactions, so the previous generation already lacked the name. The check now ends on a single-transaction operation.
- The 600 KiB file took 1,200 VFS writes of 512 bytes, each its own transaction. The volume reached generation 1,413 in the test.
- `cargo xtask check` does not build the kernel with the probe features. One type error in the Virtio-blk driver and a lifetime error in the package path first showed in the guest build.
- The ATA driver still uses 28-bit LBAs.
- The domain SMP guest's wake ratio check failed once under load on this host and passed in four further runs. It is timing-sensitive on TCG.

## Scope

New records are owned by the system until item 12 gives tenants persistent identities. Quotas are kept, not enforced, until item 13. The reference server's controller and a boot from a disk beyond 2 TiB wait for item 16.
