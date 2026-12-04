# Milestone 067 — Boot VFS acceptance

Baseline `a7541921f297101bc083c4573d82cfd53697805c` completed repository dependency installation in Milestone 066. The boot VFS adds a separate read-only entry point for applications through [task-control operations 35–38](../specifications/ABI.md). [ADR 0067](../adr/0067-boot-vfs.md) records the implemented access model and the contracts for the writable volume, source import and package publication.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Mount RF1 and RF2 at `/boot` and enumerate the synthetic root and the archive in deterministic order. | Host VFS tests and the boot-VFS guest |
| Read binary files in bounded chunks with independent offsets, preserve output tails, and report EOF and directory-buffer exhaustion predictably. | Host tests compare 70,003 bytes and test repeated EOF and retry after a short directory buffer. The guest compares the byte count against its input ELF. |
| Reject invalid paths, wrong node types and write access. Isolate handles by owner, enforce quotas and reject stale IDs after close or task retirement. | Host tests cover the handle table and path model. The guest verifies invalid path, wrong node type, and missing path errors at the ABI. |
| Read a Milestone 066 disk without modification and preserve the complete recovered object inventory. | Frozen fixture tests verify the note, two text files, all four binary slots and both registered package versions and dependency metadata. The fallback test damages the newest note, FS4 payload and PR2 registry, then verifies the preceding state. |
| Keep the existing shell, data disk and package workflows. | Existing `cargo xtask test` coverage, including storage, package and guest repository scenarios. |

## Reproduce

- `cargo test --locked -p nova-tests --test vfs --test legacy_066` exercises the host contracts directly.
- `cargo xtask test-vfs` boots a 128 MiB x86_64 UEFI guest in QEMU with the regular shell and the standalone file utility. Its serial log is `target/genesis/serial-console-vfs-probe.vfs-boot-mount.serial`.
- `cargo xtask check` and `cargo xtask test` run the project gates. The latter includes the boot-VFS guest and the existing regressions.
- To try the commands interactively, run `cargo xtask build`, copy `target/x86_64-unknown-none/release/nova-fs` to `target/genesis/fs.elf` and pass that ELF to `cargo xtask console target/genesis/fs.elf`. In the guest enter `run shell`, then `run fs.elf vfs-ls /`, `run fs.elf vfs-ls /boot` or `run fs.elf vfs-size /boot/fs.elf`.

The reconstructed 4 MiB legacy image has SHA-256 `15553307d2c08345843082a020506e82def4272ae458a8af7926f29783ac8fdb`.

## Observed results

2026-12-04, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The QEMU guest runs x86_64 UEFI.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Workspace formatting, host Clippy and the freestanding kernel and user build matrix passed. |
| `cargo xtask test-vfs` | Exit 0. QEMU exited 59 after `halt`. The shell child listed `boot`, then `shell.elf`, `hello.elf` and `fs.elf`. Two launches each read 21,184 bytes. The three negative requests returned `InvalidPath`, `IsDirectory` and `NotFound`. |
| `cargo xtask test` | Exit 0 on the run with loopback access. All 73 host tests and 60 QEMU scenarios passed. The storage and repository dependency guests exited 59. The dependency reboot launched `app` and printed `dependencies ready`. |
| Ordinary no-VGA boot from `cargo xtask test` | QEMU exited 0 after the monitor quit. COM1 reported `Framebuffer: unavailable`; the four tasks retired after replies 42 and 118, and the monitor showed CPL 0, HLT set and IF clear. |
| `cargo xtask image` | Exit 0. The ordinary EFI image was built at `target/genesis/novaos.img`. |

The first full run in the restricted environment exited 1 after 39 guest runs because its HTTPS fixture could not bind a loopback socket. The successful full run is recorded in `target/genesis/m067-test-loopback.log`. Ordinary boot evidence is in `target/genesis/serial-only.serial` and `target/genesis/serial-only.monitor`.

## Scope

The new VFS exposes the boot archive and a synthetic root. Writable directories, disk-backed files and seek are follow-up work. The fixture demonstrates reading and fallback on the legacy format. Importing into a new volume, activating it, and removing the four-slot package limit require the next storage slices.
