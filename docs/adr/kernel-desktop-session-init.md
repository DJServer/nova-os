# Kernel decision — The desktop session's init

## Context

[Session roles](kernel-session-roles.md) made a parent's rights follow its authority rather than its slot. The desktop server still ran as the first task of the console's Desktop program, and the kernel console restarted it after a fault. The console's restart decision depended on which program ran and which slot faulted, and it threw away the whole program, so nothing in user space could own a session's lifetime.

## Decision

**An init task leads the program.** `run desktop`, and the `desktop` boot option, start `session.elf` as the Desktop program's first task. Its authority is console output, `CHILDREN` and the new `SESSIONS` right; it holds neither the display nor buffers, packages or files. The catalog of the desktop image carries `session.elf` as its fifth and last entry, so the indices of the other entries stay put; the RAM filesystem's file limit grows from four to five for it.

**The server is a child that leads its own session.** Desktop session spawn (task-control operation 90) is the only call that `SESSIONS` allows. It starts `desktop.elf` in a paged child slot with `Authority::DESKTOP_SERVER`: the server's previous authority plus `LEADER`. `Grant::DesktopSession` is the only grant that yields `LEADER` or a role's own right, and only a `SESSIONS` holder may give it. Neither the Terminal nor the server may start `session.elf`. The server's clients, and the programs its Terminal runs, are its own children as before, in paged slots and pinned to the BSP.

**Restarts move to user space.** The init waits for the server with a blocking detailed wait. A fault or exit status 2 restarts the server, at most twice per run, with the console messages the kernel printed before. When the budget is spent the init prints the failure and exits with status 3 (`DESKTOP_EXIT_FAILED`). The console then prints its help hint and returns to the prompt without a "Desktop closed." line. The kernel console no longer counts desktop restarts.

**One blocking waiter.** The kernel still has one waiter, which wakes the program's first task. Only that task blocks in a wait. Any other parent, such as the desktop server, polls.

## Consequences

The server's task and child numbers change: the init is task 1, the server is child 2 in the first paged slot, and the clients start at child 3. Within one `run desktop`, child ids now keep growing across restarts, because a restart no longer starts a new program. The QEMU scenarios follow these numbers.

A restart keeps the init's frames and the program's run queue. The server's retirement cancels its clients and frees its buffers and display grant before the init sees its completion. The `desktop-recovery` scenario checks this for each failure path.

The shell still runs alone as its own program. A later step can let an init start a shell session beside the desktop. That needs per-session waiters and console ownership in place of the runtime's single ones.
