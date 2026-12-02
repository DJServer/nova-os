# 0024. Grant directional IPC endpoints to a supervised worker

**Status.** Accepted.

**Decision.** Allow `init` to bind a pending worker to a fresh request and reply mailbox. Give each side exactly two directional endpoints. Attach the grant to the child identity and check task ownership at the existing IPC gate. The first request starts the worker with the new handle base in its register context.

**Consequences.** The worker's fault revokes both endpoints and discards pending data before reclaiming task memory. Clean exit lets `init` drain the final reply once. A replacement uses an independent grant even when the physical frames and scheduler slot are recycled. Rights are issued by a parent to its own pending worker.
