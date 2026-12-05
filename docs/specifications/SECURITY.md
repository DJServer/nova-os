# Security boundary

Genesis trusts the configured firmware, the vendored loader, the kernel image and the QEMU machine. The FAT volume is unsigned. A party with write access to the volume can replace boot code. Host packaging and CI verify build properties; they do not authenticate a boot on hardware.

The boot adapter bounds descriptor traversal and checks range arithmetic. Mapped pointer validity is a loader precondition. The kernel's page tables require supervisor write protection and NX. The linked sections define write and execute permissions for the image. The BSP owns the UART and dispatches all user tasks. AP startup and probe handlers use private stacks and report observations through their boot slots. The guarded double-fault stack keeps that diagnostic available when the ordinary stack cannot accept the exception frame.

The temporary frame API takes an exclusive owned frame and zeros it before exposing contents. The window permits bounded reads and writes in supervisor mode and enforces NX. Its mapper is local to the bootstrap CPU and relies on the current root and masked interrupts for its lifetime.

The ELF parser checks file bounds, segment sizes, fixed virtual ranges, permissions and the entry before any task is created. The tasks share RX text and have separate RW/NX data and stack mappings. The mailbox gate validates caller identity against the BSP current-task slot, execution owner, active CR3 and residency before checking its pair, generation, capability and direction. A client can dispatch or restart its paired service. Its continuation resides in supervisor memory. Task exit and user faults close that task's side of its mailboxes. Restart invalidates the affected connection's previous handles and replaces that connection's mailboxes. See [ADR 0010](../adr/0010-capability-mailbox.md), [ADR 0014](../adr/0014-user-elf.md) and [ADR 0017](../adr/0017-service-isolation.md).

The timer and all kernel gates run with interrupts masked. The timer only exchanges contexts already held in supervisor memory. Retirement requires the task to have released its execution owner and all hardware pins. It removes any saved context before returning task frames to the allocator. See [ADR 0079](../adr/0079-scheduler-ownership.md). A returning user gate saves the legacy x87 and SSE state before entering Rust and restores only the selected task’s supervisor-owned image. New and restarted tasks receive a clean image. The restore clears live x87 diagnostic pointers before loading the saved image to prevent them from surviving a switch on CPUs that restore them conditionally.

A receive must resolve to a live, receive-capable binding before blocking. Wakeup completes only the wait for that mailbox. Revocation disables the terminating task's bindings before closing endpoints, and the retirement path drops any remaining wait frame before the paging root can be recycled.

The boot console trusts the QEMU terminal operator. It has a fixed command set and a 64-byte input buffer. It discards the whole line after receive errors, excess input or unsupported control bytes before commands can execute.

Each console run starts with fresh IPC connection state and user contexts after every previous task and wait has retired. A new run may reuse a physical root or a numeric handle. Its authority belongs to the newly initialized task.

The active workload grants the standalone task byte-write authority and grants the demo tasks service operations and mailbox IPC. The byte gate validates the complete register value and accepts printable ASCII and the kernel's newline sequence. The shell alone can echo Backspace. The gate never dereferences application buffers.

The storage gate identifies the parent shell and requires it to be the only live task before polling the data controller. It uses register arguments and kernel-owned staging. Disk records have checksums to detect corruption. The host controls the backing image.
