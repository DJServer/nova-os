# Interprocess communication

The bootstrap demonstration has one directed mailbox from task 1 to task 2. It holds at most one 64-bit word and never blocks. The kernel identifies the caller by its active CR3 and grants task 1 send access and task 2 receive access. Handles are interpreted in the caller's capability table. A wrong handle or direction returns denied before changing the mailbox.

A send to a full mailbox returns full and preserves the pending word. A receive with a live sender and no pending word returns empty. Sender exit closes sending and lets the receiver drain the pending word. Reads after draining return closed. Receiver exit discards the pending word and closes the mailbox. A fatal task fault terminates the bootstrap run after closing that task's side.

The interface passes values in registers and uses fixed kernel storage on the bootstrap CPU. See [the register protocol](ABI.md) and [ADR 0010](../adr/0010-capability-mailbox.md).
