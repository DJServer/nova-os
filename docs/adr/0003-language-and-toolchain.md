# 0003. Use stable Rust with the freestanding x86_64 target

**Status** Accepted.

**Decision.** Pin Rust 1.100.1 with the distributed x86_64-unknown-none core library and bundled linker. Use Rust 2024, a single workspace and locked Cargo resolution. There are no registry crates. Assembly is confined to hardware instructions and loader-visible records. Host utilities and host tests use std. The target kernel uses core.

**Rationale.** The built-in target cross-compiles from Apple Silicon and Linux. Stable inline/global assembly and an explicit linker script suffice for the supported handoff. A custom target specification and building the standard library from source would increase maintenance.

**Reproduction boundary.** The disk recipe fixes entry order, FAT serial, time zone and source date. The ELF, EFI and disk can be hashed independently. The acceptance record identifies the locally verified host tool versions. QEMU, OVMF and the CI distribution packages are host prerequisites; their builds are not vendored. A byte-identical result across different host tool versions remains to be established.
