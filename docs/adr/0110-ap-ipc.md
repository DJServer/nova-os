# ADR 0110 — IPC served on application processors

Roadmap item 7 requires that system calls, IPC and revocation be served on the CPU that runs a task. [ADR 0082](0082-ap-system-calls.md) let the AP that ran a slice serve a yield and deny every other task-control, IPC and service call. Console writes were handed to the BSP. [ADR 0109](0109-per-cpu-run-queues.md) gave every CPU its own run queue. A blocking receive therefore had nowhere to go on an AP: the task could neither wait off the queues nor be woken by a sender running on another CPU.

This milestone serves IPC between AP tasks on the APs, including a receive that blocks. The task parks off every run queue. The peer's send, or the peer's exit, wakes it on whichever CPU runs the peer. The BSP takes no part. Ordinary tasks still run on the BSP, and their IPC is unchanged.

## Channels

`smp::Channel` connects two tasks through two one-word `ipc::Mailbox`es:

- **Roles and mailboxes.** Role 0, the client, sends on mailbox 0 and receives on mailbox 1. Role 1, the echo task, does the reverse.
- **Handles and statuses.** The handles are the fixed ones of the demonstration pairs: the client sends on 0x10 and receives on 0x40, and the echo task receives on 0x20 and sends on 0x30. A wrong handle or direction returns Denied before a mailbox changes. Send, receive and receive-wait keep their statuses from the [IPC specification](../specifications/IPC.md).
- **Wait states.** Each role also has a wait state: none, parking, parked, woken or ready. `call` serves one call:
  - A receive-wait that finds its mailbox empty and open marks the role parking and asks the caller's CPU to park the task.
  - A successful send delivers the word to the peer if the peer is waiting, as a receive on its behalf. It reports whether the CPU that served the send must queue the peer.
- **Exit.** `close` serves a task's exit. It closes the task's send side and its receive side, and wakes a waiting peer with Closed.

Each channel sits behind a `SpinLock`. It is taken with interrupts masked, by whichever AP runs one of the pair's tasks, and no interrupt handler takes it. An AP holds at most one lock at a time. It releases the channel's lock before it takes a run queue's lock, so no lock order exists to violate.

## Parking without a lost or doubled wakeup

A parking task is still owned by the AP that served its receive. That AP must release execution before any CPU may run the task again. A sender on another AP may deliver in that window. The wait states hand the task over exactly once:

1. Under the lock, the AP that serves the receive marks the role parking. It then leaves the task out of every queue and releases execution ([ADR 0079](0079-scheduler-ownership.md)).
2. After the release, that AP calls `parked` under the lock:
   - Parking becomes parked, and the task waits off the queues.
   - Woken means a sender delivered in the window. Woken becomes ready, and this AP queues the task on its own queue.
3. A sender that finds the role parking leaves the reply as woken and queues nothing. A sender that finds it parked makes it ready and queues the task on the sender's AP's queue. That AP may wake an idle CPU to steal it ([ADR 0109](0109-per-cpu-run-queues.md)).
4. The AP that next runs the task takes the ready reply with `resume` before the slice and writes its status and value into the saved context.

Exactly one CPU queues a parked task: the one that finds it parked, or the one whose `parked` call finds it woken. A task that is none, parking or parked is never in a queue. `call`, `parked` and `resume` assert these states.

## AP tasks

- **IPC batch.** The run-queue probe gains an IPC mode. `USER_IPC_MODE` starts the user program's IPC task with its identifier in RDI. Odd identifiers are clients. Each even identifier is the echo task of the client below it. The batch rounds its task count down to an even number and resets every channel.
- **Client and echo task.** The client sends 1 to 16 in turn. After each send it waits for a reply one greater than its word. The echo task waits for each word, checks that it is the next in sequence and sends it back incremented. When the client exits after the last reply, the echo task's next receive returns Closed. The echo task checks that it saw all 16 words, and each task exits with `USER_IPC_MARKER` XOR its identifier.
- **Serving a call.** The AP that ran the slice decides its outcome while it owns the task:
  - A served call writes its reply and requeues the task on the AP's own queue.
  - A park leaves the task out of every queue.
  - An exit closes the task's channel side.
  - When a send or an exit wakes the peer, the same AP queues the peer.
- **Counters.** The probe counts delivered words, parks and wakes. It also counts the wakes queued on another CPU than the one the task parked on, and the receives that returned Closed.
- **Other batches.** Every other batch still denies IPC on the AP as in ADR 0082.

With 256 vCPUs, `AP IPC: 4 pairs exchanged 128 messages on 15 APs; 90 receives parked and 90 woken, 79 on another CPU; 4 receivers saw the sender's exit; 48 frames reclaimed.`

## Checks

- **Kernel probe.** The BSP checks every task's exit marker and the totals: each task sends once per round, every park is woken exactly once, and every echo task sees Closed. A failed check keeps the batch's frames reserved.
- **QEMU.** `cargo xtask test-cpu-topology` and `cargo xtask test-cpu-scale` require the probe line on 4, 8, 16 and 256 vCPUs, with the exact message, Closed and frame totals and equal parks and wakes. The one-vCPU guest and the guests without an AP handoff must not print it.
- **Host tests:**
  - delivery to a parked receiver, and to one that is still parking;
  - Closed on exit, and Denied for a wrong handle;
  - 64 pairs that exchange 200 rounds each on four threads, each parking and waking through the same protocol as the APs.

## Consequences

- Blocking IPC between tasks no longer needs the BSP. A parked task costs nothing until its peer acts. Its wakeup lands on the waker's CPU, where the waker's next receive usually parks.
- The channels are fixed, one per probe pair, and their handles are fixed too. Capability tables, mailbox records and revocation for ordinary tasks stay on the BSP until ordinary tasks run on APs. Serving those there, and placing and balancing ordinary tasks across the per-CPU queues, remain for item 7.
