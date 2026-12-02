# 0023. Supervise two services in user mode

**Status.** Accepted.

**Decision.** Start `init` as a user task from the console. Give it two child slots and authority to start the health and checked-increment worker modes from the validated demo ELF. Keep exit status and identity per child. Let `init` and its children yield through the task-control gate while the timer scheduler remains active.

**Consequences.** The faulting worker is retired by the kernel. User code observes the fault and starts the replacement with a new ID. The health service remains runnable under the same ID and root until `init` exits. This iteration passes the worker request as a startup argument. Service discovery and distribution of IPC endpoint rights are later work.
