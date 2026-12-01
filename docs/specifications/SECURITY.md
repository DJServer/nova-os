# Security boundary

Genesis trusts the configured firmware, the vendored loader, the kernel image and the QEMU machine. The FAT volume is unsigned. A party with write access to the volume can replace boot code. Host packaging and CI verify build properties; they do not authenticate a boot on hardware.

The boot adapter bounds descriptor traversal and checks range arithmetic. Mapped pointer validity is a loader precondition. The kernel runs without a heap or concurrent actors. Privileged port operations are localized in hal. The single-CPU assumption also allows panic to take control of the UART without acquiring a lock.

Capability enforcement becomes meaningful when distinct protection domains exist. Before exposing privileged operations, define object ownership, authority transfer, revocation and failure handling in an ADR. Current software has no userspace, privilege separation, exception recovery or demonstrated resistance to malicious firmware.
