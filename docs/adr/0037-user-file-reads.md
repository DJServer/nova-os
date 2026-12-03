# 0037. Read saved named files from a user process

**Status.** Accepted.

**Decision.** Add task-control operation 11 for shell children. Use a bounded stack packet containing the name followed by space for the result. Check its entire virtual range and copy from the latest validated directory without mutating the disk or using the shell transfer buffer.

**Consequences.** A user application can read existing named text files directly. The library stages the packet and reports a short destination without modifying the caller’s output. Writes and deletes continue through the shell gate. The data-disk format and snapshot recovery rules stay compatible.
