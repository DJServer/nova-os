# 0040. Rename and remove saved files from writer tasks

**Status.** Accepted.

**Decision.** Use the existing launch-time file writer grant for two additional task-control operations. Validate the source name and any destination name in the caller's private stack packet. Update only the validated directory in memory and publish it with the existing alternate-sector commit and flush.

**Consequences.** Applications can remove a file or change its name. A rename retains the data and entry position. Destination conflicts, invalid names and exhausted space leave the previous directory snapshot intact. The disk and the grant lifecycle retain their existing formats.
