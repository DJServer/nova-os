# 0025. Run named ELF files from a user shell

**Status.** Accepted.

**Decision.** Package a small read-only RAM filesystem as the third console module. It begins with the eight-byte ASCII signature `NOVA-RF1`, followed by a one-byte file count. Each file has a one-byte name length, a two-byte little-endian payload size, the ASCII name and the payload. The first entry is the reserved `shell.elf`. The remaining names form a flat, bounded catalog. The shell reads a catalog name one byte at a time and uses the matching index to spawn a child.

**Consequences.** A separately built ELF can be added during console image packaging. The kernel validates each ELF, pins each valid code frame for the boot session, and retires private task frames on exit or fault. The shell owns serial input while it waits for a command and the child may write output. An invalid app remains visible in the catalog and is rejected on launch. Persistent storage is a later milestone.
