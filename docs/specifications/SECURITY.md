# Security boundary

Genesis trusts the configured firmware, the vendored loader, the kernel image and the QEMU machine. The FAT volume is unsigned. A party with write access to the volume can replace boot code. Host packaging and CI verify build properties; they do not authenticate a boot on hardware.

The boot adapter bounds descriptor traversal and checks range arithmetic. Mapped pointer validity is a loader precondition. The kernel's page tables require supervisor write protection and NX. The linked sections define write and execute permissions for the image. The kernel runs on one CPU, so its terminal panic and exception handlers can take control of the UART. The guarded double-fault stack keeps that diagnostic available when the ordinary stack cannot accept the exception frame.

The temporary frame API takes an exclusive owned frame and zeros it before exposing contents. The window permits bounded reads and writes in supervisor mode and enforces NX. Its mapper is local to the bootstrap CPU and relies on the current root and masked interrupts for its lifetime.

The two built-in tasks have separate writable mappings. The mailbox gate derives caller identity from the active CR3 and checks the caller's generation, capability and direction before accessing a pending word. Only the client can dispatch once per generation or request the single service restart. Its continuation resides in supervisor memory. Task exit and user faults close that task's side of the mailboxes. Restart invalidates the previous generation's handles and replaces both mailboxes. See [ADR 0010](../adr/0010-capability-mailbox.md), [ADR 0011](../adr/0011-first-user-service.md) and [ADR 0013](../adr/0013-service-restart.md).
