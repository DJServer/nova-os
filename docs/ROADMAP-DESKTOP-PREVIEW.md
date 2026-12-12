# NovaOS 0.2.0 — Desktop Preview roadmap

**Superseded** on 2026-12-07 by the [Tenant Isolation Preview roadmap](ROADMAP-TENANT-ISOLATION.md) after Milestone 092: NovaOS is a server operating system for hosting ([ADR 0093](adr/0093-tenant-resource-model.md)). The delivery order below remains the record of Milestones 067 to 092. Milestone 092 is the desktop baseline for the Tenant Isolation Preview. The current 0.2.0 acceptance criteria are maintained in the successor roadmap.

Planning baseline as of 2026-12-04: `main` at `a7541921f297101bc083c4573d82cfd53697805c` (Milestone 066). The [milestone record](ROADMAP.md) tracks earlier work. This document proposes the scope and acceptance criteria for 0.2.0.

## Parallel desktop development

- [Clipboard and selection](milestones/gui-clipboard.md) selects text with Shift and the pointer, and copies, cuts and pastes between the Files editor, its name fields and the Terminal through a clipboard that only the focused window may use.
- [Undo and the mouse wheel](milestones/gui-undo-wheel.md) undoes and redoes edits in the Files editor with Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z, and scrolls the window under the pointer with a PS/2 wheel mouse.
- [Terminal history and Notes selection](milestones/gui-terminal-history.md) keeps the Terminal's commands across windows and restarts in a record only the Terminal may use, and gives Notes selection and the clipboard.
- [Russian text](milestones/gui-cyrillic.md) switches layouts with Alt+Shift and types, shows and saves Russian in the Terminal, Notes and the Files editor.
- [Terminal keys](milestones/gui-terminal-keys.md) add command history, Tab completion, Ctrl shortcuts, page scrolling and a block cursor to the Terminal.
- [Desktop boot](milestones/gui-desktop-boot.md) starts the session from a loader option with `cargo xtask desktop`.
- [Files delete](milestones/gui-files-delete.md) removes a file or an empty folder after a second Delete press.
- [Session exit](milestones/gui-session-exit.md) sends Escape to the focused window and leaves the session through Apps > Exit to Console.
- [Text editor in Files](milestones/gui-text-editor.md) edits and saves plain-text files under `/data` from a file preview, with a caret, scrolling and a guard against discarding unsaved text.
- [Ordinary desktop session](milestones/gui-desktop-session.md) starts the regular desktop with an empty workspace, shows taskbar buttons only for open applications and adds a UTC clock to the taskbar.
- [Window actions menu](milestones/gui-window-menu.md) opens from a taskbar button or Alt+Space and can close a minimized window directly.
- [Keyboard window shortcuts](milestones/gui-window-shortcuts.md) switch between open windows, restore minimized windows and close the focused window through the existing Desktop actions.
- [Keyboard Apps launcher](milestones/gui-keyboard-apps.md) opens and navigates built-in and installed applications from the keyboard and returns input to the active window after dismissal.
- [Window edge placement](milestones/gui-window-snap.md) previews left, right and top placement while dragging a title bar, then applies it on release. Dragging the window back restores its floating size and keeps its live client.
- [Client window options](milestones/gui-window-options.md) let an application supply its title and preferred drawable size as it opens its first window.
- [Cooperative window close](milestones/gui-window-close.md) gives opted-in window clients a cleanup callback before exit. The operator can force an unresponsive window to close.
- [Client surface back buffers](milestones/gui-surface-back-buffer.md) let window apps process events and prepare the next frame while the compositor holds the published frame.
- [Window SDK](milestones/gui-window-sdk.md) builds a standalone Rust window project outside the NovaOS checkout, packages it as a native application and verifies installation, input and compatibility in QEMU.
- [Installed Apps](milestones/gui-installed-apps.md) opens packages from the installed registry as ordinary window clients. The launcher lists registered names and reports applications that finish without drawing a window.
- [Window widgets](milestones/gui-window-widgets.md) ship the basic toolkit in Files and Terminal. Buttons show hover, press and disabled states, and both applications let the pointer place the text caret.
- [Desktop recovery](milestones/gui-desktop-recovery.md) restarts the server after a fault or a reported recoverable error, rebuilds the desktop from durable settings and files, and returns keyboard control to the console if the restart budget runs out.
- [Desktop Settings](milestones/gui-desktop-settings.md) applies a contrast theme from the taskbar and restores it after reboot using the writable VFS volume.
- [Files](milestones/gui-file-manager.md) browses and previews files and applies scoped creation and renaming on the writable VFS volume. The acceptance run verifies that its changes survive a reboot.
- [Graphical Terminal](milestones/gui-terminal.md) starts from Apps and supports command editing, output history and read-only navigation of the boot and data volumes.
- [Responsive Notes](milestones/gui-responsive-notes.md) draws into the current window body and reflows text on resize. The caret and clicks use that layout, and each instance keeps its own note.
- [Application launcher](milestones/gui-application-launcher.md) opens a second Notes or Demo instance and supports up to three independent windows. A closed window frees its slot for either app.
- [Window controls and taskbar](milestones/gui-window-controls.md) add minimization, maximization, restoration, closing and relaunching to the two preview windows. The taskbar switches between applications and restores minimized windows. Closing releases the selected client and its buffer.
- [Resizable windows](milestones/gui-window-resize.md) extends the user-space desktop from Milestone 092. Drag a window's lower-right grip to resize it while its live client keeps its surface and state.
- [Pointer hover](milestones/gui-pointer-hover.md) routes ungrabbed motion to the visible client under the pointer. The notes window previews the row under it while keyboard focus stays with the previously focused window.
- [In-place notes editing](milestones/gui-notes-editing.md) lets a click place an insertion caret on either row. Typing and Backspace preserve the text to its right.
- [Notes keyboard controls](milestones/gui-notes-keyboard.md) let the focused editor move its caret with arrows and Home or End, and erase the character after it with Delete.

## Starting point

- NovaOS boots on x86_64 UEFI in QEMU. It has isolated user address spaces, timer preemption on the bootstrap CPU, capability-checked IPC, service supervision, and a Rust user runtime for native ELF applications. [Architecture](ARCHITECTURE.md) · [ABI](specifications/ABI.md)
- Milestones 046–048 give the desktop track a framebuffer, keyboard input, and an on-screen console with scrollback. The current console and COM1 provide fallback access for bring-up. [Framebuffer](adr/0046-bootstrap-framebuffer.md) · [Window console](adr/0047-window-console.md) · [Scrollback](adr/0048-console-scrollback.md)
- Milestone 066 resolves direct and transitive dependencies against a signed repository over verified HTTPS. It stages up to four changed packages in one task-owned buffer and publishes the resulting installs and updates in one registry transaction. The data disk has four binary slots shared by staged, installed, and retained sources. The registry also has four entries. Text storage is a flat catalog of up to 16 files with at most 4096 bytes per file and a shared space limit. [Storage specification](specifications/STORAGE.md) · [Native packages](specifications/PACKAGES.md) · [ADR 0066](adr/0066-repository-dependencies.md)
- The baseline documents 59 headless UEFI scenarios, host tests, and a reproducible release ZIP check. [Testing](TESTING.md)

## Delivery order

1. **Milestone 067 — Boot VFS and storage design.** The read-only boot mount and task-owned handles are available to shell applications. The Milestone 066 disk fixture covers readable contents, dependencies and recovery. [ADR 0067](adr/0067-boot-vfs.md) specifies the durable package publication and legacy import contracts. See the [acceptance record](milestones/067-boot-vfs.md).
2. **Milestone 068 — Writable data VFS.** Add persistent hierarchical files, verified legacy import, and a recoverable package registry on `/data`. The package suite installs five packages on one volume and replays a signed transaction after recovery. See the [acceptance record](milestones/068-writable-data-vfs.md).
3. **Milestone 069 — Virtio block device.** Use Virtio-blk for the QEMU writable volume, and retain ATA for the same raw image and the legacy disk. See the [acceptance record](milestones/069-virtio-block.md).
4. **Milestone 070 — GPT data partition.** Discover a typed data partition over Virtio or ATA, recover from one invalid GPT copy, and confine filesystem I/O to its selected extent. See the [acceptance record](milestones/070-gpt-data-partition.md).
5. **Milestone 071 — Block cache.** Cache sectors of the mounted data volume with a fixed memory budget. Keep synchronous write and flush ordering, and invalidate cached sectors after I/O errors. See the [acceptance record](milestones/071-block-cache.md).
6. **Milestone 072 — Package source reclamation.** Reclaim retired sources as part of the registry transaction while keeping the previous generation executable. See the [acceptance record](milestones/072-package-source-reclamation.md).
7. **Milestone 073 — ACPI CPU topology.** Discover enabled processors and identify the bootstrap CPU from firmware tables. Verify one- and four-vCPU boots before bringing up application processors. See the [acceptance record](milestones/073-acpi-cpu-topology.md).
8. **Milestone 074 — Additional processor startup.** Match the Limine handoff to ACPI, bring APs onto separate guarded stacks and park them in the kernel. Verify the unchanged BSP task demo with one, four, and eight vCPUs. See the [acceptance record](milestones/074-ap-startup.md).
9. **Milestone 075 — Local APIC interrupts.** Wake each AP through directed xAPIC IPIs and verify repeated one-shot timer delivery. Keep the BSP scheduler and device ownership. See the [acceptance record](milestones/075-apic-interrupts.md).
10. **Milestone 076 — Shared page TLB shootdown.** Propagate shared supervisor remaps and wait for every target before recycling the old frames. Verify remote reads and a missing acknowledgement in QEMU. See the [acceptance record](milestones/076-shared-tlb.md).
11. **Milestone 077 — Task address-space residency.** Pin each task root before loading it and release its pin after switching away. Verify that a root loaded on an AP blocks retirement and can be reclaimed after departure. See the [acceptance record](milestones/077-address-space-residency.md).
12. **Milestone 078 — User x87 and SSE context.** Start each task with a clean floating-point context. Preserve it through timer preemption, system calls, and blocked IPC. Verify clean state after a service restart. See the [acceptance record](milestones/078-fpu-context.md).
13. **Milestone 079 — Exclusive task execution ownership.** Reserve each task context to one logical CPU at a time and keep that reservation across temporary switches to the bootstrap root. Verify contention and handoff between the BSP and an AP before retiring the root. See the [acceptance record](milestones/079-scheduler-ownership.md).
14. **Milestone 080 — User slices on application processors.** Enter ring three on an AP and end each slice at a system call, local timer interrupt or exception with the full context saved. Verify a task that moves between two APs and a fault isolated on an AP. See the [acceptance record](milestones/080-ap-user-dispatch.md).
15. **Milestone 081 — Cross-CPU run queue and wakeups.** Share runnable AP tasks through one queue, requeue preempted tasks and wake idle APs without losing a wakeup. Verify tasks that move between APs on four and eight vCPUs. See the [acceptance record](milestones/081-cross-cpu-run-queue.md).
16. **Milestone 082 — System calls from AP tasks.** Settle each system call on the AP that ran the slice while it still owns the task. Serve yields there, deny calls that need capabilities and forward console writes to the BSP, which owns the UART. Verify whole console lines from tasks that move between APs. See the [acceptance record](milestones/082-ap-system-calls.md).
17. **Milestone 083 — Revocable shared buffers.** Let a supervisor share zero-filled buffers with its children read-only or read-write and revoke them. Remove every mapping on revocation, destruction, exit or fault before scrubbing the frames. Verify stale accesses that fault only the worker on one, four and eight vCPUs. See the [acceptance record](milestones/083-revocable-shared-buffers.md).
18. **Milestone 084 — Pointer input and desktop prototype.** Decode PS/2 mouse packets beside the keyboard. Draw a cursor and two windows on the framebuffer, then raise, focus and drag them from a polled event loop. Verify press positions, drags, typed text and repainted pixels through QEMU's monitor mouse. See the [acceptance record](milestones/084-pointer-desktop-prototype.md).
19. **Milestone 085 — User-space desktop with a display grant.** Run the desktop as a user program that the shell starts with `run-desktop`. Map the framebuffer into that task alone, deliver keyboard and pointer events only to it and return the screen to the console when it exits. Verify that an ungranted run is denied and that the drag and focus sequence of Milestone 084 is unchanged. See the [acceptance record](milestones/085-user-space-desktop.md).
20. **Milestone 086 — Client surfaces in shared buffers.** Start the desktop from the boot console as a server that gives two client tasks surfaces in revocable shared buffers. Copy each presented frame under a presentation handshake, composite it into the client's window and send keys only to the focused client. Verify routed keys, captured client pixels and a client fault that leaves the server running. See the [acceptance record](milestones/086-client-surfaces.md).
21. **Milestone 087 — Versioned client protocol with focus and pointer events.** Write a protocol version and the surface size into each surface before the grant, and let clients refuse another version. Carry keys, focus changes and presses in surface coordinates through one event ring, routed only to the client of the focused window. Verify the focus bars and the press mark in captures and that presses outside a surface reach no client. See the [acceptance record](milestones/087-client-events.md).
22. **Milestone 088 — Off-screen composition in the desktop server.** Compose each repaint in off-screen bands and copy only finished pixels to the uncached framebuffer. Verify that both desktop phases write exactly as many framebuffer pixels as they damage and that the captures are unchanged. See the [acceptance record](milestones/088-off-screen-composition.md).
23. **Milestone 089 — Whole console writes from user tasks.** Print a task's text from its stack in one call that validates every byte first, and format whole lines in the Rust console adapter. Verify 64 long lines that kernel reports cannot split and a rejected write that prints nothing. See the [acceptance record](milestones/089-whole-console-writes.md).
24. **Milestone 090 — Desktop restart after a server fault.** Restart a faulting desktop server from the boot console up to twice per `run desktop`, after its display, surfaces and clients are released, and return to the prompt after a third fault. Verify three faults, the cleanup between runs, a fresh budget and a restarted server that closes normally. See the [acceptance record](milestones/090-desktop-restart.md).
25. **Milestone 091 — Window applications from the RAM filesystem.** Move the client side of the surface protocol into a window library and run a notes editor, packaged as its own executable, in the second window. Let the desktop server find applications by name and start any catalog executable except the shell. Verify the spawn by catalog index and two edited lines in a capture. See the [acceptance record](milestones/091-window-applications.md).
26. **Milestone 092 — Pointer drags in client surfaces.** Hold the pointer for the client whose surface was pressed, and send it moves in surface pixels, clamped to the surface, and the release, in protocol version 2. Coalesce moves so that they cannot flood the event ring. Verify a drawn stroke and a clamped release in a capture. See the [acceptance record](milestones/092-surface-drags.md).
27. **Build the foundation in parallel.** Kernel work continues with moving ordinary tasks onto the queue, transferring buffers between siblings and capability-routed input. Desktop work moves desktop supervision under `init`, lets applications from the package store become clients, with window creation, resizing, double-buffered client surfaces and hover motion. Hardware work starts with UEFI boot and serial diagnostics on a reference machine. QA supplies fixtures and repeatable acceptance runs from the first change.
28. **Integrate one end-to-end preview.** Move desktop file access onto the writable VFS. Run the user-space desktop on the SMP kernel, package its applications with the SDK, and exercise the same desktop on QEMU and the reference PC. Complete the install and recovery workflow before tagging 0.2.0.

Assign later milestone numbers when their scoped acceptance tests are agreed. GUI bring-up can start before writable storage or SMP lands. The integrated desktop depends on revocable shared buffers and input rights. Physical installation depends on durable storage and a supported disk controller.

## Storage and VFS

- Introduce task-owned file and directory handles with explicit read, write, and traversal rights. Specify path resolution, mount boundaries, file offsets, EOF and errors, rename semantics, and handle cleanup on exit or fault. Mount the boot RAMFS read-only and bring up a writable hierarchical data volume.
- Evolve the existing [block device contract](adr/0044-block-device-contract.md) to cover flush ordering and device errors. Use Virtio-blk for QEMU, retain ATA for legacy acceptance, and validate GPT partition bounds. Keep FAT32 as the EFI System Partition format. Choose the writable data-volume format and block-cache policy in an ADR, with cache ownership, writeback ordering, and recovery tests.
- Add large binary and text files, directory mutations, and space reclamation. Document byte, inode and handle quotas and the behavior on full disks. Provide an idempotent import from a legacy disk into a new volume. Import notes, text files, binaries and the installed registry with dependency metadata. Verify source and destination contents before activation and retain the source image for recovery.
- Move package staging and the registry to the writable volume. Stream authenticated payloads into bounded staging, preflight space for the current and retained versions, and publish one registry generation only after the selected sources are durable. Keep the exact root version, transitive validation, retry semantics, and recovery to a complete previous generation. Reclaim unreferenced staging and old sources after they are no longer needed for recovery.

## Kernel and SMP

- Use ACPI topology and the loader's hardware startup to bring up application processors. Give each CPU its own guarded kernel and exception stacks and TSS. Add local APIC timers and interprocessor wakeups, and establish interrupt and lock ordering before concurrent scheduling.
- Enable scheduling on multiple CPUs after establishing frame and page-table ownership, cross-CPU TLB invalidation before reuse, and FPU/SIMD save and restore across switches. Exercise preemption and cross-CPU wakeups before adding broader thread and scheduling APIs.
- Define shared-memory mappings and IPC grants together. Track ownership, access rights, mapping lifetime and revocation through exit, fault and service restart. Specify a scoped grant mechanism for desktop buffers and input. Stage more general capability transfer and resource-management improvements behind documented ABI changes.

## Nova Desktop

- Start with a software-rendered framebuffer prototype using the existing keyboard and console. Add pointer input, a cursor, bitmap text, two movable windows, and a small event loop while storage and SMP progress.
- Put the display server and compositor in user space. Give the server bounded framebuffer and input access. Define a versioned IPC protocol for surface creation, shared buffers, presentation and focus. Use double buffering and route keyboard and pointer events only to the focused client. Use `init` to supervise the server and return to the console if the desktop cannot restart.
- Ship a minimal widget toolkit, a launcher or panel, a graphical terminal, and a file browser backed by the VFS. Persist a basic setting and verify launcher, file I/O, focus and recovery in the normal boot path. Defer GPU acceleration, animation, themes and advanced scaling.

## Bare metal and installation

- Boot the x86_64 UEFI live image on one named reference PC and record its firmware version, CPU, RAM, and PCI device IDs. Validate framebuffer output, memory-map ownership, interrupt routing and diagnostics. Add USB HID keyboard/pointer support through xHCI where required by the reference PC.
- Bring up the storage controller used by that PC, NVMe or AHCI. Start the other controller and physical Ethernet drivers as hardware coverage work. Document which devices and firmware settings the preview supports. Use QEMU Virtio networking to gate the signed package flow while physical networking coverage grows.
- Provide a Live USB and an installer that explicitly identifies the target and preserves disks outside that target. Support booting the installed system with the media removed. Validate a signed system update with a recoverable previous boot entry or image. Keep user data available after interruption or rollback and document how to recover from the live media.

## Nova SDK and compatibility

- Publish the versioned preview ABI, Rust target and runtime, build and packaging commands, and minimal file, IPC and window examples. Verify a clean build of an out-of-tree Rust app into a native ELF and signed `.npkg`. Define compatible changes and the refusal behavior for unsupported ABI versions.
- Stage C and C++ toolchain work, a scoped libc/POSIX layer, and dynamic ELF loading as follow-up milestones. Grow package tooling and the repository catalog as the native SDK matures.
- Prefer source ports against a documented POSIX subset and evaluate an isolated WebAssembly runtime with explicit host capabilities. Research Linux binary compatibility against a named test application and a recorded syscall, loader and runtime matrix. Treat PE/COFF, Win32 and virtualization as later research. Keep foreign-binary compatibility outside the 0.2.0 acceptance gate.

## Parallel development and QA

| Track | First deliverable | Interfaces to review together |
| --- | --- | --- |
| Storage | VFS and legacy migration fixture | Block flush, file rights, durable package publication |
| Kernel | Per-CPU ownership and safe AP bring-up | Interrupt and lock ordering, shared memory, grant revocation, ABI |
| Desktop | Two interactive windows on the baseline framebuffer | Input routing, display buffer lifetime, IPC, SDK |
| Hardware | Reference-PC boot and device inventory | HAL and boot boundaries, block devices, input, installer |
| QA and security | Baseline CI and a release evidence checklist | Reproducible fixtures, negative tests, recovery and audit evidence |

Use separate branches or worktrees for parallel implementation. Review shared contracts in ADRs before interface changes land, keep specifications and fixtures aligned with the contract, and integrate small increments through CI. Run `cargo xtask check` and `cargo xtask test` for kernel and boot changes. Exercise `cargo xtask image` and the ordinary run path for packaging changes. Keep the existing tests and extend them for one-CPU and SMP boots, legacy import, disk-full and interrupted commits, input focus, service restarts, and signed installation and update.

Review kernel memory, IPC and capability lifetimes, disk parsing and recovery, ELF loading, network parsing, and TLS and repository trust handling before release. Fuzz host-testable parsers for disk metadata, ELF, package and repository records, and network messages. Test malformed inputs, stale handles, ungranted operations, invalid trust material and expired signatures. Record serial markers and exit codes in QEMU, and retain the reproducible release comparison and artifact hashes.

## NovaOS 0.2.0 acceptance criteria

Complete each gate on the same release candidate commit and attach the result and relevant logs or artifacts to its acceptance record.

| Gate | Required evidence |
| --- | --- |
| Persistent VFS and packages | Import a Milestone 066 image and verify every readable item and registered dependency after reboot. Create nested directories and persist a file larger than 4 KiB. From verified guest HTTPS, install a signed application and its dependencies while keeping at least five packages registered. Update one dependency with its previous source retained. After a simulated write interruption, reboot into a complete old or new registry and retry successfully. |
| Kernel and isolation | Boot with one and at least two vCPUs. On the SMP boot, show concurrent execution, cross-CPU wakeups and preserved FPU/SIMD state under preemption. Exercise revocation and stale mappings after a client or service fault, with reclaimed frames safe for reuse and unrelated services still running. |
| Desktop workflow | Boot to the desktop, open a terminal and file browser, move windows, and verify pointer and keyboard focus. Create or rename a file and change a setting, then verify both after reboot. Restart the display server after a forced service failure and demonstrate usable console fallback if restart fails. |
| Physical boot and installation | Boot the Live USB on the documented UEFI reference PC, use keyboard and pointer, install to the selected test disk, and boot the installed desktop without the media. Verify other disks are unchanged, apply a signed system update, and recover the previous bootable state and user data after an interrupted update. |
| Native SDK | From a clean external project, package a Rust desktop app using the published instructions. Install and launch it with the documented preview ABI. An application requesting an unsupported ABI gets a clear error. |
| QA and security | Pass the expanded host and UEFI suites, release smoke tests and reproducibility comparison. Record the hardware run, audit findings and their disposition, and close any release-blocking findings in security, boot, installation or data integrity. Publish the checked image, hashes, SDK instructions and supported hardware matrix. |
