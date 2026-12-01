# Architecture

On QEMU's q35 PC, EDK II opens the fallback EFI executable from a FAT volume. Limine locates kernel.elf, maps its higher-half ELF segments, writes its responses into the request area and invokes the ELF entry point on the bootstrap CPU. No Linux kernel participates.

| Component | Responsibility |
| --- | --- |
| boot | Vendored EFI loader, boot configuration, Limine requests and audited access to the loader's pointer graph |
| abi | Physical memory descriptor, map validation and physical frame allocation |
| hal | x86 port I/O, polling COM1, CPU halt and emulator test termination |
| kernel | Entry, ownership of the memory map and frame allocator, diagnostics and panic policy |
| tools/xtask | Host-side build orchestration, disk packaging and QEMU supervision |
| tests | Integration coverage of memory validation and frame allocation from a consumer crate |

The linker keeps loader-writable requests, executable text, read-only constants and writable kernel data in separate load segments. Boot owns the only loader-mutated symbols. After handoff the kernel reads them without mutation. The UART writer lives on the entry stack. Every path terminates on the bootstrap CPU, with no heap, interrupt handlers or global software locks.

The microkernel design and implementation boundary are recorded in [ADR 0001](adr/0001-kernel-architecture.md). The boot protocol and toolchain pins are recorded in [ADR 0002](adr/0002-boot-protocol.md) and [ADR 0003](adr/0003-language-and-toolchain.md). See [ADR 0004](adr/0004-physical-frame-ownership.md) for the memory ownership model.
