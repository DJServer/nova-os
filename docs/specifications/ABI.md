# ABI boundaries

The pinned Limine x86_64 handoff is the only external binary interface. `nova_abi::Region` represents its memory descriptor layout. The boot crate owns the response headers, pointer array access and assembly request records. The kernel receives a view of its own descriptor buffer, the physical range occupied by the linked executable and the loader's direct-map offset.

These Rust types can evolve with the workspace. There is no published syscall ABI, userspace calling convention or wire format. Future interfaces need an explicit consumer, versioning policy and a way to reject unsupported input.
