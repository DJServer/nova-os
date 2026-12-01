# Milestone 001 — Genesis

**Local acceptance, 2026-12-01.** The production x86_64 ELF booted from a 16 MiB FAT disk in QEMU through EDK II and Limine. After the serial report, the QEMU monitor showed CPU 0 at CPL 0, HLT=1, with IF clear. The operator then quit the ordinary VM.

## Environment and dependencies

The starting repository contained Git metadata and IDE settings. The host was macOS 27.2.1 on arm64. Rust and Cargo 1.100.1 were initially available through the stable alias, with aarch64-apple-darwin and x86_64-unknown-none installed. rustfmt, Clippy, rust-src and LLVM tools were present. rustc reported LLVM 23.1.5. Homebrew LLVM was 23.1.6, Apple clang was 21.0.0 and Apple Git was 2.54.0.

QEMU 11.1.4, GNU mtools 4.0.50 and Homebrew's edk2-x86_64-code.fd / edk2-i386-vars.fd pair were already installed. Limine was acquired from its pinned upstream release. Rustup installed the numerically named 1.100.1 toolchain so the checked-in override resolves without relying on the moving stable alias. The x86_64-unknown-uefi Rust target and standalone ld.lld command were absent and unnecessary. No third-party Cargo crates or additional Homebrew packages were required.

## Acceptance evidence

All five xtask commands ran locally. Formatting and host/target Clippy completed with no warnings. One host unit test and one consumer integration test passed. The smoke harness booted the same ELF at two RAM sizes and a separate panic build. The following lines were extracted from COM1 after firmware disk selection.

| Boot | RAM | Descriptors | Usable bytes | Observation |
| --- | ---: | ---: | ---: | --- |
| Ordinary | 128 MiB | 42 | 126681088 | Halt observed in monitor |
| Smoke | 128 MiB | 42 | 126681088 | Exit 33 |
| Smoke | 256 MiB | 42 | 260898816 | Exit 33 |
| Panic probe | 128 MiB | 42 | 126681088 | Exit 35 |

```text
NovaOS 0.1.0 x86_64
Memory map: 42 entries, 126681088 usable bytes
PANIC: panicked at kernel/src/main.rs:20:5:
Genesis panic probe
```

The last two lines are specific to the panic build. The normal ELF and disk matched a clean build in a second directory on the same host, byte for byte by SHA-256.

| Artifact | SHA-256 |
| --- | --- |
| Production ELF | c6f8bbd5c044e357555d648eee942201600690ae3774c33eb92532a212e49388 |
| Production FAT image | 57b1357827cd287936a3569edb39ed5e6689c7c219176249abfb9ea245018147 |

## Limitations and next milestone

The Linux Actions workflow is configured. Remote CI execution is unverified; the local repository had no Git remote. Cross-host binary identity, physical hardware, Secure Boot and performance have not been evaluated. All measurements above concern memory capacity.

A trusted loader and its mappings, one CPU, masked interrupts and a legacy COM1 UART are explicit prerequisites. Input checks bound traversal to 4096 descriptors; the kernel has no exception recovery for a malicious or unmapped loader pointer. Bootloader-owned pages remain reserved throughout execution. Genesis supplies no allocator, capability table, IPC service, scheduler or userspace.

For milestone 002, specify physical frame ownership, reserve all live loader and kernel regions, and test a frame allocator against fragmented, exhausted and malformed maps. Extend emulator tests before reclaiming loader memory or switching page tables. Defer capability representation and syscall numbering until a protection-domain client exists.
