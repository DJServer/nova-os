# ABI boundaries

The only binary interface consumed by Genesis is the pinned Limine x86_64 handoff. Its memory descriptor layout is represented by nova_abi::Region. The boot crate owns the response header, pointer array access and assembly request records. The kernel receives a Rust summary containing a descriptor count and a usable byte count.

These Rust types can evolve with the workspace. There is no published syscall ABI, userspace calling convention or wire format. Future interfaces need an explicit consumer, versioning policy and a way to reject unsupported input.
