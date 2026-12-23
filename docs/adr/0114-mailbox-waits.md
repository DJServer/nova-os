# ADR 0114 — Waiting on tenant mailboxes

Tenant mailboxes ([ADR 0104](0104-tenant-mailboxes.md)) never block. A task that expects a value polls the mailbox and yields while it is empty. [ADR 0113](0113-ap-served-calls.md) made each poll cheap by serving it on the AP that runs the task. But a polling task still takes a slice whenever it gets one. In the 64-tenant guest, 11579 of 11623 lent slices ended at a served yield, almost all of them echo tasks with nothing left to do. CPU time accounting and guarantees (items 8 and 9) need a task that has nothing to do to take no CPU time. This milestone adds a blocking receive for ordinary tasks, served on the BSP and on APs.

## The operation

`TASK_MAILBOX_WAIT` (67) takes a mailbox handle in RDI and needs the receive right, like receive (64).

- **A value is pending.** The call takes it and returns it in RDX, exactly like receive.
- **The mailbox is empty.** The caller becomes the mailbox's waiter and stops. The next send hands its value straight to the waiter: the waiter gets status ok and the value, the mailbox stays empty, and the send returns ok.
- **Another task already waits.** A mailbox has one waiter, and a second wait returns busy (3).
- **The mailbox goes.** It goes when its creator destroys it or retires, or when its domain is destroyed. Its waiter then gets not found (2).
- **No task can answer.** The waiter gets empty (41) when every live task of the program waits. See [No task can answer](#no-task-can-answer).

An unknown handle returns not found and a missing right returns denied (1), as for receive. A retiring waiter just stops waiting. Domain teardown cancels a tenant's tasks before it removes the tenant's mailboxes, so a cancelled waiter is forgotten before its mailbox goes.

The serial trace gains these lines:

- `Mailbox wait: handle=H` when a task starts waiting.
- `Mailbox receive: handle=H value=V` right after the send line, when a send hands its value to a waiter. Every value sent is still received once, on one line.
- `Mailbox wait: handle=H ended` after the destroy line, when a destroy ends a wait.
- `Mailbox wait: handle=H empty` when a wait ends because no task could answer it.

## Where a waiting task lives

A task record (ADR 0103) gains the mailbox entry it waits on and a `parked` flag. A waiting task is neither runnable nor lent. Its saved context stays in the record, and its slot is not on any run queue. The context shares the record's one saved-context field with runnable tasks: a paged record must fit one 4 KiB page, and a second 672-byte context did not fit. `parked` tells the two uses apart, and a slot is queued exactly when it holds a context that is not parked.

A mailbox record gains its waiter's task slot. Both records change only under the kernel lock.

**A wait on the BSP.** The BSP makes the task the waiter, parks its context and switches to another task, as in [No task can answer](#no-task-can-answer). A send answers a parked task directly: it writes the status and value into the parked context and queues the task.

**A wait from a lent slice.** The AP serves the wait under the kernel lock, as it serves receives (ADR 0113), and the call ends the slice like a served yield. The AP still holds the task's context, so the record keeps only the entry it waits on. When the runtime takes the task back, by `settle_loan` or by `recall`, it parks the context instead of queuing the task.

**An answer that arrives first.** Between the AP's served wait and its return, another CPU may take the lock and send. The task is still lent, so the send stores the status and value in the record. The task's return then applies them to the context and queues the task. A parked context and a stored answer never exist together.

A lent task that waits is taken back like any other. `recall` returns no context for it, and `recall_any` goes on to the next lent task. A waiting task's address space may change while it is parked, because no CPU runs it.

## No task can answer

The BSP has no idle loop. Before this milestone, it always found a task to run: the head of its queue, else a lent task called back, since a task only stopped when another could run. A waiting task breaks that rule. The BSP's current task may wait, or wait for a child that waits, while nothing is queued.

`take_any` picks the BSP's next task in that order. When nothing is queued and no task is lent, every live task waits. A task waits on a mailbox or for a child, and none of them can send, so no wait will ever be answered. `take_any` then answers the parked waiter with the lowest slot with empty and runs it. The supervisor's first task holds slot 0, so it gets the empty answer first. The BSP uses `take_any` when its current task waits, when the supervisor waits for a child that waits, and when a task exits.

Breaking the deadlock this way keeps the kernel's invariant: the BSP always runs a task while any is live. The guest also gets a deterministic test of "every other task waits".

## Proof workload

- **Relay.** The relay step of ADR 0113 now waits on both sides. The relay waits for each request, and the supervisor waits for each reply. After the eighth reply, the relay waits on its request mailbox once more. The supervisor then checks three things:
  - It waits on a fresh mailbox that no task sends to. That wait ends empty only once the relay waits.
  - A second wait on the relay's request mailbox returns busy.
  - Destroying that mailbox ends the relay's wait with not found. The relay exits cleanly.

  The harness requires the wait, empty, destroy and ended lines in that order.
- **Mail and tenants.** Echo tasks wait for their request, reply, then wait on the request mailbox until it goes. They take no slices meanwhile. The supervisor waits for each reply instead of polling. The four-vCPU tenant guest must report slices that ended at a served wait.

## Results

QEMU TCG on a macOS arm64 host, four vCPUs:

- **`run tenants`.** `AP loans: 147 slices of ordinary tasks ran on 2 APs; the APs served 211 system calls, 64 slices ended at a served yield and 68 at a served mailbox wait; 6 system calls and 0 faults restart on the BSP, 2 of the calls given back for a recall; 9 slices were preempted; the BSP recalled 2 running and cancelled 0 offered.` ADR 0113 lent 11623 slices in the same scenario, 11579 of which ended at a served yield.
- **`run domains`.** 49 lent slices, none of which ended at a served wait. The relay's waits ran on the BSP, which takes lent tasks back when its own task waits.

## Consequences

- An echo task that has answered takes no CPU time. The loan report counts slices that ended at a served mailbox wait, and the harness checks that every slice ends once.
- The BSP takes a lent task back whenever its own task waits and nothing is queued, because it has no idle loop. With waits, APs run fewer slices, and more of the work runs on the BSP. An idle BSP that sleeps until a task returns or an answer arrives would leave lent tasks on their APs. That needs an idle context on the BSP, and it remains for item 7.
- Waits have no timeout. A task that waits on a mailbox nobody sends to stays parked until the mailbox goes, the task is cancelled, or every task waits.
- The legacy IPC gate keeps its own blocking receive for the fixed service tasks.

## Later change

Since [M177](0177-lock-holder-work.md) only test images print the send,
receive and wait lines.
