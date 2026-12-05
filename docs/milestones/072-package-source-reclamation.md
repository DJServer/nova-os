# Milestone 072 — Package source reclamation acceptance

Built on `main` at `221168fd1bacbe48a450bb26c7039a1bb73fa698`. [ADR 0072](../adr/0072-package-source-reclamation.md) defines the lifetime of package sources.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Reclaim an old source once both recoverable registry generations stop referencing it. | A Virtio guest installs version 1 and updates through versions 2 and 3. Version 1 remains readable after the first update. The second update frees its inode and measured data and map sectors. |
| Keep the surviving recovery generation and separately staged files. | Reboot preserves version 2's source and an unrelated staged ELF. Version 3 is listed and runs. A host test also keeps a never-registered package and validates fallback from a corrupt newest filesystem root. |
| Publish the registry and retire source files atomically. | Host tests fail every write of a publication that retires a source. They also fail the acknowledgement after the final root reaches disk. The selected catalog always pairs the corresponding registry with the expected files and capacity. |
| Respect live VFS handles. | A host test holds the retiring source open through the guard and verifies that the transaction returns busy before any writes. The same operation succeeds when the guard is released. |
| Preserve package installation and boot. | `cargo xtask check`, `cargo xtask test`, and `cargo xtask image`. |

## Reproduce

- `cargo test --locked -p nova-tests --test data_vfs` checks transaction and recovery behavior.
- `cargo xtask test-package-reclamation` runs the Virtio live and reboot cases. Serial logs are `target/genesis/serial-console-vfs-probe.reclaim-live.serial` and `target/genesis/serial-console-vfs-probe.reclaim-reboot.serial`.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The dedicated guests used x86_64 UEFI on Q35 with TCG, 128 MiB RAM and one vCPU.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding kernel and user checks passed. |
| Focused data VFS tests | Exit 0, eight tests passed. The reclamation test covers every interrupted write, a lost acknowledgement after the final root write, a busy source and fallback from a damaged newest root. |
| `cargo xtask test-package-reclamation` | Exit 0. Both guests exited 59 after `halt`. Version 1 was readable after updating to version 2. Updating to version 3 freed 35 sectors and one inode. After reboot, the guest saw version 2's file and the staged ELF, and version 3 printed `package preserved`. |
| `cargo xtask test` | Exit 0 with local network access. All 104 host tests and 76 QEMU scenarios passed. Ordinary no-VGA boot exited 0 after the four tasks retired and replies 42 and 118 were recorded. |
| `cargo xtask image` | Exit 0. Built the ordinary EFI image at `target/genesis/novaos.img`. |

## Scope

Reclamation handles verified sources retired by a guest package registry update. Abandoned staging files remain available for manual cleanup. Space for the incoming files and copy-on-write registry metadata must be available before publication.
