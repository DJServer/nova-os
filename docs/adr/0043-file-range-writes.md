# 0043. Update saved files by byte offset

**Status.** Accepted.

**Decision.** Add a write operation for 1–256 bytes through the existing writer grant and stack packet. Apply the patch to the validated file and publish the updated directory through the existing snapshot commit. Allow extending the file from a valid offset, including EOF, within the normal size budgets.

**Consequences.** A task can change part of an existing saved file without resending its other bytes. A rejected write leaves the latest snapshot intact. Each successful call publishes one update independently.
