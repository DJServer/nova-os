# Milestone 068 — Writable data VFS acceptance

The Milestone 067 working tree and the Milestone 066 storage implementation at `a7541921f297101bc083c4573d82cfd53697805c` form the implementation baseline. See [ADR 0068](../adr/0068-writable-data-vfs.md) and the [data volume format](../specifications/VFS-DATA.md).

## Criteria

| Criterion | Evidence |
| --- | --- |
| Create nested directories, copy a binary larger than 4 KiB, rename it atomically, and read the exact bytes after reboot. | `cargo xtask test-vfs-data` mounts both controllers and compares a boot ELF against the saved file before and after damaging the newest catalog. |
| Enforce write grants, mount boundaries, directory validity and quotas. | The data guest checks unauthorized write, nonempty deletion and cross-mount rename. Host tests exercise cycles, identity, buffer limits, a full disk, large binary files and reclamation. |
| Preserve the active snapshot on a failure and allow a safe retry. | Host tests cut every sector write during a range mutation and simulate a lost commit acknowledgement. The package host test cuts staging and registry publication. |
| Import the frozen Milestone 066 source, verify contents and dependencies, and recover the previous registry. | Host tests compare source bytes after repeated import, inspect the activated packages and damage the current snapshot. Bad input and an unrelated existing image are refused. |
| Install more than four packages, retain an old dependency source, and recover from a damaged package registry. | `cargo xtask test-vfs-packages` verifies the signed repository, keeps five installed packages, launches the app after reboot and retries the transaction after recovery. |
| Preserve the boot RAMFS, legacy disk and installed-package interfaces. | `cargo xtask check`, `cargo xtask test`, and `cargo xtask image`. The full suite includes ordinary boot and both package backends. |

## Reproduce

- `cargo test --locked -p nova-tests --test vfs --test data_vfs --test legacy_066` verifies handles, disk transactions and the legacy source format.
- `cargo test --locked -p xtask vfs_disk::tests` exercises the same importer used by `cargo xtask vfs-import` against the frozen Milestone 066 fixture.
- `cargo xtask test-vfs-data` runs the writable-volume guests. The boot image's `.vfs-data-write.serial`, `.vfs-data-reboot.serial` and `.vfs-data-recovery.serial` logs are under `target/genesis`.
- `cargo xtask test-vfs-packages` runs the signed repository locally and accepts connections from the QEMU guests. The `.vfs-repository.serial`, `.vfs-repository-reboot.serial` and `.vfs-repository-recovery.serial` logs are under `target/genesis`.

## Observed results

2026-12-04, macOS arm64 host, Rust 1.100.1, QEMU 11.1.4 and x86_64 UEFI guests.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding check matrix passed. |
| `cargo xtask test` | Exit 0 with access to the local network fixtures. All 81 host tests and 66 QEMU scenarios passed. The six writable-volume guests exited 59. The ordinary no-VGA guest exited 0 after completing all four tasks and replying with 42 and 118. |
| Data write, reboot and recovery | Both reboots printed `Matched 29384 bytes.` for the ELF. The expected paths changed after the latest catalog was damaged. The guest rejected the ungranted mutation, system-path removal, nonempty directory removal and cross-mount move. |
| Signed package install and reboot | The guest listed `base 1.10.0`, `extra-a 1.0.0`, `extra-b 1.0.0`, `app 1.0.0` and `helper 1.0.0`. The rebooted app printed `dependencies ready`. |
| Package recovery and retry | The guest recovered `base 1.0.0` and both extra packages after the newest registry was damaged. The signed retry printed `Repository: installed app 1.0.0.` and restored the five-package listing. |
| Milestone 066 import | Both host migration tests passed. Repeated import preserved both the source and the activated target byte for byte. The imported registry fell back from base 2.0.0 to 1.0.0 and still satisfied the app dependency. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The implementation uses fixed-size ATA volumes in QEMU. Each volume offers 64 path records, 16 registered packages and at most four changed packages per authenticated guest transaction. The new package namespace supports explicit offline reclamation. The legacy disk remains an independent compatibility backend.
