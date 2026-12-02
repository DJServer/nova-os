# Persistent data disk

The optional 1 MiB raw image is a separate writable drive on the QEMU ISA IDE controller at I/O bases `0x170` and `0x376`. The boot image keeps its snapshot overlay. The data image writes through to its backing file when the guest requests a cache flush. The HAL selects the ATA master and polls single-sector LBA28 transfers with bounded waits. [QEMU invocation reference](https://www.qemu.org/docs/master/system/qemu-manpage.html)

| Sector | Content |
| --- | --- |
| 0 | Bytes 0 through 8 are ASCII `NOVA-DATA`, byte 9 is version 1, and the rest are zero |
| 1 and 2 | Alternating 512-byte note records |
| 3 and 4 | Alternating 512-byte snapshots of the named-file directory |

Each record starts with the eight-byte ASCII signature `NOVA-REC`. Bytes 8 through 15 hold the little-endian generation, byte 16 holds the payload length, and bytes starting at 17 hold up to 64 printable ASCII bytes. The writer zeroes unused bytes. The final four bytes hold the little-endian FNV-1a 32-bit checksum of bytes 0 through 507.

The kernel selects the checksum-valid record with the highest nonzero generation. Blank sectors start without a note. A save writes to the other sector and flushes the ATA cache before reporting success. If that sector is damaged or incomplete, a valid previous record remains readable. If neither record validates and at least one sector is nonblank, load and save report invalid data.

The shell's 64-byte command line leaves 59 bytes for the text after `save `. Each save replaces one note. Boot applications remain in the independently packaged read-only RAM filesystem.

## Named-file directory

A directory sector starts with `NOVA-FS1`, followed by the little-endian generation at bytes 8 through 15 and the entry count at byte 16. Each of up to four 90-byte entries starts with a one-byte name length and a one-byte payload length, followed by a 24-byte name area and a 64-byte text area. Names start with an ASCII letter or digit and may also contain dots, underscores and hyphens. Each payload contains one to 64 printable ASCII bytes. The writer zeroes unused bytes and seals the sector with the same checksum as a note.

The kernel selects the highest valid directory generation. Two blank sectors mean an empty directory, including on disks created for Milestone 025. Writes replace the same name or append a new entry, and removals compact the entry order. Mutations write and flush the alternate sector. The shell uses `files`, `write <name> <text>`, `cat <name>` and `rm <name>`. The shell command length also limits how much text can be typed in one write.
