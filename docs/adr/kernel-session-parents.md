# Kernel decision — Parents beyond a program's first task

## Context

Only a program's first task could have children. The kernel kept one set of child records for the whole program, let only slot 0 make task-control calls, and asserted that no other task held the `CHILDREN` authority. A desktop window therefore could not run anything, and the desktop Terminal had only its own built-in commands. A usable desktop needs a Terminal that runs programs and shows their output, and the planned init needs sessions whose first tasks are not slot 0. Both need a task other than slot 0 to be a parent.

This is the second step after [task authority](kernel-task-authority.md) towards an init that starts the shell and the desktop as tasks of their own sessions.

## Decision

Every task record keeps the slot of the task that spawned it, until that parent collects it. Task-control calls act for the calling task, which must hold `CHILDREN`. A parent finds, waits for, reads and cancels only its own children, by child ID.

The desktop's Terminal is the only child that holds `CHILDREN`. Its spawn grant gives it `CHILDREN` and `CATALOG` along with its read-only `/data` view. A child of the Terminal takes an ordinary grant: console output, the inherited `BUFFERS`, and the Terminal's read-only view, which children now inherit. It holds no `CHILDREN`, so the nesting ends there. The rules are in `nova_abi::authority`, and host tests check them.

A parent other than a program's first task may make only these calls: spawn with arguments from the RAM catalog, except the shell and the desktop image; spawn an installed package with arguments; name catalog entries; wait; read output; cancel. Every other task-control call, among them buffers, IPC grants, packages, storage and console input, stays with the first task and returns `TASK_DENIED` to the Terminal. The Terminal runs one program at a time, and the desktop's task quota counts one program per window beyond its eight clients.

**Output.** The program's console writes, by piece and by byte, go to a 4 KiB ring that the kernel assigns at spawn, one of eight, instead of the serial console. A piece that does not fit waits: the kernel moves the saved RIP back to the `int` instruction and runs another task, so the write executes again when the program runs next. The Terminal reads the ring with `TASK_READ_OUTPUT` (82). The ring outlives the program until the Terminal collects it, and a wait returns `TASK_BUSY` while bytes are left. Nothing is lost and nothing reaches the serial console. The ring bytes are a kernel static that only the code holding the runtime lock reaches.

**Waits** of such a parent never block. They return `TASK_BUSY` while the child runs, because the Terminal must keep serving its window. A blocking wait remains the shell's, with one waiter for the program's first task.

**Cancel** (`TASK_CANCEL`, 83) stops a live child with its own children. A cancelled or retiring task first cancels its live children and drops all its child records, since no task is left to collect them. Closing the Terminal's window therefore stops the program it runs.

The Terminal's `run NAME [ARGS]`, or simply `NAME [ARGS]` for a name that is not a built-in command, starts a catalog program, with or without its `.elf` suffix, or else an installed package. Its output appears in the window, the prompt returns when it ends, and a line reports a failure, fault or stop. Escape stops the running program, where the session forwards Escape to the window.

The kernel reports `Task output: id=N bytes=B waits=W` when the Terminal collects a program, which the tests use as evidence.

## Consequences

The Terminal is now a real command window: it runs catalog programs and installed packages and shows their output. The tests run catalog programs; no test yet runs an installed package from the Terminal. A parent other than slot 0 exists, so a later init can start the shell and the desktop as parents of their own sessions without another change to the child records.

Limits of this step:

- A program cannot read keyboard input from the Terminal. There is no standard input yet.
- A window application started from the Terminal, such as `notes`, waits forever for a surface that only the desktop server grants. Escape or closing the window stops it.
- The Terminal runs one program at a time, without pipes or background jobs.
- Output waits by retrying the call after other tasks run, which costs a task switch per retry while the ring is full. A flood of 7,100 bytes waited 5 or 6 times in the tests.
- Only a desktop client can be a nested parent. The shell, init and the domain supervisor are unchanged.
