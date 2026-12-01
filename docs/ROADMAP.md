# Roadmap

| Milestone | Scope and evidence |
| --- | --- |
| 001 Genesis | Reproducible ELF boot, serial identity, checked memory report and terminal panic path under QEMU. See the acceptance record. |
| 002 Physical memory ownership (proposed) | Define a frame-ownership model against captured maps, construct a bounded allocator and test exhaustion, alignment and reservation handling. Measure allocation cost and space overhead on a stated configuration. |
| Following milestones | Establish private page tables and fault reporting before introducing protection domains. Add execution contexts, capability checks and IPC with negative authorization tests. Place the first service behind that boundary before generalizing the interface. |

SMP work requires per-CPU ownership and interrupt-safe primitives. Scheduler policy, message formats and capability representation remain open until there are concrete clients and workloads.
