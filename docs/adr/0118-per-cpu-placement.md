# ADR 0118 — Per-CPU placement of ordinary tasks

Since [ADR 0112](0112-ap-task-loans.md), every runnable task waited in the BSP's run queue. The BSP lent ordinary tasks to idle APs one slice at a time, at its ticks and yields, and an AP that finished a slice offered itself the head of the BSP's queue. So the BSP stayed the dispatcher of every task, and an AP got work only through the BSP's queue. Roadmap item 7 asks for ordinary tasks on per-CPU run queues. This milestone places them there.

## Placement

The program's run queues are the per-CPU queues of [ADR 0109](0109-per-cpu-run-queues.md), one per CPU slot, changed under the kernel lock.

- **Bound to the BSP.** These tasks join the BSP's queue:
  - the fixed slots, the program's first tasks;
  - a task that came back from an AP with a call or fault to restart on the BSP;
  - every task of a program without paged slots, which lends nothing.
- **Ordinary tasks.** Any other task joins the queue of an AP that serves loans. An AP serves loans while it is idle or runs a lent task. The choice, in order:
  1. The AP that just returned the task after its slice. It is settling the task and is neither idle nor lent at that moment.
  2. The task's home: the last AP that took it.
  3. The serving AP with the shortest queue.
  4. With no serving AP, the BSP's queue, from which the BSP still lends the task as before.

An observer AP that checks the runtime ([ADR 0111](0111-kernel-lock.md)) is neither idle nor lent while it observes, so tasks are not placed on it.

## Taking work

- **On an AP.** An AP takes a task under the kernel lock, in this order:
  1. the head of its own queue;
  2. the head of the lowest-numbered other AP's queue, stolen;
  3. a lendable task from the BSP's queue, as before.

  `CpuQueues::steal_among` steals only from the chosen queues, so an AP never takes a task bound to the BSP. The AP takes work after each slice. It also takes work before it idles, when an AP queue holds a task, so it no longer waits for the BSP's next tick to be offered one. The task's home becomes this AP. The take still goes through the loan record of ADR 0112. The record keeps the protocol for recalls, retirement and the space changes that call a lent task back.
- **On the BSP.** The BSP takes only from its own queue. When that queue is empty, it offers idle APs the tasks placed on them, and idles while tasks are lent. It halts when its own queue is empty, even if AP queues hold tasks: those tasks wait for their APs, and the APs wake the BSP when they change the runtime. The BSP runs a task placed on an AP only when no AP is idle and no AP runs a lent task, so no task starves when its APs stop serving. [ADR 0120](0120-ap-exits.md) later made the idle BSP run any task still queued on an AP before it idles.
- **Handing off.** A tick or yield on the BSP that finds the BSP's queue empty may stop an ordinary task that the BSP runs, for example after it restarted a call there. That task joins its AP's queue, and the BSP switches to its next task or idles. Without this, such a task would stay on the BSP for as long as nothing else needed the BSP.

## Invariants

The runtime check, which the observer AP runs under the lock, now also checks:

- every runnable task is queued on exactly one CPU, and the queues' lengths sum to the runnable tasks;
- no task bound to the BSP is queued on an AP.

## Counting

A new line follows the loan report:

`Task placement: P times an ordinary task was queued on an AP; APs took O slices from their own queues and stole S; the BSP handed H running tasks to APs and took B from APs' queues.`

The harness checks that O + S + B ≤ P and H ≤ P. The four-vCPU domain and tenant harnesses require O > 0. The tenant harness also requires O ≥ S, so APs mostly run their own queues.

## Alternatives

- **Pure work stealing without homes.** Every AP would steal from one shared queue. That is the BSP queue of ADR 0112 again: one queue that every CPU contends on, and no affinity.
- **Ordinary tasks running only on APs.** The BSP would never run them. A program whose APs all observe or fail would then stall. The fallback keeps it running, at the cost of one more path.
- **Taking work without the loan record.** The AP would claim the task straight from its queue. The recall, retirement and space-change paths all rely on the loan record, so this would mean rewriting them while the runtime still has one lock. That is left until the runtime's state is split.

## Threat model

Placement decides where a task runs, not what it may do. Every task's calls get the same checks on every CPU. A tenant cannot choose its AP. A tenant with many tasks fills its AP's queue, but other APs steal from that queue before they idle, so it cannot hold an AP for itself. CPU guarantees per domain are roadmap item 9, which builds on this placement.

## Consequences

- The BSP is no longer the dispatcher of ordinary tasks. It runs the fixed tasks, the restarted calls and the BSP-bound programs, and serves the calls that still need it.
- APs start work without waiting for the BSP's tick.
- Placement is a policy inside one kernel lock. Queue operations take only per-queue locks, but every take still happens under the kernel lock, because the task records are behind it.

## Results

QEMU TCG on a macOS arm64 host, four vCPUs. AP 1 observes the runtime in both guests, so two APs take tasks.

- **64-tenant guest.** `256 times an ordinary task was queued on an AP; APs took 246 slices from their own queues and stole 10; the BSP handed 0 running tasks to APs and took 0 from APs' queues.` The APs ran 241 lent slices. Milestone 117 ran 142 in the same scenario.
- **Domain guest.** `58 times an ordinary task was queued on an AP; APs took 50 slices from their own queues and stole 3; the BSP handed 1 running tasks to APs and took 0 from APs' queues.`
