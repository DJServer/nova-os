# Persistent data disk

The optional 1 MiB raw image is a separate writable drive on the QEMU ISA IDE controller at I/O bases `0x170` and `0x376`. The boot image keeps its snapshot overlay. The data image writes through to its backing file when the guest requests a cache flush. The HAL selects the ATA master and polls single-sector LBA28 transfers with bounded waits. [QEMU invocation reference](https://www.qemu.org/docs/master/system/qemu-manpage.html)

The volume uses a 512-byte block device. A write succeeds after the device acknowledges its cache flush. The kernel grants one caller exclusive controller access for the duration of the operation and propagates read and write failures through the existing storage status codes.

| Sector | Content |
| --- | --- |
| 0 | Bytes 0 through 8 are ASCII `NOVA-DATA`, byte 9 is version 1, and the rest are zero |
| 1 and 2 | Alternating 512-byte note records |
| 3 and 4 | Legacy 512-byte directory snapshots (NOVA-FS1 and NOVA-FS2) |
| 5–8 and 9–12 | Alternating 2048-byte directory snapshots (NOVA-FS3) |

Each record starts with the eight-byte ASCII signature `NOVA-REC`. Bytes 8 through 15 hold the little-endian generation, byte 16 holds the payload length, and bytes starting at 17 hold up to 64 printable ASCII bytes. The writer zeroes unused bytes. The final four bytes hold the little-endian FNV-1a 32-bit checksum of bytes 0 through 507.

The kernel selects the checksum-valid record with the highest nonzero generation. Blank sectors start without a note. A save writes to the other sector and flushes the ATA cache before reporting success. If that sector is damaged or incomplete, a valid previous record remains readable. If neither record validates and at least one sector is nonblank, load and save report invalid data.

The shell's 64-byte command line leaves 59 bytes for the text after `save `. Each save replaces one note. Boot applications remain in the independently packaged read-only RAM filesystem.

## Named-file directory

A NOVA-FS3 snapshot starts with its eight-byte signature, a little-endian 64-bit generation and a one-byte entry count. Bytes 17 through 2043 hold up to 16 packed entries. Each entry holds a one-byte name length, a two-byte little-endian text length, then the name and text. Names contain up to 24 ASCII letters, digits, dots, underscores and hyphens and begin with a letter or digit. Text contains 1–1536 bytes of printable ASCII and LF. All entries share 2027 bytes including their names and length fields. The writer zeroes unused bytes and stores a little-endian FNV-1a 32-bit checksum in the final four bytes.

The reader accepts NOVA-FS2 with four packed records in a single sector and NOVA-FS1 with up to four fixed 90-byte entries. It chooses the highest valid generation across both legacy slots and both FS3 slots. All-blank slots mean an empty directory. The first mutation of a legacy disk writes a new FS3 snapshot at the next generation and keeps the legacy snapshots available for recovery.

A mutation clears and flushes the target slot’s header sector, then writes and flushes its remaining sectors. It writes and flushes the populated header last. The previous snapshot remains available throughout the commit. A damaged or incomplete newest slot can therefore fall back to the highest remaining valid generation. Old kernels continue to see the last legacy snapshot when using an upgraded image.

A write replaces an existing file or creates a new entry. The shell’s `append` command adds one LF and one line. Removal compacts the entry order. The shell command line limits the text supplied in a single write or append. Applications can use the full per-file budget in one write.

The shell can launch applications that read saved named files through task-control operation 11. The kernel returns a copy of the latest valid file into the child’s stack packet. This operation leaves the shell transfer state and disk unchanged. The shell can grant a child write access at launch with `run-write`. The child may create, replace, rename or remove a saved file through the same alternate-sector and flush rules. A rename keeps the file data and directory position. It fails if a different entry already has the destination name or if the longer name would exceed the packed snapshot. Note operations remain shell commands.


An application can read saved text in chunks of up to 256 bytes by passing the starting byte offset on each call. Each read selects a validated snapshot. An offset at or beyond the file length returns zero bytes. A granted writer can overwrite 1–256 bytes at a time and extend an existing file without leaving a gap. Bytes outside the written range retain their values. Each range write commits one alternate snapshot. An application can request a compact listing of the same snapshot. It includes the name and byte length of each saved file in directory order. File contents and boot ELF entries use their own interfaces.
