# ABI boundaries

The pinned Limine x86_64 handoff is the only external binary interface. `nova_abi::Region` represents its memory descriptor layout. The boot crate owns the response headers, pointer array access and assembly request records. The kernel receives a view of its own descriptor buffer, the physical range occupied by the linked executable and the loader's direct-map offset.

These Rust types can evolve with the workspace. The built-in payload starts with its task ID in RDI and reports a test marker in EAX through interrupt vector 0x80. This gate completes the current task in the demonstration. A public syscall ABI, userspace calling convention and wire format remain future work.
