# Milestone 070 — GPT data partition acceptance

The working tree includes Milestones 067 through 069 on baseline `a7541921f297101bc083c4573d82cfd53697805c`. [ADR 0070](../adr/0070-gpt-data-partition.md) specifies selection, mirror recovery and block bounds.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Discover a typed GPT partition using the controller's capacity and mount the existing filesystem at its actual offset. | A Virtio guest writes a file and installs a staged package on a mirrored GPT image. A new Virtio guest compares the ELF byte for byte and launches the package. Both boots report the bounded LBA range. |
| Use a healthy alternate copy and confine writes to the filesystem extent. | Corrupt the primary header and reboot with the same image on ATA. The guest reports the backup table, compares the file, and creates a directory. Host comparisons verify the bytes of both neighboring partitions, GPT metadata and the rest of the disk outside the mounted range. |
| Reject malformed, unsafe or ambiguous tables before writes. | Host tests cover MBR, CRCs, mirror consistency, invalid sizes, overflow and partition overlap. A guest rejects a partition overlap even after both sets of CRCs are recomputed, and the complete backing image stays byte for byte intact. |
| Keep legacy images and host tools working. | Tests mount raw volumes, stage a package on GPT and import the Milestone 066 fixture into a GPT image twice. The source and first published destination remain byte for byte intact. |
| Preserve the project gates and ordinary boot. | `cargo xtask check`, `cargo xtask test`, and `cargo xtask image`. |

## Reproduce

- `cargo test --locked -p nova-tests --test gpt` checks host parsing, recovery and bounds.
- `cargo test --locked -p xtask vfs_disk::tests` checks offline import and retry.
- `cargo xtask test-gpt` runs the four 128 MiB QEMU guests. Their serial logs are `target/genesis/serial-console-vfs-probe.gpt-*.serial`.
- Use `cargo xtask vfs-create PATH --gpt` for an empty image or `cargo xtask vfs-import LEGACY TARGET --gpt` for an import. Mount either with `cargo xtask console --volume PATH`. Use `--volume-ata PATH` for the dedicated ATA transport.

## Observed results

2026-12-04, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The GPT guests used x86_64 UEFI, 128 MiB RAM and one vCPU.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding kernel and user checks passed. |
| Host GPT and offline import | Seven GPT tests passed. All three offline storage tests passed, including repeating the GPT import and comparing the source and destination images byte for byte. |
| Mirrored GPT | The write and reboot guests reported `GPT LBAs 2048-34815 (both tables)`. Reboot printed `Matched 29384 bytes.` and `gpt package persisted`. |
| Backup table on ATA | After the primary header was cleared, the reboot reported `GPT LBAs 2048-34815 (backup table)`, matched the ELF and committed a new directory. The bytes outside the mounted range matched the degraded test image. |
| Overlap with valid CRCs | Both copies had valid header and table CRCs and contained overlapping extents. The guest reported `Gpt(NoValidCopy)` and `InvalidDisk`, and the backing image stayed byte for byte intact. Each dedicated GPT guest exited 59 after `halt`. |
| `cargo xtask test` | Exit 0 with local network access. All 95 host tests and 73 QEMU scenarios passed. Ordinary no-VGA boot exited 0 after the four tasks retired and replies 42 and 118 were recorded. |
| `cargo xtask image` | Exit 0. Built the ordinary EFI image at `target/genesis/novaos.img`. |

## Scope

The parser supports 512-byte sectors, up to 128 entries of 128 bytes and at most 2^32 addressable sectors through the current block interface. The filesystem uses a fixed 16 MiB slice. Running guests leave GPT metadata untouched and retain the layout for the boot session. Live repartitioning, repair tooling, partition selection among multiple NovaOS data entries and block caching remain follow-up work.
