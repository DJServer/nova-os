# Interprocess communication

The bootstrap demonstration uses one request mailbox from the client to the service and one reply mailbox in the reverse direction. Each holds at most one 64-bit word. The kernel identifies the caller by its active CR3. In generation 1, the client owns handle 0x10 to send requests and 0x40 to receive replies. The service owns handle 0x20 to receive requests and 0x30 to send replies. A wrong handle or direction returns denied before changing either mailbox or registering a wait.

A send to a full mailbox returns full and preserves the pending word. A nonblocking receive with a live sender and no pending word returns empty. A blocking receive first checks for pending data or closure. When the mailbox is empty and open, the kernel saves the receiver's context and switches to the runnable sender. If the sender has not started or is waiting, the receive returns Would block. The sender's next successful send consumes the pending word into the saved receive result and makes the receiver runnable. Each mailbox has one receiver.

Task exit or fault revokes that task's endpoint rights before reclaiming its memory. Sender exit lets the receiver drain a pending word and wakes a blocked receiver with Closed if no word is pending. Receiver exit discards a pending word. Reads after draining and sends to a closed mailbox return Closed. When the demo client exits, the kernel cancels any unfinished service and drops its saved wait.

The typical client sends an unsigned 64-bit integer, starts the service asynchronously and waits for the reply. The service consumes the request and replies with the integer incremented modulo 2^64. It then exits. The synchronous dispatch operation remains available.

After the first service stops, the client can request one replacement. This resets both mailboxes, increments their generation from 1 to 2 and establishes the replacement's rights. Generation 2 adds 0x100 to each original handle. Old handles are denied even when the replacement uses the same physical paging root.

The interface passes values in registers and uses fixed kernel storage on the bootstrap CPU. See [the register protocol](ABI.md) and [ADR 0010](../adr/0010-capability-mailbox.md).
