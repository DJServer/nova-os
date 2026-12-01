# 0009. Give each built-in task its own address space

**Status.** Accepted.

**Decision.** Build two task roots before retiring the loader mappings. Copy the kernel root's supervisor upper-half entries into both roots. Map the same immutable payload and a separate zeroed stack frame in each task's lower half. The bootstrap CPU selects each root with CR3 and identifies the completed task by the hardware root on entry through the terminal gate.

**Consequences.** Both tasks can use the same virtual stack address without sharing its contents. The test runs both tasks in exit order on one CPU. Stack frames and roots stay allocated through halt. Preemption, task loading, resource reclamation and capability-checked IPC remain separate work.
