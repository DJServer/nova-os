# ADR 0115 — An idle BSP beside lent tasks

[ADR 0114](0114-mailbox-waits.md) let tasks wait on mailboxes. The BSP had no idle loop, so when its own task waited and nothing was queued, it called a lent task back from its AP and ran it itself. In the four-vCPU domain guest, the relay's waits therefore all ran on the BSP, and no wait was served on an AP. A tenant's work should stay on the CPU that runs it, and CPU time accounting (item 8) needs to tell an idle BSP from a busy one. This milestone lets the BSP idle instead.

## The rule

The BSP's current task stops in three cases:

- it waits on a mailbox;
- it waits for a child that waits on a mailbox;
- it retires.

The BSP then takes its next task:

1. **A queued task.** The head of its run queue runs.
2. **A lent task exists.** The BSP idles. A lent task runs on an AP and will come back, or it will answer a waiter. Either queues a task.
3. **Nothing is queued or lent.** Every live task waits, and the parked waiter with the lowest slot is answered with empty, as in ADR 0114.
4. **No task is live.** The program ends.

The BSP no longer calls a lent task back to have something to run. It still recalls a task when it must change it: to change its address space, to retire it, or to run a child that its parent waits for (ADR 0112).

## Idling

The BSP idles inside the gate of the call that stopped its task, in ring zero with interrupts masked. Before its first idle poll, it leaves the current task: it switches to the bootstrap root and releases the task's execution. An answered waiter may then be lent to an AP without the BSP holding it. When a task arrives, the BSP claims it and loads its root, as on any switch.

The idle loop reads the run queue's length without the kernel lock, which the APs need, and pauses between reads. After 256 empty reads, or as soon as a task is queued, it takes the lock and applies the rule again. The check under the lock is what notices that the last lent task parked instead of queuing. In that case nothing is lent any more, and the deadlock rule applies.

Interrupts stay masked while the BSP idles. The PIT tick stays pending and arrives when the next task enters ring three. Nothing else needs the tick while the BSP idles: idling needs an empty run queue, so there is nothing to lend. The idle BSP spins rather than halts, because a halt with interrupts masked never wakes, and the ring-zero timer path expects a user frame. A halting idle loop with its own context remains for CPU time accounting.

## Counting

The loan report adds `and idled N times beside lent tasks`. N counts each time a stopped task left the BSP idle at least once.

## Proof workload

The domain guest's relay step from ADR 0114 makes the supervisor wait for each reply while the relay is lent. The four-vCPU domain harness now requires that the BSP idled and that APs served mailbox waits.

## Results

QEMU TCG on a macOS arm64 host, four vCPUs:

- **`run domains`.** 105 lent slices, against 49 in Milestone 114. The APs served 105 calls, 9 of them waits, where Milestone 114 served none. The BSP idled 7 times and recalled 7 running tasks, against 10.
- **`run tenants`.** The BSP never idled: when its supervisor waits for a reply, other echo tasks are queued. 149 lent slices, and 64 waits served on APs.

## Consequences

- A lent task stays on its AP while the BSP has nothing else to do. The supervisor's mailbox waits no longer pull the relay onto the BSP.
- An idle BSP spins with interrupts masked, so it burns its CPU and delays its PIT tick until it runs a task again. A halting idle context, and per-CPU queues that let APs take queued tasks themselves, remain for item 7 and CPU time accounting.
