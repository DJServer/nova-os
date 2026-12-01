# Architecture

On QEMU's q35 PC, EDK II opens the fallback EFI executable from a FAT volume. Limine locates kernel.elf, maps its higher-half ELF segments, writes its responses into the request area and invokes the ELF entry point on the bootstrap CPU. No Linux kernel participates.

| Component | Responsibility |
| --- | --- |
| boot | Vendored EFI loader, boot configuration, Limine requests and audited access to the loader's pointer graph |
| abi | Physical memory descriptor, map validation and physical frame allocation |
| hal | x86 port I/O, descriptor tables and TSS, CR3 and stack switch, and exception stubs |
| kernel | Entry, frame ownership, page-table layout, scoped frame mapping and fatal exception diagnostics |
| tools/xtask | Host-side build orchestration, disk packaging and QEMU supervision |
| tests | Integration coverage of memory validation and frame allocation from a consumer crate |

The linker separates loader-writable requests, executable text, read-only constants and writable kernel data. The kernel uses Limine's direct map to initialize page-table frames. It then switches to a kernel-owned stack and a root that maps the image and a private alias of the scratch window's leaf table, with a deliberate gap below the double-fault stack. The allocator moves into the new address space together with its kernel-owned memory map. CPU exception vectors use the kernel's GDT and IDT. The TSS supplies the double-fault stack through IST1. Every path terminates on the bootstrap CPU with maskable interrupts disabled.

The microkernel design and implementation boundary are recorded in [ADR 0001](adr/0001-kernel-architecture.md). The boot protocol and toolchain pins are recorded in [ADR 0002](adr/0002-boot-protocol.md) and [ADR 0003](adr/0003-language-and-toolchain.md). See [ADR 0004](adr/0004-physical-frame-ownership.md), [ADR 0005](adr/0005-kernel-address-space.md), [ADR 0006](adr/0006-frame-window.md) and [ADR 0007](adr/0007-double-fault-stack.md) for memory ownership, address-space policy, temporary mappings and the double-fault stack.

The ring-three bootstrap maps one linked payload and its stack through a user-permitted paging branch. A single terminal gate returns control to the kernel stack. See [ADR 0008](adr/0008-user-mode-bootstrap.md) for the execution and isolation boundary.
