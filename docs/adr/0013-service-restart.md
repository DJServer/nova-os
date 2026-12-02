# 0013. Restart the built-in service on reclaimed frames

**Status.** Accepted.

**Decision.** Allow the client to request one restart after the first service exits or faults. Under the bootstrap root, take the five just-retired frames from the allocator's returned-frame pool. Build fresh page tables and an empty stack using the same layout as initial boot. Replace both mailboxes and issue handles for the new generation before returning to the live client.

**Consequences.** The same physical CR3 can identify the replacement without preserving IPC authority from the previous service. The client decides whether to retry a request after observing a closed reply mailbox. Restart relies on serialized allocation on the bootstrap CPU and the returned-frame stack order. The generation encoding is scoped to this pair of fixed tasks.
