# NovaOS

NovaOS is an independent x86_64 operating system written in Rust. It boots through UEFI and switches to kernel-owned page tables and a kernel stack. A separate user ELF supplies the demonstration client and increment service. They run in separate address spaces and communicate through capability-checked mailboxes. The client starts the service asynchronously and can block until the mailbox receives a reply or closes. Boot state and CPU exceptions are reported over COM1.

## Build and run

From the workspace root, use a rustup-managed Cargo installation. The repository selects Rust 1.100.1, rustfmt, Clippy and the x86_64-unknown-none target. Building the kernel requires only this toolchain. Packaging requires GNU mtools. Running requires qemu-system-x86_64 and a matching non-Secure-Boot EDK II code/variables pair. Homebrew QEMU on Apple Silicon includes this pair. On Ubuntu 24.04 the host packages are qemu-system-x86, ovmf and mtools.

| Command | Result |
| --- | --- |
| `cargo xtask build` | Separate `nova-kernel` and `nova-user` release ELFs under `target/x86_64-unknown-none/release/` |
| `cargo xtask image` | Bootable 16 MiB FAT disk at `target/genesis/novaos.img` containing `kernel.elf` and `user.elf` |
| `cargo xtask run` | Build and boot the ordinary image, with COM1 on the terminal. Press Ctrl-A then X to quit QEMU. |
| `cargo xtask check` | Formatting and host/target Clippy checks |
| `cargo xtask test` | Host unit and integration tests plus twenty-one headless UEFI boots |

For a custom firmware location, set both `OVMF_CODE` and `OVMF_VARS`. The runner copies the variable store before boot and uses a snapshot overlay for the disk. Once the Rust toolchain is available, these commands work offline. The UEFI loader and its license ship under `boot/vendor/limine`.

Start with the [architecture](docs/ARCHITECTURE.md), [testing guide](docs/TESTING.md) and [Genesis acceptance record](docs/milestones/001-genesis.md). NovaOS source is licensed under [Apache 2.0](LICENSE). The bundled loader has its [own license](boot/vendor/limine/LICENSE).
