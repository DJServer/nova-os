# ADR 0113 — System calls served on application processors

[ADR 0112](0112-ap-task-loans.md) lent ordinary tasks' user time to idle APs. Every system call ended the lent slice and executed again on the BSP. A tenant task that polls a mailbox and yields therefore spent its slices travelling: in the 64-tenant guest, 7409 of 7411 lent slices ended at a call that the BSP then served. This milestone serves the calls that need only the runtime on the AP that runs the task. It also lets that AP take its next task without waiting for the BSP.

## Calls served on the AP

When a lent slice enters ring zero at the task control vector, the AP looks at the operation before it suspends the task:

| Operation | On the AP |
| --- | --- |
| Mailbox send | Served. The slice goes on. |
| Mailbox receive | Served. The slice goes on. An empty mailbox answers empty (41), as on the BSP. |
| Yield | Served with status ok and value 0. The slice ends, and the call does not execute again. |
| Anything else | Not served. The slice ends, and the call executes again on the BSP as in ADR 0112. |

These calls touch only the runtime's mailbox table, the caller's rights and the program kind. They read no user memory, map no frame and touch no device, so they run on any CPU that holds the kernel lock. Every other call still uses something that only the BSP may use: the frame window, the drivers, the RTC or the BSP's trap frames.

A served send or receive leaves the task's root active and its slice timer running. The AP writes the status and value into the saved context and returns to ring three with it. A yield is a served call that ends the slice. The task returns to the run queue without moving RIP back.

The AP serves the call under the kernel lock with its own CPU slot. Right after taking the lock, it reloads the task's root. As in ADR 0112's return path, this drops the AP's translations of object pages that earlier holders of the lock unmapped. Mailbox records live in such pages.

## Polling the lock

The AP never queues for the kernel lock. A queued AP could deadlock with the BSP:

- The BSP holds the lock and recalls the task (ADR 0112). It waits for the slice to end.
- The AP waits for the lock in ring zero with interrupts masked, so the slice never ends.

Instead, `KernelLock::try_lock` takes the lock only if it is free and nobody waits: it takes the next ticket only if that ticket is the one being served. A failed attempt takes no ticket. A polling CPU never overtakes a queued one, and it never makes the queue wait for it.

Each loan record gains a `wanted` flag. `recall` raises it before waiting and clears it once it has the task. An AP that polls the lock checks the flag after each failed attempt. When the flag is up, the AP stops polling and ends the slice with the call unserved, to execute again on the BSP. The BSP then finds the loan returned.

## Restarted tasks wait for the BSP

A task whose slice ended at an unserved call or a fault must run on the BSP before it is lent again. Otherwise an AP could take it back at once, every time, and the call would never be served. The first test run hung exactly so: a supervisor child that created domains went back and forth between two APs.

The AP records whether the slice ended in a restart. When the runtime takes the task back, by `settle_loan` or by `recall`, it copies that flag into the task's record. Lending skips such a task, moving it from the head of the queue to the tail as it does with fixed tasks. The flag clears when the BSP takes the task to run it: from the queue head, by `take_runnable` or by `recall_any`.

## The AP takes its next task

ADR 0112 lent tasks only at the BSP's PIT tick and at yields served on the BSP. Served yields would leave an AP idle until the BSP's next tick. Now, after the AP queues its returned task under the lock, it offers itself the next lendable task from the queue's head. That queue is the same FIFO run queue as before. The AP then starts the offer at its next pass of the serve loop.

A self-offered AP is not idle, so it does not announce itself. Without that rule, the BSP could take the AP from the idle set and offer it a second task while the first offer was pending. An AP that could not start an offer takes no other one at once.

## Console order across CPUs

Mailbox reports now come from APs as well as from the BSP. Two changes keep the serial trace readable:

- **Reports under the lock.** Both CPUs print a mailbox report while they still hold the kernel lock. Reports then appear in the order of the operations, so a receive's line follows the line of the send it took.
- **Whole writes under the transmit lock.** Whole console writes from user tasks (`TASK_CONSOLE_WRITE`) now hold COM1's transmit lock, as formatted kernel lines already did. An AP's report can no longer land inside a supervisor's line. `Serial::transmit` runs a closure under that lock.

## Proof workload

- **Relay.** The domain supervisor gains a `relay` step. A tenant task answers 8 requests through two mailboxes. It yields while one is empty or full. The harness requires every send and receive line in order. The four-vCPU guest must report calls served on an AP.
- **Tenants.** In the 64-tenant guest, the APs must serve more calls than they restart on the BSP.
- **Grower.** The tenant scale scenario's grower task had a race that served calls made visible. The supervisor tore it down as soon as its frames reached the limit, sometimes before the grower printed its report. The grower now signals the end of its report: it returns one heap page and uses that frame for a subdomain. The supervisor waits for the domain count, which growth never changes. Teardown still returns 1025 frames, and it now destroys 2 domains.

## Results

QEMU TCG on a macOS arm64 host, four vCPUs:

- **`run domains`.** `AP loans: 121 slices of ordinary tasks ran on 2 APs; the APs served 132 system calls, and 110 slices ended at a served yield; 6 system calls and 0 faults restart on the BSP, 3 of the calls given back for a recall; 5 slices were preempted; the BSP recalled 10 running and cancelled 0 offered.`
- **`run tenants`.** The APs served 14510 calls and ended 11579 of 11623 slices at a served yield. 36 calls restarted on the BSP, and 4 were given back for a recall. ADR 0112 restarted 7409 calls on the BSP in the same scenario.

## Checks

- **Host tests.** `try_lock` takes only a free lock and takes no ticket when it fails. It never overtakes a waiting CPU. Polling and queueing CPUs never overlap.
- **Domains and tenants.** The loan report carries the new counts. The harness checks that every slice ends once: at a served yield, an unserved call, a fault or an interrupt.

## Consequences

- A lent task's mailbox polling and yields cost no trip to the BSP, and APs keep running tenant tasks between the BSP's ticks.
- The kernel lock is now taken from APs on every served call. In the 64-tenant guest, more than half of its acquisitions waited.
- Calls that use the frame window, devices or the RTC still execute on the BSP. Serving them on APs needs per-CPU frame windows, a shootdown for object pages and the drivers kept on the BSP. That work remains for item 7, together with blocking receives for ordinary tasks, per-CPU placement and CPU time accounting.
