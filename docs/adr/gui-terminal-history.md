# GUI decision — Terminal history across sessions

Updated by [ADR 0135](0135-isolation-regressions.md). The current writer publishes one zero-padded record per save and blocks ordinary opens of the system history.

## Context

The desktop Terminal kept its command history only while its window was open. Closing the window, leaving the desktop or restarting lost it, unlike the shells users know. The Terminal reads `/data` but may not write it, and the programs it runs inherit that read access.

## Decision

**A kernel record, not write access.** The kernel gains one operation, Terminal history (89), that loads or replaces a single record, `system/terminal-history` on the data volume, as Desktop's theme preference does. The Terminal gets no general write access to `/data`, and the record is not writable through any VFS path. Only the Terminal itself may call it: the caller must hold both the Terminal's VFS authority and the right to spawn. Programs the Terminal runs inherit the VFS authority but never the right to spawn, so they can neither read nor replace the history.

**Format.** The record is the version tag `NOVAHS\x01`, the history's length as two little-endian bytes, its FNV-1a checksum as four, then the history: at most 2048 bytes of command lines in the Terminal's character cells, each ended by a line feed. Saving writes the header and then the lines; a write torn between them fails the checksum and loads as no history. The file keeps the length of its longest history, so a shorter one needs no truncation. The kernel refuses bytes that are not such lines.

**Behaviour.** A new Terminal window loads the history before its first prompt, so Up recalls commands of earlier windows and sessions, oldest dropped first when 2048 bytes are full. Each entered command that changes the history saves it at once. `history -c` clears it, saved copy included. Without a writable volume the Terminal works as before and the history lasts as long as its window; the kernel logs the failure.

**Logging.** The kernel logs each load and save with its byte count, never the commands.

## Consequences

The Terminal remembers commands across windows, desktop sessions and restarts.

Limits:

- Every desktop user shares one history; there are no user accounts yet.
- Commands are stored in clear text. A secret typed as an argument stays in the history until `history -c` or until newer commands push it out.
- Each command costs a write of up to about 2 KiB to the volume.
- The boot console's shell keeps no history.
- Two Terminal windows each keep their own history in memory; the last one to save wins.
