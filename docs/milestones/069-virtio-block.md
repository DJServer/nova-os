# Milestone 069 — Virtio block device acceptance

The working tree includes Milestones 067 and 068 on baseline `a7541921f297101bc083c4573d82cfd53697805c`. [ADR 0069](../adr/0069-virtio-block.md) describes device selection, queue ownership and durability.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Use Virtio-blk through normal `--volume` attachment, while retaining ATA. | Guest serial reports the PCI block device, capacity and mode. A Virtio write is readable after a Virtio reboot and a separate ATA reboot. The legacy note device runs alongside the writable disk. |
| Keep durable publication on the normal path and handle device failures. | The reboot after damaging the latest catalog reads the previous file bytes through Virtio. The QEMU backend injects a flush failure, the guest reports a device error without the new directory, and retry succeeds. A read-only boot preserves the backing image byte for byte. |
| Bound DMA and reject unsupported features or malformed queue progress. | Host tests cover feature negotiation, descriptor chains, capacity, PFN range, ring layout and completion wraparound. |
| Keep signed packages usable through the new transport. | Existing repository guests now use Virtio-blk for the writable volume. Check five packages, launch after reboot, rollback and signed retry. The older registry and note workflows run in the full regression. |
| Preserve ordinary boot and the project checks. | `cargo xtask check`, `cargo xtask test` and `cargo xtask image`. |

## Reproduce

- `cargo test --locked -p nova-tests --test virtio_block` runs the host contract tests.
- `cargo xtask test-vfs-data` runs the write, reboot, ATA compatibility, catalog recovery, flush-error and read-only guests.
- `cargo xtask test-vfs-packages` runs the signed package guests with local network access.
- Logs are in `target/genesis`. The data guests use `serial-console-vfs-probe.vfs-data-*.serial` and `serial-console-vfs-probe.virtio-blk-*.serial`. The package guests use `serial-console-repository-probe.vfs-repository*.serial`.

## Observed results

2026-12-04, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The storage guests used x86_64 UEFI, 128 MiB RAM and one vCPU.

| Check | Result |
| --- | --- |
| Virtio and ATA | PCI function `00:02.0` reported 32768 sectors with flush enabled. The Virtio reboot, ATA reboot and Virtio catalog recovery each printed `Matched 29384 bytes.` |
| Injected flush error | The first create returned `Device`. Lookup returned `NotFound`. Repeating the same create succeeded. |
| Read-only disk | The driver reported read-only mode. The guest listed the directory from the previous run, rejected a new create and left the backing image byte for byte intact. |
| Signed packages | The five-package installation ran on Virtio-blk. The rebooted app printed `dependencies ready`. Recovery exposed the previous registry and the signed retry restored the full set. |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding kernel and user check matrix passed. |
| `cargo xtask test` | Exit 0 with local network access. Passed 86 host tests and 69 QEMU scenarios. All six dedicated data guests and three writable-volume package guests exited 59 after `halt`. Ordinary no-VGA boot exited 0 after four tasks retired and replies 42 and 118 were recorded. |
| `cargo xtask image` | Exit 0. Built the ordinary EFI image at `target/genesis/novaos.img`. |

## Scope

One legacy-interface PCI block device, queue zero and one request at a time. The raw 16 MiB volume format is the same on both transports. Modern-only PCI devices, GPT partitions and block caching remain follow-up work.
