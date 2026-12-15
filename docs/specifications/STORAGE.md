# Persistent data disk

This specification describes the legacy ATA compatibility format. The separate writable namespace and package backend are documented in the [VFS data volume specification](VFS-DATA.md).

The optional raw image is a separate writable drive on the QEMU ISA IDE controller at I/O bases `0x170` and `0x376`. The boot image keeps its snapshot overlay. The data image writes through to its backing file when the guest requests a cache flush. The HAL selects the ATA master and polls single-sector LBA28 transfers with bounded waits. [QEMU invocation reference](https://www.qemu.org/docs/master/system/qemu-manpage.html)

New images are 4 MiB. The host accepts legacy 1 MiB images and extends them on the first binary import. Note and file sectors keep their existing positions.

The volume uses a 512-byte block device. A write succeeds after the device acknowledges its cache flush. The kernel grants one caller exclusive controller access for the duration of the operation and propagates read and write failures through the existing storage status codes.

| Sector | Content |
| --- | --- |
| 0 | Bytes 0 through 8 are ASCII `NOVA-DATA`, byte 9 is version 1, and the rest are zero |
| 1 and 2 | Alternating 512-byte note records |
| 3 and 4 | Legacy 512-byte directory snapshots (NOVA-FS1 and NOVA-FS2) |
| 5–8 and 9–12 | Legacy 2048-byte directory snapshots (NOVA-FS3) |
| 13 and 26 | Alternating NOVA-FS4 catalogs |
| 14–25 and 27–38 | File data for the corresponding NOVA-FS4 catalog |
| 39–46 | Two binary headers for each of four named slots |
| 47–5174 | Eight independent 641-sector binary payload banks |
| 5175–5176 | Alternating installed-package registry snapshots |

Each record starts with the eight-byte ASCII signature `NOVA-REC`. Bytes 8 through 15 hold the little-endian generation, byte 16 holds the payload length, and bytes starting at 17 hold up to 64 printable ASCII bytes. The writer zeroes unused bytes. The final four bytes hold the little-endian FNV-1a 32-bit checksum of bytes 0 through 507.

The kernel selects the checksum-valid record with the highest nonzero generation. Blank sectors start without a note. A save writes to the other sector and flushes the ATA cache before reporting success. If that sector is damaged or incomplete, a valid previous record remains readable. If neither record validates and at least one sector is nonblank, load and save report invalid data.

The shell's 64-byte command line leaves 59 bytes for the text after `save `. Each save replaces one note. Boot applications remain in the independently packaged read-only RAM filesystem.

## Named-file directory

Each NOVA-FS4 catalog is one sector. Bytes 0–7 hold `NOVA-FS4`, bytes 8–15 hold the nonzero little-endian generation, byte 16 holds the entry count, and bytes 17–20 hold the little-endian FNV-1a checksum of the concatenated file data. Each entry contains a one-byte name length, a two-byte little-endian file length, and the name bytes. The writer zeros the remaining catalog space and seals bytes 0–507 with an FNV-1a checksum at bytes 508–511. Data is stored in catalog order in the following sectors, with no padding between files. The data checksum excludes padding after the last byte.

A catalog accepts up to 16 files. Names contain up to 24 ASCII letters, digits, dots, underscores and hyphens and begin with a letter or digit. Each file holds 1–4096 bytes of printable ASCII and LF. The total of file contents, names and three length bytes per entry is at most 6144 bytes.

The reader chooses the newest valid FS4 catalog and matching payload. If neither validates, it checks the highest valid generation across FS1, FS2 and FS3. The first successful mutation of an old disk publishes FS4 at the next generation. It leaves the earlier records in place. The legacy records remain a fallback only for that first FS4 generation. If a valid FS4 header has a later generation, the legacy directory is stale and the volume reports invalid data instead of reviving it. If no catalog or legacy record validates and any has a nonblank header, the volume reports invalid data. Device I/O failures propagate separately from invalid checksums.

A mutation clears and flushes the alternate catalog, writes and flushes that catalog's payload sectors, then writes and flushes the new catalog. The current catalog and its independent payload remain available throughout the commit. On reboot, a damaged newest catalog or payload can fall back to the previous valid snapshot. Old kernels can still see the last legacy snapshot of an upgraded image.

A write replaces an existing file or creates a new entry. The shell’s `append` command adds one LF and one line. Removal compacts the entry order. The shell command line limits the text supplied in a single write or append. Applications can send up to 1536 bytes to the whole-file write gate and extend the file through range writes.

The shell can launch applications that read saved named files through task-control operation 11. The kernel returns a copy of the latest valid file into the child’s stack packet. This operation leaves the shell transfer state and disk unchanged. The shell can grant a child write access at launch with `run-write`. The child may create, replace, rename or remove a saved file through the same alternate-sector and flush rules. A rename keeps the file data and directory position. It fails if a different entry already has the destination name or if the longer name would exceed the packed snapshot. Note operations remain shell commands.


An application can read saved text in chunks of up to 256 bytes by passing the starting byte offset on each call. Each read selects a validated snapshot. An offset at or beyond the file length returns zero bytes. A granted writer can overwrite 1–256 bytes at a time and extend an existing file without leaving a gap. Bytes outside the written range retain their values. Each range write commits one alternate snapshot. An application can request a compact listing of the same snapshot. It includes the name and byte length of each saved file in directory order. File contents and boot ELF entries use their own interfaces.


## Named binaries

The binary area holds up to four named files of 1–327722 bytes each. Names follow the same rules as text file names. Each slot has two independent payload banks. These slots currently support adding and replacing files.

A header starts with `NOVA-BIN`, followed by a little-endian nonzero generation at bytes 8–15, a little-endian file length at bytes 16–19, the little-endian FNV-1a checksum of the payload at bytes 20–23 and a name length at byte 24. Name bytes start at byte 25. The final four bytes seal the header with the existing FNV-1a checksum. Payload starts at a sector boundary. The last sector is padded with zeros, which are excluded from its payload checksum.

The host invalidates and flushes the alternate header, writes and flushes the alternate payload and publishes its header last. The reader checks the payload before returning its bytes. If the newest copy fails checksum validation, the previous valid copy is used. A device I/O error is reported separately.

Use `cargo xtask binary-put DISK NAME INPUT` while the disk is offline. The console launcher and importer use a sibling `.nova.lock` file to serialize access from NovaOS tools. The boot console command `binary NAME` verifies the data and summarizes its length and checksum. The shell command `run-disk NAME [ARGS]` validates and launches a saved NovaOS ELF or native package.


## Installed-package registry

Each registry sector starts with `NOVA-PKG`, a little-endian generation at bytes 8–15 and a count at byte 16. Up to four fixed 60-byte entries start at byte 17. Each entry stores the two name lengths, three little-endian 16-bit version components, a little-endian 32-bit source length and checksum, then zero-padded package and source names of 20 and 24 bytes. The final four bytes contain the existing FNV-1a sector checksum.

The reader selects the newest valid snapshot; a virgin second sector permits fallback to an empty registry if the initial write is damaged. Each install, update or removal flushes one alternate sector. The binary source remains in its independent slot. The host importer refuses to replace the current registered source or a preceding source retained by the alternate registry snapshot for a still-installed package.

A dependency-aware registry uses signature `NOVA-PR2`. The four 55-byte dependency records start at byte 257, in registry entry order. Each record contains a count followed by space for two 27-byte package dependency records. The reader also accepts the original registry, which denotes no dependencies. A dependency-aware snapshot must contain an acyclic graph whose installed versions meet the recorded minimums.

### Shared writer scheduling

[ADR 0162](../adr/0162-reserved-write-window.md) permits pre-dispatch
deferral only for shared VFS writes during the first half-period when
an active entitled branch has a runnable task. A scheduling check can
requeue the batch from 50 ms if neither unit has outstanding root
reservations, or from 75 ms regardless of remaining reservations.
Each retry rechecks the ordinary
request and sector budgets. The mechanism provides an opportunity to
issue, without a hard latency bound. It does not change the on-disk
format or the outcome of an issued request.
