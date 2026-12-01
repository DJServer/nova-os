# 0007. Deliver double faults on a dedicated stack

**Status.** Accepted.

**Decision.** Load a kernel-owned 64-bit TSS and point its IST1 entry at a dedicated 16 KiB stack. Set the vector 8 gate to IST1. The private page tables leave a 4 KiB guard below that stack unmapped. The BSP owns the tables and the stack throughout startup and after reloading CR3.

**Consequences.** The double-fault handler can report an exception frame when the ordinary stack cannot accept one. It halts after the diagnostic. Other exceptions continue using the current stack. A hardware regression probe switches RSP above the guard and reads from it, so delivery of the resulting page fault also faults and reaches vector 8.
