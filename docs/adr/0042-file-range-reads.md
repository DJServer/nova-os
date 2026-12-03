# 0042. Read saved files by byte offset

**Status.** Accepted.

**Decision.** Add an offset-based read operation with a 256-byte maximum transfer. Reuse the read-only stack packet and directory validation. Return a short count when the file ends and zero at or beyond EOF. Retain the original whole-file read contract.

**Consequences.** Applications can read only the bytes they need or stream a complete file. Each call reads a validated snapshot and carries its own offset. The Rust cat example prints each chunk from the stack, keeping its storage use independent of the total file size.
