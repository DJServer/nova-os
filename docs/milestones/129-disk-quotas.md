# Milestone 129 — Disk space guarantees and quotas acceptance

Built on `main` at `c515c3b` and rebased onto `90e39d4`, which changed only the desktop launcher; after the rebase `cargo xtask check`, `test-disk-quotas`, `test-desktop-apps` and the keyboard and display host tests passed again. [ADR 0129](../adr/0129-disk-quotas.md) completes roadmap item 13:

- A version-2 volume enforces each owner's block and record limits.
- An allocation for one owner leaves every other owner's unused guarantee free, with 32 blocks of margin for tree nodes.
- `TASK_DOMAIN_DISK` sets a tenant's quota, and `TASK_DOMAIN_DISK_USAGE` reads it.
- Volumes of the first revision are migrated with `vfs-migrate`.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A tenant stops at its limits. | The capped tenant wrote 64 blocks and was refused the 65th as over quota. With its directory, its file and two more, it was refused a fifth record. Its usage read back as 64 of 64 blocks and 4 of 4 records, and the host found the same in its quota record. The host test also checks that a refused write leaves the generation and the file unchanged. |
| A tenant that fills the volume leaves the victim's guarantee writable. | After the capped tenant, the filler wrote until the volume was full: 279 whole blocks, 280 charged. A guarantee of one more block was then refused. The victim's subdomain then wrote all 64 guaranteed blocks. On the host, an owner filled a 4 MiB volume beside a guarantee of 100 blocks, and the victim then wrote all 100. |
| Guarantees are admitted only while they fit. | The supervisor's settings refused: a tenant without a namespace; the victim's subdomain; the filler's nested namespace; the root; a guarantee of records; a guarantee above its limit; an unknown resource; and a guarantee beyond the volume. That is 8 refusals. The host test refuses a guarantee one block larger than what is left, and a limit below the blocks or records held. |
| Failed writes keep the reservations. | The host test fails a 64 KiB write of the guaranteed owner at each of its device writes in turn. After each failure the reservations and the owner's usage were unchanged, and the next attempt succeeded. |
| The volume stays consistent. | `Volume::check` passed after each host test and after the guest run. It checks that each owner's records equal its inodes and that the reservations sum to the superblock's. |
| Earlier version-2 volumes. | A revision-0 volume made by Milestone 128's tools was refused a write as `OldRevision`. `vfs-migrate` copied it to revision 1, which then took the write. The host test migrates a volume with owners and quotas and compares paths, contents, owners and quota records. |

## Reproduce

- Host tests: `cargo test --locked --test volume_v2`, and `cargo test --locked -p xtask migrates`.
- `cargo xtask test-disk-quotas`. The serial log is in `target/genesis/serial-console-domains-probe.disk-quotas.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-10, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB.

| Check | Result |
| --- | --- |
| `cargo xtask test-disk-quotas` | Passed in 37 s with the build. One guest exited 59. The host reported `the filler took 280 blocks, the capped tenant stopped at 64 blocks and 4 records, and the victim wrote its 64 guaranteed blocks; 95 blocks free, 32 reserved.` |
| `cargo test --locked --test volume_v2` | 15 tests passed. |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0: 295 host tests in 36 suites, and every guest, `test-disk-quotas` included. The `FAILED: bind A` line in its log is the expected refusal of `test-namespaces` on a version-1 volume. |
| `cargo xtask image` | Exit 0. |

The 95 free blocks are the removal reserve of 64 blocks and what remains of the victim's 32-block tree margin. The victim's tree nodes used part of that margin, which the superblock still reserves for it, since its guarantee is spent.

Mutations, each run against the `volume_v2` host tests unless named:

| Mutation | Result |
| --- | --- |
| No block limit. | Caught. |
| No record limit. | Caught. |
| The floor ignores reservations. | Caught by the host tests and by `test-disk-quotas`. |
| An owner may not spend its own reservation. | Caught, after the host test wrote the guarantee in 64 KiB transactions. |
| A write allocates without its owner's context. | Caught, after the same change. |
| No admission check. | Caught. |
| A removal keeps the record's charge. | Caught by `check`. |
| No tree margin in a reservation. | Caught. |
| An abort keeps the transaction's reservations. | Caught, after the host test failed a write at each of its device writes. A failure only at the commit let it survive. |
| A limit may be set below the blocks held. | Caught. |
| A quota may be set on a nested namespace. | Caught by `test-disk-quotas`, after the scenario bound a nested namespace inside the filler's. |

## Findings

- **The guarantee test wrote one block per transaction.** A one-block write needs only the blocks of its own reservation, so the first host test let two mutations of the owner's context survive. The test now writes the guarantee in 64 KiB transactions.
- **The nested binding's path.** The scenario first bound the filler's subdomain with a path from the whole volume. The kernel resolved it in the filler's namespace, as ADR 0128 specifies, and created `/tenants/filler/tenants/filler/inner`. The host's record count found it. The scenario now uses `/data/inner`.
- **A partial last block.** The filler's last write may start a block that the volume cannot finish, so its charge may exceed the whole blocks it wrote by one. The host accepts either.

## Scope

- Disk I/O rates are item 14.
- Quotas persist in the volume, but the supervisor sets them again at each boot until the persistent configuration of item 15.
- The system's own writes are not limited.
- Tree nodes are not charged to owners, and a reservation's margin of 32 blocks is a fixed estimate.
