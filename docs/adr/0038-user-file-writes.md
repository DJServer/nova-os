# 0038. Grant file write access at process launch

**Status.** Accepted.

**Decision.** Extend the shell launch path with an explicit write grant stored in the live child state. Reuse the bounded stack packet for a file name followed by replacement text. Apply the same directory validation, snapshot selection, alternate-sector commit and flush as shell writes.

**Consequences.** An application can create or replace a named file only when the shell grants write access for that launch. The grant ends with the child. The kernel validates the packet and text before publishing a snapshot. Existing saved files and their recovery format remain compatible.
