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

A new directory sector starts with `NOVA-FS2`, followed by the little-endian generation at bytes 8 through 15 and the entry count at byte 16. Up to four packed entries occupy bytes 17 through 507. An entry holds a one-byte name length, a two-byte little-endian text length, the name bytes and the text bytes. Names begin with an ASCII letter or digit and may also contain dots, underscores and hyphens. Each name uses at most 24 bytes. Text is nonempty and can contain printable ASCII and LF. A one-byte name leaves up to 487 bytes of text when the file has the directory to itself. Other entries and longer names share that space. The writer zeroes unused bytes and seals the sector with the same checksum as a note.

The reader also accepts `NOVA-FS1` from Milestone 026. Its fixed 90-byte entries use one-byte lengths, a 24-byte name area and a 64-byte printable ASCII text area. A read leaves the sector untouched. The next mutation publishes a packed snapshot to the alternate sector, and readers that support version 2 can select it.

The kernel selects the highest valid directory generation across both versions. Two blank sectors mean an empty directory, including on disks created for Milestone 025. A write replaces a file or adds a new entry. The `append <name> <text>` command adds an LF and one line to an existing file. Removals compact the entry order. All mutations write and flush the alternate sector. The shell's command length limits the text accepted in one write or append.


The shell can launch applications that read saved named files through task-control operation 11. The kernel returns a copy of the latest valid file into the child’s stack packet. This operation leaves the shell transfer state and disk unchanged. The shell can grant a child write access at launch with `run-write`. The child may create, replace, rename or remove a saved file through the same alternate-sector and flush rules. A rename keeps the file data and directory position. It fails if a different entry already has the destination name or if the longer name would exceed the packed snapshot. Note operations remain shell commands.


An application can request a compact listing of the same snapshot. It includes the name and byte length of each saved file in directory order. File contents and boot ELF entries use their own interfaces.
