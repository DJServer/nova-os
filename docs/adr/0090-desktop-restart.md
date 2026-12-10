# ADR 0090 — Desktop restart after a server fault

The [desktop recovery decision](gui-desktop-recovery.md) extends this policy to server-reported recoverable errors.

Since [ADR 0086](0086-client-surfaces.md), a fault in the desktop server ends the desktop. Its retirement releases the display, destroys the surface buffers and cancels the clients, and the boot console prints `Desktop finished with errors.` and waits for a command. The roadmap asks for the server to be supervised and for a return to the console if the desktop cannot restart ([roadmap](../ROADMAP-DESKTOP-PREVIEW.md#nova-desktop)). This milestone makes the boot console restart a faulting server a bounded number of times.

## Supervisor

The roadmap names `init` as the supervisor. The desktop is a top-level program that the boot console starts with `run desktop`, and `init` is another top-level program, so the two never run together. The boot console starts and reports every top-level program, so it supervises the desktop here. Moving the desktop under `init` stays open.

## Restart rule

- **What counts.** Only an exception in the server task restarts the desktop. The kernel records that the program's first task faulted and hands that to the console along with the existing clean flag. An exit with any status, a client fault and Escape do not restart it.
- **Budget.** `run desktop` allows two restarts. After a fault the console prints `Desktop faulted; restarting (N of 2).` and starts the desktop program again from the RAM filesystem. A third fault prints `Desktop faulted and could not restart.` and returns to the prompt. The next `run desktop` starts with a full budget. The budget counts faults since the command, not within a time window.
- **Clean start.** The console restarts the program only after the final retirement: the display is released, both surface buffers are destroyed and the clients are cancelled, exactly as for any other end of the program. The restarted server attaches the display, creates new surfaces and starts new clients, so nothing from the faulted run survives except the console history.

The counter is owned by the boot console on the BSP and only touched with interrupts masked and no task alive.

## Test trigger

The desktop probe image builds `desktop.elf` with the user feature `desktop-fault-probe`. In that build, the server faults with an invalid opcode when it reads a grave accent. Other images do not contain the trigger.

## Test

`cargo xtask test-desktop` keeps the phases of Milestones 085 to 088 and then adds:

1. `run desktop`, then a grave accent in each of three runs. The first two faults must each print the restart line with the right count, and each restarted run must open and report both clients' first frames. The third fault must print `Desktop faulted and could not restart.` and return to the prompt.
2. The three runs must show three server faults, three display releases, six client cancellations and six buffer destructions, and no `Desktop closed.`, no `Desktop finished with errors.` and no third restart.
3. A new `run desktop` must restart once more after a fault, which shows the fresh budget, and the restarted server must close normally on Escape with `Desktop closed.`.
