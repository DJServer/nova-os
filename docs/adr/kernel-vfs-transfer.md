# Kernel decision — Larger VFS transfers

## Context

One VFS read moved at most 256 bytes and one write at most 512, a limit that dated from packets that had to fit the caller's single stack page. The [user buffer decision](kernel-user-buffers.md) lets a packet lie anywhere in the caller's memory, and the [user stack decision](kernel-user-stack.md) gives desktop programs a 64 KiB stack. A 4 KiB file still took 16 reads, and the editor saved an 8 KiB text in 16 writes. On a version-2 volume each write is its own transaction.

The kernel copied each packet through an array on its stack. That stack is a single 64 KiB region shared by every system call, without a guard page, so the copy buffer cannot grow on it safely.

## Decision

`vfs::MAX_READ` and `vfs::MAX_WRITE` become 16 KiB. A read or write call moves at most that many bytes. Longer requests are refused with status 12, as before, without moving the cursor.

The kernel copies a packet through one static 16 KiB buffer instead of its stack. Only the VFS control call uses the buffer, and only while it holds the runtime lock, which admits one CPU at a time. Nothing called under that lock enters the VFS control call again. A version-2 write of up to 16 KiB stays a single transaction, because the volume's own transaction limit is 64 KiB.

Programs choose their own piece sizes below the limit. `nova-fs` and `nova-domains` keep one-page stacks and their earlier 256- and 512-byte pieces, so their frame counts and the quota scenarios are unchanged. Desktop Files reads a file for editing directly into its heap text and saves it in one write. Files preview and the Terminal read into arrays sized by their own display limits.

## Consequences

Desktop programs make one call where they made up to 32. A write that hits a quota now fails as a whole for up to 16 KiB, where 512-byte pieces could leave a longer prefix written. The boot file system also returns up to 16 KiB per read.

The static buffer serializes VFS copies on the runtime lock, which already serialized every VFS call. VFS calls served on other CPUs, or a lock split for storage, would need a buffer per CPU or per call. The cost of one large copy was not measured.
