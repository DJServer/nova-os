# ADR 0082 — Serve system calls from AP tasks

A task that runs on an application processor ends its slice at each system call, as [ADR 0080](0080-ap-user-dispatch.md) defines. The AP that ran the slice settles the call before it releases the task. After the switch back to the bootstrap root, the AP unpins the task's root but still owns its execution. It reads the stop, sets the call's status in the saved context and only then releases the task. It acts on its decision afterwards: it queues the task where the outcome belongs or records the task as finished. No other CPU can claim the task while its status is changing.

Queued tasks hold no capabilities. The AP therefore serves only calls that need no kernel object:

| Call | Outcome |
| --- | --- |
| Task control, yield | The AP returns `TASK_OK` and puts the task at the tail of the run queue. |
| Task control, any other operation | The AP returns `TASK_DENIED` and queues the task again. Spawning, heap changes and the other operations need the BSP's task table. |
| IPC and service calls | The AP returns the IPC `DENIED` status and queues the task again. |
| Console write | The AP hands the task to the BSP through a second bounded queue. |
| Exit | The task leaves the queue. |
| Any other vector | The AP records a failure, and the task leaves the queue. |

The BSP owns the UART. It takes a forwarded task from the service queue, claims execution as in [ADR 0079](0079-scheduler-ownership.md) and checks the byte in RDI with the same rule as the BSP's console gate: a newline or printable ASCII. It sets the status, releases the task, puts it on the run queue and wakes an idle AP. The startup probe collects each task's bytes into a line and prints it whole, so lines of different tasks do not interleave. The BSP polls the service queue while the probe runs. An interrupt-driven service, and console permissions per program, can replace polling once ordinary tasks move onto the queue.

A local interrupt can also end a slice. The timer preempts a slice. A wake IPI can arrive during a slice too: a producer takes an announced CPU from the idle set at the moment that CPU finds the work itself, withdraws and enters ring three. The trap entry acknowledges the interrupt. Wake, timer and shootdown stops all requeue the task, and the slice counts as interrupted. This also applies to the [ADR 0081](0081-cross-cpu-run-queue.md) tasks. One of them can thus run more than four slices if an interrupt ends its fourth slice before the exit call.

The startup probe queues one task per CPU slot, each in a system-call mode. A task yields three times, writes `hello` and its identifier byte by byte, writes one invalid byte and asks to spawn a program. It checks every status and keeps a per-task marker in RBX and XMM1 across all calls. The BSP checks each task's exit, every line, the totals of yields, denials, writes and rejections, and that every slice ended in a call or an interrupt. It then retires the tasks and reclaims their frames.
