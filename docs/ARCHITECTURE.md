# Architecture

On QEMU's q35 PC, EDK II opens the fallback EFI executable from a FAT volume. Limine locates kernel.elf, maps its higher-half ELF segments, writes its responses into the request area and invokes the ELF entry point on the bootstrap CPU. No Linux kernel participates.

| Component | Responsibility |
| --- | --- |
| boot | Vendored EFI loader, boot configuration, Limine requests and audited access to the loader's pointer graph |
| abi | Physical memory descriptor, map validation and physical frame allocation |
| hal | x86 port I/O, descriptor tables and TSS, CR3 and stack switch, and exception stubs |
| kernel | Entry, frame ownership, page-table layout, scoped frame mapping and fatal exception diagnostics |
| user | Separately linked demonstration executable for the client and increment service |
| tools/xtask | Host-side build orchestration, disk packaging and QEMU supervision |
| tests | Integration coverage of memory validation and frame allocation from a consumer crate |

The linker separates loader-writable requests, executable text, read-only constants and writable kernel data. The kernel uses Limine's direct map to initialize page-table frames. It then switches to a kernel-owned stack and a root that maps the image and a private alias of the scratch window's leaf table, with a deliberate gap below the double-fault stack. The allocator moves into the new address space together with its kernel-owned memory map. CPU exception vectors use the kernel's GDT and IDT. The TSS supplies the double-fault stack through IST1. Every path terminates on the bootstrap CPU with maskable interrupts disabled.

The microkernel design and implementation boundary are recorded in [ADR 0001](adr/0001-kernel-architecture.md). The boot protocol and toolchain pins are recorded in [ADR 0002](adr/0002-boot-protocol.md) and [ADR 0003](adr/0003-language-and-toolchain.md). See [ADR 0004](adr/0004-physical-frame-ownership.md), [ADR 0005](adr/0005-kernel-address-space.md), [ADR 0006](adr/0006-frame-window.md) and [ADR 0007](adr/0007-double-fault-stack.md) for memory ownership, address-space policy, temporary mappings and the double-fault stack.

The kernel root uses supervisor mappings only. Both task roots share its upper-half mappings and have independent lower-half page tables. Limine supplies the separate user ELF, and the kernel validates its headers and copies its text to a shared read-only executable page. Each task owns private data and stack pages. The client can suspend at a dispatch gate. The service's terminal gate closes its capabilities and restores the saved client context. See [ADR 0009](adr/0009-task-address-spaces.md), [ADR 0011](adr/0011-first-user-service.md) and [ADR 0014](adr/0014-user-elf.md).

The returning IPC gate identifies the caller from its hardware root and accesses the applicable kernel-owned request or reply mailbox through per-task capabilities. See [ADR 0010](adr/0010-capability-mailbox.md).

Terminal paths switch to the bootstrap root, remove the task and scrub and recycle its six private frames. The service's frames are reusable before the kernel restores the client. See [ADR 0012](adr/0012-task-frame-reclamation.md).

The client can request one restart after the service stops. The kernel rebuilds the service address space using its reclaimed frames and establishes a new generation of capabilities and mailboxes. See [ADR 0013](adr/0013-service-restart.md).

The q35 PIT supplies timer interrupts while a user task runs. An asynchronous service launch lets the timer alternate the client and service contexts. Kernel paths keep interrupts masked, including page ownership changes and IPC. See [ADR 0015](adr/0015-timer-scheduling.md).

A blocking receive keeps the task frame out of the run queue until the matching mailbox delivers a word or its sender closes. Task retirement removes the task's endpoint rights and discards its saved frame before reclaiming memory. See [ADR 0016](adr/0016-blocking-ipc.md).

The increment and doubling services each have a client, independent mailboxes and a separate generation. The bootstrap scheduler runs both pairs. Retirement and restart affect the service's own connection. See [ADR 0017](adr/0017-service-isolation.md).

The optional boot console uses a bounded command line over COM1 while the bootstrap CPU owns the UART. It can inspect boot information or start the task demo. Final retirement returns the demo resources to a fresh console stack entry. See [ADR 0018](adr/0018-boot-console.md) and [ADR 0019](adr/0019-repeatable-console.md).

The console image includes `hello.elf` as a second boot module. The kernel prepares a separate executable text frame for it and launches one task on demand. Its only service interface is console output through the byte-write gate. See [ADR 0020](adr/0020-standalone-program.md).

The console can launch a single increment pair using the demo ELF and a numeric startup argument. Only the selected connection is active. The client reads the service reply and displays it through the byte-write gate. See [ADR 0021](adr/0021-interactive-increment.md).

The console can start a user launcher with permission to spawn and wait for a child task. The kernel creates the child's address space on request, and the scheduler runs it under its own root. Child retirement scrubs its six private frames and publishes exit or fault to the parent. See [ADR 0022](adr/0022-user-task-launch.md).

`init` uses the same task-control gate to manage two independent services at once. It decides when to restart a failed worker and uses the new child ID to wait for the replacement. The kernel gives each service its own address space and keeps the other service runnable. See [ADR 0023](adr/0023-user-service-supervisor.md).

Each supervised worker receives an explicit directional mailbox grant from `init`. The kernel checks both the caller and the endpoint on each IPC operation. It revokes the grant on fault before freeing the worker's task frames. See [ADR 0024](adr/0024-child-ipc-grants.md).

The boot console can start an independently linked user shell. It enumerates the read-only RAM filesystem and starts a named executable by catalog index. Its child uses a private address space and can write to COM1. See [ADR 0025](adr/0025-user-shell-ramfs.md).

The console runner can attach a separate writable virtual ATA disk. The HAL moves sectors by programmed I/O, and the kernel manages the two on-disk note records. The user shell holds the storage authority. See [ADR 0026](adr/0026-persistent-data-disk.md).

The same storage gate manages a small flat directory of named files. The kernel commits each directory update as an alternate checksummed sector and keeps the legacy note records at their original addresses. See [ADR 0027](adr/0027-persistent-named-files.md).

The packed directory stores only the bytes used by file names and text, including line separators. The kernel accepts a legacy snapshot beside a packed copy and selects the newest valid generation. See [ADR 0028](adr/0028-packed-multiline-files.md).
