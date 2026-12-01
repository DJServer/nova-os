# Vision

NovaOS aims to confine privileged code to the mechanisms that require it. The long-term kernel will manage address spaces, execution contexts, IPC and capability enforcement. Drivers and system services should run in separate protection domains, with authority conveyed explicitly. A service failure should be recoverable without resetting unrelated domains.

Genesis establishes the first observable boundary. Firmware and a separate loader transfer control to an independent Rust ELF, which inspects physical memory without allocating it. This gives later milestones a hardware-backed regression test. Isolation, availability under faults and throughput require evidence from later implementations.
