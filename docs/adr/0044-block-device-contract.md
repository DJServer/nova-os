# 0044. Use a block device for persistent storage

**Status.** Accepted.

**Decision.** The volume owns its sector device through a 512-byte block contract. A successful write includes the cache flush. The HAL implements this contract for the polled ATA controller. The kernel opens the controller under its existing exclusive access rules and maps storage errors to the task ABI.

**Consequences.** Snapshot logic can be verified with host devices that inject read and write failures. The on-disk records and user-visible status codes keep their existing meanings.
