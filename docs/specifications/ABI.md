# ABI boundaries

The pinned Limine x86_64 handoff is the only external binary interface. `nova_abi::Region` represents its memory descriptor layout. The boot crate owns the response headers, pointer array access and assembly request records. The kernel receives a view of its own descriptor buffer, the physical range occupied by the linked executable and the loader's direct-map offset.

These Rust types can evolve with the workspace. The built-in payload starts with its task ID in RDI and reports a test marker in EAX through interrupt vector 0x80. This gate completes the current task in the demonstration.

The experimental mailbox gate uses interrupt vector 0x81. RAX selects send (1) or receive (2), RDI carries the caller-local capability handle, and RSI carries the word to send. On return, RAX contains the status and RDX contains the received word on a successful receive or zero otherwise. The gate preserves the other general-purpose registers and restores the user flags and stack.

Vector 0x82 takes no arguments and dispatches the fixed service once from the client. It returns success to the client after the service stops and restores the other general-purpose registers, user flags and stack. A call from the service or a repeated client call returns denied. The client inspects the reply mailbox to distinguish a reply from closure without a reply.

| Status | Value |
| --- | --- |
| Success | 0 |
| Denied | 1 |
| Full | 2 |
| Empty | 3 |
| Closed | 4 |
| Invalid operation | 5 |
