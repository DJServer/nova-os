# NovaOS

NovaOS is an independent x86_64 operating system written in Rust. It boots through UEFI and switches to kernel-owned page tables and a kernel stack. A separate user ELF supplies two demonstration clients and their increment and doubling services. The four tasks have separate address spaces. Each pair uses capability-checked mailboxes, and its client can block until a reply arrives or the mailbox closes. Boot state and CPU exceptions are reported over COM1.

## Build and run

From the workspace root, use a rustup-managed Cargo installation. The repository selects Rust 1.100.1, rustfmt, Clippy and the x86_64-unknown-none target. Building the kernel requires only this toolchain. Packaging requires GNU mtools. Running requires qemu-system-x86_64 and a matching non-Secure-Boot EDK II code/variables pair. Homebrew QEMU on Apple Silicon includes this pair. On Ubuntu 24.04 the host packages are qemu-system-x86, ovmf and mtools.

| Command | Result |
| --- | --- |
| `cargo xtask build` | Separate `nova-kernel`, `nova-user` and `nova-hello` ELFs under `target/x86_64-unknown-none/release/` |
| `cargo xtask image` | Bootable 16 MiB FAT disk at `target/genesis/novaos.img` containing `kernel.elf` and `user.elf` |
| `cargo xtask run` | Build and boot the ordinary image, with COM1 on the terminal. Press Ctrl-A then X to quit QEMU. |
| `cargo xtask console` | Boot to the interactive `nova>` prompt. Type `run init` to see a worker restart and use a fresh IPC channel, `run launcher` to start and wait for `hello` or `help` for all commands. |
| `cargo xtask check` | Formatting and host/target Clippy checks |
| `cargo xtask test` | Host unit and integration tests plus twenty-seven headless UEFI boots |
| `cargo xtask release` | Checked production boot and deterministic ZIP with SHA-256 manifests. Uses Python 3. |

For a custom firmware location, set both `OVMF_CODE` and `OVMF_VARS`. The runner copies the variable store before boot and uses a snapshot overlay for the disk. Once the Rust toolchain is available, these commands work offline. The UEFI loader and its license ship under `boot/vendor/limine`.

Start with the [architecture](docs/ARCHITECTURE.md), [testing guide](docs/TESTING.md), [Genesis acceptance record](docs/milestones/001-genesis.md) and [first prototype acceptance guide](docs/milestones/016-prototype.md). NovaOS source is licensed under [Apache 2.0](LICENSE). The bundled loader has its [own license](boot/vendor/limine/LICENSE).
