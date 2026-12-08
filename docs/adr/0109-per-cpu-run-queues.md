# ADR 0109 — Per-CPU run queues

Roadmap item 7 moves ordinary tasks onto per-CPU run queues. [ADR 0108](0108-cpu-topology-scale.md) brought up the 256 logical CPUs of [ADR 0098](0098-target-server-profile.md). Two schedulers still did not fit that machine:

- **The BSP scheduler** found the next ready task by scanning every task slot after the current one, up to 1024 slots on each timer tick, block and exit. ADR 0098 rule 3 requires scheduling to cost at most O(log n) in the tasks.
- **The AP tasks** shared one FIFO behind one lock ([ADR 0081](0081-cross-cpu-run-queue.md)). On 256 CPUs every AP would contend for that lock.

This milestone gives every CPU its own run queue and uses it in both places. Ordinary tasks stay on the BSP. Serving their system calls, IPC and revocation on the CPU that runs them is the next step of item 7.

## The queues

`smp::CpuQueues<SLOTS>` holds one FIFO of task slots for each of the 256 CPU slots:

- **One lock per CPU.** Each queue has its own spin lock and its ends: head, tail and length. Every operation holds at most one lock at a time, so no lock order exists to violate.
- **Intrusive links.** Each task slot has a link with its previous and next slot and the CPU whose queue holds it, all atomics. A slot is in at most one queue. An unqueued slot's link belongs to the slot's owner, who alone may queue it. A queued slot's link belongs to the holder of that queue's lock. Clearing the CPU with release ordering hands the link back to the next owner.
- **Constant time.** Push appends at the tail, pop takes the head, and remove takes a known slot from whichever queue holds it. Each costs O(1). Remove reads the slot's CPU, takes that queue's lock and checks again, because the slot can move in between.
- **Stealing.** An `AtomicCpuMask` records the CPUs whose queues hold slots. A queue sets its bit on its first slot and clears it with its last, both under its lock. `take(cpu)` pops the CPU's own queue, or else `steal` takes the head of the lowest-numbered other CPU in that set. Finding a victim costs time proportional to the CPU ceiling, four words, not to the tasks.
- **No lost wakeups.** Lock operations and the set updates are sequentially consistent. An idle CPU announces itself in the idle set and then checks whether any queue holds work. A producer queues work and then takes an announced CPU. The argument of ADR 0081 therefore holds unchanged with `has_work` in place of the shared queue's length.
- **Bounds.** A queue's length is a 16-bit count. The kernel's queues hold `objects::MAX_TASKS` (1024) slots in 8 KiB of static storage: 2 KiB of queue ends and 6 KiB of links.

## Ordinary tasks

- A task record's saved context and its place in a run queue now change together. The `runnable` field of `slots::Task` is private. `set_runnable` saves a context and queues the slot at the tail of the BSP's queue. `take_runnable` takes a chosen task, the IPC peer or a waited-for child, and removes it from its queue. `pop_runnable` takes the head. Each asserts the invariant that a task is runnable exactly when its slot is queued.
- The timer, a yield and a block queue the current task at the tail and run the head. Retirement removes the task from the queue. Ready tasks therefore run in FIFO order instead of cyclic slot order. With the four fixed tasks of the demonstration programs, and with the supervisor and its children, the scenarios observe the same interleavings as before.
- `start` asserts that no queue outlived the previous program.

## AP tasks

- Each AP takes its next task from its own queue, or steals one. The BSP queues a batch on the first AP's queue, as the intake queue, and wakes one idle CPU for each task. The woken APs steal from the intake queue.
- A slice preempted by the AP's timer goes back to the tail of the AP's own queue, so a task stays on the CPU that ran it. Only when that queue then holds more than the task does the AP wake an idle CPU, which may steal the surplus.
- Tasks whose calls the BSP serves go back to the intake queue after the BSP serves them.
- The run-queue probe counts steals. It now requires at least one steal and at least two APs, instead of a migration: with per-CPU queues a task that has a CPU to itself stays there. With 256 vCPUs, 8 tasks finished 32 slices on 8 APs with 7 steals and 0 migrations.

## Checks

- `cargo xtask test-cpu-scale` and `cargo xtask test-cpu-topology` check the run-queue and system-call probes with per-CPU queues on 4, 8, 16 and 256 vCPUs. The xtask harness requires steals.
- Every console, domain, tenant, storage, network and desktop scenario runs its ordinary tasks from the BSP's queue.
- Host tests cover FIFO order on separate CPUs, removal of the head, a middle slot and the tail, a slot queued twice, stealing order, eight threads that take, requeue and steal 512 tasks of 20 slices each without losing, duplicating or running any task twice, and removal racing with four CPUs that pop and steal 1000 slots.

## Consequences

- Choosing the next ordinary task costs O(1) instead of a scan of every slot.
- The BSP still runs every ordinary task. When APs run them, each CPU will queue its tasks on its own queue, and placement, balancing and CPU budgets will act on these queues.
- The AP probe tasks keep their small table and the ADR 0082 service queue to the BSP.
