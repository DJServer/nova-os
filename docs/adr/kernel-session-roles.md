# Kernel decision — Session leaders and parent roles

## Context

After [task authority](kernel-task-authority.md) and [session parents](kernel-session-parents.md), the kernel still decided what a parent may do from two facts that an init cannot change: which program the console started and whether the caller sits in slot 0. A desktop server or a shell started by an init, as a child, would lose every call that only "the program's first task" may make, and its spawns would follow whatever program happened to run. This is the first step of the third stage of that work: an init that starts the shell and the desktop as sessions of their own.

## Decision

**Session leaders.** `Authority::LEADER` marks a session's first task. Beyond the calls of a nested parent (spawn with arguments or a package, name catalog entries, wait, read output, write and close input, cancel), only a leader makes the other task-control calls its role allows: shared buffers, IPC grants, packages, storage, console input and closing desktop clients. Today a program's first task leads when it may have children; no child ever holds `LEADER`, and no grant gives it. A later init will be the only parent able to start a leader.

**Roles from authority.** The spawn policy no longer matches the running program or the caller's slot. It derives the caller's role from its authority: the manager (`MANAGER`), the shell (`SHELL`), the desktop server (`DESKTOP`), the desktop Terminal (a parent that does not lead), a domain supervisor (a leader with `DOMAINS`), or a probe program's first task, whose program still names its policy. The checks that named slot 0 test the caller now: console input, storage and package changes need the shell to be the only live task; the package listing needs the caller to own the display; buffers, client closing and the manager's console polling and domain spawns act for the calling leader.

**Unchanged.** Which tasks a program starts, where its children's slots are, its child capacity, scheduling, the single blocking waiter and the console's desktop restart still follow the program. They are the next steps.

## Consequences

No behaviour changes: every leader is still slot 0, and the roles map one to one onto the programs that start them. The full test suite checks this.

The desktop server's and the shell's rights now hold wherever they run, which an init needs before it can start them as children.
