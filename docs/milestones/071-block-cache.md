# Milestone 071 — /data block cache acceptance

The implementation builds on `review/070-fixes` at `97fe5494e577a3792866dd2c8f225ffa04a8ae68`. [ADR 0071](../adr/0071-block-cache.md) records ownership, ordering, and the cache limit.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Serve repeated reads from a bounded in-memory cache. | Host tests verify hits across bindings, tag replacement and extent boundaries. A Virtio GPT guest reads the same registry file through two shell sessions. Read hits increase and misses stay fixed during the second read. The read-only workload leaves the complete disk image byte for byte intact. |
| Preserve the existing write and flush contract. | Host tests verify that even repeated writes to one cached sector reach the device. After a successful write, reads observe the acknowledged value. The GPT and VFS suites check ordinary writes and recovery after reboot. |
| Recover after ambiguous I/O failure. | Host tests verify full invalidation after a read timeout or failed flush. A copy-on-write test fails the final root acknowledgement both before and after durable publication. Reopen selects the corresponding complete catalog. The Virtio error guest verifies that a failed flush is counted and that the operation can be retried. |
| Preserve normal build and boot. | `cargo xtask check`, `cargo xtask test`, and `cargo xtask image`. |

## Reproduce

- `cargo test --locked -p nova-tests --test block_cache --test data_vfs` runs the focused host tests.
- `cargo xtask test-block-cache` runs the GPT cache scenario and writes `target/genesis/serial-console-vfs-probe.block-cache.serial`.
- `cargo xtask test-vfs-data` includes the Virtio flush-failure and read-only scenarios.
- At the boot console of a guest with a writable data-volume image, use `block-cache` to inspect the cumulative counters.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. Storage guests used x86_64 UEFI on Q35 with TCG, 128 MiB RAM and one vCPU.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding kernel and user checks passed. |
| Focused host tests | Exit 0. All 10 block cache and data VFS tests passed, including both outcomes of a lost root acknowledgement. |
| `cargo xtask test-block-cache` | Exit 0. The Virtio GPT guest exited 59 after `halt`. Both shell sessions read 4096 bytes. The first read reported 500 hits and 36 misses. The second added 536 hits and zero misses. There were no writes or errors and the backing bytes matched the original image. |
| `cargo xtask test-vfs-data` | Exit 0. All six guests exited 59. The injected Virtio flush failure returned `Device`. A subsequent lookup returned `NotFound` and the retry succeeded. The boot console recorded one error in 27 write attempts. The read-only reboot saw the new directory and left the image intact. |
| `cargo xtask test` | Exit 0 with local network access. All 103 host tests and 74 QEMU scenarios passed. Ordinary no-VGA boot exited 0 after the four tasks retired and the replies 42 and 118 were recorded. |
| `cargo xtask image` | Exit 0. Built the ordinary EFI image at `target/genesis/novaos.img`. |

## Scope

The cache is limited to a single boot-selected volume and uses 64 KiB of payload, plus its tags and counters. The scenario measures sector requests, without measuring elapsed time or throughput. The on-disk format is unchanged. Automatic package-source reclamation is the next storage milestone.
