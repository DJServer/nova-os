# Kernel decision — Task authority

## Context

The kernel runs one program at a time. The console chooses a `Program` variant, and the kernel decided what each system call may do from that variant and the caller's slot: the shell's first task may read the console, a shell child spawned as a file writer may write files, any task of a domain supervisor program may use mailboxes, and so on. About thirty checks in the task-control, VFS, buffer, display, domain, mailbox and disk I/O paths had this form.

A system that starts its services and sessions from an init task, and runs the desktop and a shell at the same time, cannot ask which program runs. It must ask what the calling task was given. This decision is the first step of that change, which replaces the `Program` enum with an init task that hands out capabilities. It changes no behaviour.

## Decision

Each task record holds an `Authority`, a set of rights from `nova_abi::authority`, fixed when the task starts and cleared when it retires:

| Right | Allows |
| --- | --- |
| `CONSOLE_OUTPUT` | console writes |
| `CHILDREN` | the task-control calls of a parent |
| `SHELL` | console input, legacy storage, package management and detailed waits; granting file, network and display access |
| `DESKTOP` | closing and polling clients and listing packages; granting Terminal and Files access |
| `CATALOG` | naming the RAM filesystem's executables |
| `DISPLAY` | attaching the display |
| `FILE_READ`, `FILE_WRITE` | the legacy saved-file calls, and `/data` writes |
| `UDP`, `TCP`, `REPOSITORY` | the network calls and package staging |
| `VFS`, `VFS_TERMINAL`, `VFS_FILES` | the whole VFS, and the desktop clients' `/data` views |
| `BUFFERS` | shared buffers |
| `DOMAINS` | domain, mailbox and tenant namespace calls, and governed disk I/O |
| `CHILD_IPC` | IPC through the parent's child channels |

The tasks a program starts with take the authority of their role, as `kernel/src/tasks/authority.rs` lists it. A child's authority comes from `Authority::child`. A child inherits its parent's `VFS`, `BUFFERS`, `DOMAINS` and `CHILD_IPC` rights and always gets `CONSOLE_OUTPUT`. Its spawn grant adds one right set, and only a parent that holds `SHELL` or `DESKTOP` can grant the sets that belong to that role. A shell's children also read saved files. No child holds `CHILDREN`, `SHELL`, `DESKTOP` or `CATALOG`, so no child can grant anything but an ordinary spawn. The [session parents decision](kernel-session-parents.md) later gave the desktop's Terminal `CHILDREN` and `CATALOG`, so that it runs programs. A spawn whose grant the parent cannot give is refused with status 1, as the program check refused it before.

The checks named above test the caller's authority. Some conditions stay as they were, beside the authority check: the shell must be alone for console input, storage and package changes, and the desktop must own the display to list packages. A child's record no longer keeps its spawn grant, because its authority replaces it.

The `Program` variant still chooses each program's starting tasks and their roles, which spawn forms a role uses, which template a spawn loads, the probe programs' IPC grants, scheduling and logging behaviour, and exit markers. Those are policy of the session, not rights of a task, and later steps move them to init.

## Consequences

The rights a task holds are now explicit, and a host test checks the delegation rule: what a shell and a desktop server can grant, that no child holds a parent's calls, and that a child can grant only an ordinary spawn. Programs see the same results as before. The full test run checks that behaviour stays the same.

The next steps are to let an init task start the shell and the desktop as tasks with these authorities instead of as exclusive programs, and to give the first task of each session its own children, waiter and display ownership instead of the runtime's single ones.
