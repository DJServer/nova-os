# 0010. Authorize a bounded mailbox by task identity

**Status.** Accepted.

**Decision.** Provide one nonblocking slot for a 64-bit word. Grant task 1 send rights and task 2 receive rights. Resolve each caller from the active CR3 before applying its kernel-owned capability. Use a returning interrupt gate and register arguments. The bootstrap CPU owns the mailbox while interrupt and terminal gates keep maskable interrupts disabled.

**Consequences.** The first task gives the second a concrete message to consume across its separate address space. A full slot preserves the pending word. Sender exit lets the receiver drain that word and receiver exit drops pending data. Dynamic endpoint creation, handle transfer, blocking, and arbitrary message buffers remain outside this demonstration.
