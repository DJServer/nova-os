# Persistent data disk

The optional 1 MiB raw image is a separate writable drive on the QEMU ISA IDE controller at I/O bases `0x170` and `0x376`. The boot image keeps its snapshot overlay. The data image writes through to its backing file when the guest requests a cache flush. The HAL selects the ATA master and polls single-sector LBA28 transfers with bounded waits. [QEMU invocation reference](https://www.qemu.org/docs/master/system/qemu-manpage.html)

| Sector | Content |
| --- | --- |
| 0 | Bytes 0 through 8 are ASCII `NOVA-DATA`, byte 9 is version 1, and the rest are zero |
| 1 and 2 | Alternating 512-byte note records |

Each record starts with the eight-byte ASCII signature `NOVA-REC`. Bytes 8 through 15 hold the little-endian generation, byte 16 holds the payload length, and bytes starting at 17 hold up to 64 printable ASCII bytes. The writer zeroes unused bytes. The final four bytes hold the little-endian FNV-1a 32-bit checksum of bytes 0 through 507.

The kernel selects the checksum-valid record with the highest nonzero generation. Blank sectors start without a note. A save writes to the other sector and flushes the ATA cache before reporting success. If that sector is damaged or incomplete, a valid previous record remains readable. If neither record validates and at least one sector is nonblank, load and save report invalid data.

The shell's 64-byte command line leaves 59 bytes for the text after `save `. Each save replaces one note. Boot applications remain in the independently packaged read-only RAM filesystem.
