# 0039. List saved files through one snapshot

**Status.** Accepted.

**Decision.** Add a read-only task-control operation for shell children. Encode each saved file’s name and size from one validated directory snapshot and copy the result to a bounded buffer on the caller’s stack. Make a short buffer fail before copying any entries.

**Consequences.** Applications can enumerate saved files without probing names or holding a cursor in the kernel. They receive one stable copy and can obtain a fresh view with another call. The on-disk directory format is retained.
