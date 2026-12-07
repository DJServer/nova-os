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

The linker separates loader-writable requests, executable text, read-only constants and writable kernel data. The kernel uses Limine's direct map to initialize page-table frames. The bootstrap CPU then switches to a kernel-owned stack and a root that maps the image and a private alias of the scratch window's leaf table, with a deliberate gap below the double-fault stack. The allocator moves into the new address space together with its kernel-owned memory map. Bootstrap exception vectors use its GDT and IDT, and its TSS supplies the double-fault stack through IST1.

The bootstrap CPU uses read-only scratch mappings to copy and validate the ACPI processor tables. It matches the current APIC ID against the resulting inventory and exposes the snapshot through the boot console. It releases APs after matching the loader descriptors to ACPI. Each AP enters the kernel root with its own GDT, TSS and guarded stacks and verifies fault delivery. With a validated xAPIC aperture, it enters interruptible idle and acknowledges directed wake IPIs and one-shot timer interrupts. The BSP owns the scheduler, PIT and device state. See [ADR 0073](adr/0073-acpi-cpu-topology.md), [ADR 0074](adr/0074-ap-startup.md) and [ADR 0075](adr/0075-apic-interrupts.md).

The microkernel design and implementation boundary are recorded in [ADR 0001](adr/0001-kernel-architecture.md). The boot protocol and toolchain pins are recorded in [ADR 0002](adr/0002-boot-protocol.md) and [ADR 0003](adr/0003-language-and-toolchain.md). See [ADR 0004](adr/0004-physical-frame-ownership.md), [ADR 0005](adr/0005-kernel-address-space.md), [ADR 0006](adr/0006-frame-window.md) and [ADR 0007](adr/0007-double-fault-stack.md) for memory ownership, address-space policy, temporary mappings and the double-fault stack.

The kernel root uses supervisor mappings only. Task roots share its upper-half mappings and have independent lower-half page tables. A dedicated supervisor probe alias exercises remote TLB invalidations with APs under the bootstrap root. Its frames remain owned until all recipients acknowledge the final unmap. The scheduler pins the incoming task root before loading CR3 and releases the outgoing pin after switching away. Heap page-table changes need exclusive access to the root. Each task has one logical execution owner, which stays assigned across temporary switches to the bootstrap root. Frame reclamation requires permanent retirement with neither an owner nor hardware pins. User traps check the BSP current-task slot against the owner, CR3 and residency bit. During SMP startup, the BSP and one AP contest and transfer ownership of a disposable task root before reclaiming it. See [ADR 0077](adr/0077-address-space-residency.md) and [ADR 0079](adr/0079-scheduler-ownership.md). Limine supplies the separate user ELF, and the kernel validates its headers and copies its text to a shared read-only executable page. Each task owns private data and stack pages. The client can suspend at a dispatch gate. The service's terminal gate closes its capabilities and restores the saved client context. See [ADR 0009](adr/0009-task-address-spaces.md), [ADR 0011](adr/0011-first-user-service.md), [ADR 0014](adr/0014-user-elf.md) and [ADR 0076](adr/0076-shared-tlb.md).

Returning user gates save x87, MMX, XMM0–15 and MXCSR alongside the integer trap frame. Scheduler and IPC continuations carry the whole frame. Fresh tasks and restarted services use an initialized frame with clean register data. AP interrupt handlers keep their integer frames for ring-zero work. A ring-three arrival on an AP saves the full user frame, ends the slice and returns the task with its context to the shared ownership protocol. The BSP still schedules every ordinary task, and only the startup probes run slices on APs. Idle APs take runnable tasks from one shared queue, requeue a preempted task and wake another idle AP through an announce-and-check idle set. The AP that ran a slice settles its system call before releasing the task: it serves yields, denies calls that need capabilities and hands console writes to the BSP through a service queue. See [ADR 0078](adr/0078-fpu-context.md), [ADR 0080](adr/0080-ap-user-dispatch.md), [ADR 0081](adr/0081-cross-cpu-run-queue.md) and [ADR 0082](adr/0082-ap-system-calls.md).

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

The `buffers` supervisor owns revocable shared buffers. The kernel maps a buffer's frames into the owner and into each child it grants, read-only or read-write, through a 16-page window after the heap. Revocation, destruction and the exit or fault of either side remove the mappings. The frames are scrubbed and returned only after the last mapping is gone. See [ADR 0083](adr/0083-revocable-shared-buffers.md).

Each supervised worker receives an explicit directional mailbox grant from `init`. The kernel checks both the caller and the endpoint on each IPC operation. It revokes the grant on fault before freeing the worker's task frames. See [ADR 0024](adr/0024-child-ipc-grants.md).

The boot console can start an independently linked user shell. It enumerates the read-only RAM filesystem and starts a named executable by catalog index. Its child uses a private address space and can write to COM1. See [ADR 0025](adr/0025-user-shell-ramfs.md).

The console runner can attach a separate writable virtual ATA disk. The HAL moves sectors by programmed I/O, and the kernel manages the two on-disk note records. The user shell holds the storage authority. See [ADR 0026](adr/0026-persistent-data-disk.md).

The same storage gate manages a small flat directory of named files. The kernel commits each directory update as an alternate checksummed sector and keeps the legacy note records at their original addresses. See [ADR 0027](adr/0027-persistent-named-files.md).

The packed directory stores only the bytes used by file names and text, including line separators. The kernel accepts a legacy snapshot beside a packed copy and selects the newest valid generation. See [ADR 0028](adr/0028-packed-multiline-files.md).

## Later milestones

The sections above stop at the packed file format. The following summary groups ADR 0029 through 0070; each ADR remains the authoritative decision record.

**User processes.** Shell children report exit status or exception vector through a completion record ([ADR 0029](adr/0029-child-completion-details.md)). User ELFs load one to eight page-aligned segments in the lower 4 GiB under a 64-page budget, with writable pages always NX ([ADR 0030](adr/0030-multi-page-user-elf.md), [ADR 0031](adr/0031-elf-segment-placement.md)). Tasks grow and shrink a heap of up to 16 pages through task-control operations, and the user library builds a bitmap `GlobalAlloc`, argument vectors and Rust startup on top ([ADR 0032](adr/0032-user-heap-growth.md) through [ADR 0036](adr/0036-rust-process-startup.md)).

**Files and block storage.** Shell children read, write, list, rename and remove saved files and byte ranges through bounded stack packets, with writes behind an explicit launch grant ([ADR 0037](adr/0037-user-file-reads.md) through [ADR 0043](adr/0043-file-range-writes.md)). Volumes own their sectors through a 512-byte block contract whose writes include the flush, and the packed directory moved to alternating catalogs with separate data sectors ([ADR 0044](adr/0044-block-device-contract.md), [ADR 0045](adr/0045-separate-catalog-and-data.md)).

**Display and input.** The kernel copies the Limine framebuffer before switching CR3, draws a window console with a 64-line scrollback, and polls a PS/2 keyboard alongside COM1 ([ADR 0046](adr/0046-bootstrap-framebuffer.md) through [ADR 0048](adr/0048-console-scrollback.md)). HAL also decodes the PS/2 mouse on the auxiliary port. A software desktop with a cursor and two windows that the pointer raises, focuses and drags repaints only damaged rectangles ([ADR 0084](adr/0084-pointer-desktop-prototype.md)). It runs as `desktop.elf`, a user program the shell starts with `run-desktop`. That display grant maps the framebuffer into the task through kernel-owned tables in one top-level entry and delivers keyboard and pointer events to it. The console suspends its drawing until the task retires ([ADR 0085](adr/0085-user-space-desktop.md)). The boot console's `run desktop` starts the same program as a server that may also share buffers and spawn two clients from its own image. Each client draws into a shared-buffer surface and presents frames through a handshake; the server composites copies of them and sends keys only to the focused client ([ADR 0086](adr/0086-client-surfaces.md)). A versioned surface header and an event ring carry keys, focus changes and presses in surface coordinates ([ADR 0087](adr/0087-client-events.md)). The server composes each repaint in off-screen bands from its heap and copies finished pixels to the framebuffer ([ADR 0088](adr/0088-off-screen-composition.md)). The boot console restarts a faulting server twice per `run desktop` and then returns to its prompt ([ADR 0090](adr/0090-desktop-restart.md)).

**Console output from tasks.** Rust programs print each piece of text of up to 256 bytes with one system call that validates it and prints it whole, so kernel reports cannot split their lines ([ADR 0089](adr/0089-whole-console-writes.md)).

**Packages.** A bounded native package carries a name, numeric version, ABI identifier and one validated ELF. The data disk stores binaries in checksummed slots, launches them, and keeps an atomically published registry with updates and minimum-version dependencies. Repository indexes are Ed25519-signed and bind each package by length and SHA-256 ([ADR 0049](adr/0049-native-packages.md) through [ADR 0056](adr/0056-https-package-retrieval.md)).

**Networking.** HAL drives a transitional Virtio Ethernet adapter with polled split queues. The BSP console acquires a DHCP lease, routes through the default gateway, resolves names over DNS and serves granted children with UDP datagrams and task-owned TCP streams ([ADR 0057](adr/0057-virtio-network-discovery.md) through [ADR 0063](adr/0063-tcp-streams.md)). An opt-in user executable speaks TLS 1.3 with WebPKI verification against one pinned root, and the guest repository client installs signed packages and their dependencies over it ([ADR 0064](adr/0064-verified-https.md) through [ADR 0066](adr/0066-repository-dependencies.md)).

**Virtual file system.** Tasks open task-owned handles in one namespace. The boot RAM filesystem is mounted read-only at `/boot` ([ADR 0067](adr/0067-boot-vfs.md)). A writable 16 MiB copy-on-write volume is mounted at `/data`, with `/data/system` reserved for the package service ([ADR 0068](adr/0068-writable-data-vfs.md)). The volume is reached over Virtio-blk or a dedicated ATA controller, either as a whole disk or as a GPT data partition ([ADR 0069](adr/0069-virtio-block.md), [ADR 0070](adr/0070-gpt-data-partition.md)).
