# Interprocess communication

The bootstrap demonstration uses one request mailbox from the client to the service and one reply mailbox in the reverse direction. Each holds at most one 64-bit word and never blocks. The kernel identifies the caller by its active CR3. In generation 1, the client owns handle 0x10 to send requests and 0x40 to receive replies. The service owns handle 0x20 to receive requests and 0x30 to send replies. A wrong handle or direction returns denied before changing either mailbox.

A send to a full mailbox returns full and preserves the pending word. A receive with a live sender and no pending word returns empty. Sender exit lets the receiver drain a pending word. Receiver exit discards a pending word. Reads after draining and sends to a closed mailbox return closed.

The client sends an unsigned 64-bit integer and can dispatch the service synchronously or make it runnable for the next timer interrupt. The service consumes the request and replies with the integer incremented modulo 2^64. It then exits. If it faults before replying, the kernel closes its side of both mailboxes and resumes the client, which reads closed from the reply mailbox. With asynchronous launch, a receive before the service replies can also return empty.

After the first service stops, the client can request one replacement. This resets both mailboxes and increments their generation from 1 to 2. Generation 2 adds 0x100 to each original handle. Old handles are denied even when the replacement uses the same physical paging root.

The interface passes values in registers and uses fixed kernel storage on the bootstrap CPU. See [the register protocol](ABI.md) and [ADR 0010](../adr/0010-capability-mailbox.md).
