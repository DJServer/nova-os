# ADR 0120 — Task exits served on application processors

A lent task's exit restarted on the BSP. The AP ended the slice and returned the task with its RIP moved back to the exit instruction. The BSP then ran the task again just to execute the exit and retire it. After [ADR 0119](0119-ap-object-calls.md), exits were the commonest restart in the domain guest: 4 of 8. Every tenant task ends with one. This milestone retires the children of a domain supervisor on the AP that runs them.

## Which exits

An AP ends a lent task at its exit when all of these hold:

- the program supervises domains;
- the task is a child, not the program's first task;
- the child holds no TCP stream, whose close needs the BSP's network driver.

Every other exit restarts on the BSP as before. So does an exit whose AP finds the kernel lock held by a CPU that is recalling the task.

## Retiring on the AP

The AP takes the kernel lock with the same polled acquisition as for calls ([ADR 0113](0113-ap-served-calls.md)). Holding it, the AP:

1. Switches to the bootstrap root, which flushes the task's translations.
2. Unpins the task's root and releases its execution.
3. Consumes the loan. The AP owns the running loan record and holds the lock, so it moves the record straight to `FREE`, and clears the task's loan and the AP's loan slot. No return is published, because nothing is left to take back.
4. Reports the exit like the BSP does: `Task N exit: CPL=3 CR3=… status=S rsp0=verified`.
5. Ends the child's IPC grant and staging, and reports a revoked grant.
6. Retires the task with the BSP's `retire`. That reclaims its frames through the frame window, returns its domain's charges, its buffers, mailboxes and capability table, and unmaps its object pages under the lazy shootdown of ADR 0119.
7. Records the child's completion. A parent that waits for it gets its answer and joins the BSP's queue. Otherwise the completion stays in the child's record. A collected child's slot is freed.

After releasing the lock, the AP takes its next task. That settle wakes the BSP if it halts, since the parent may be waiting.

## The stack

The AP enters from ring three on its interrupt stack, which is small. Retiring a task needs more stack than that: its locals hold the task's frame list. The first version served the exit on the interrupt stack and overflowed it. The AP hung inside `retire` with the kernel lock held. So the ring-three entry now saves an exit's context in the AP's slot and switches to the AP's kernel stack on the task's root, which maps every AP stack. The exit is served there. An exit left to the BSP is suspended from the same place, as an unserved call.

Heap and object calls are still served on the interrupt stack. They passed every test, but their stack margin was not measured. A later milestone should measure it or move them as well.

## The idle BSP runs queued AP work

While checking this milestone, one domain guest run lost the adversary's report. The adversary had filled memory on an AP, and its console write restarted on the BSP. In between, it waited on its AP's queue while that AP ran the victim. Under [ADR 0118](0118-per-cpu-placement.md), the BSP ran a task queued on an AP only when no AP was idle and none was lent. So it halted beside the waiting adversary, and the supervisor destroyed the adversary before the report printed.

A CPU that idles while runnable work waits is not work-conserving, which CPU guarantees will need. Now the BSP takes work in this order:

1. its own queue;
2. idle APs are offered their own queues;
3. the BSP runs whatever is still queued on an AP;
4. the BSP idles only while tasks are lent and none is queued.

In three domain runs and the full test after the change, the BSP took nothing from AP queues: idle APs took their own work first. The path covers the case the failing run hit.

## Counting

The loan report's slice endings now read: `… slices ended at a served yield, W at a served mailbox wait and E at a served exit; …`. The verifier includes E in the identity that every slice ends once. The four-vCPU domain harness requires E > 0.

## Alternatives

- **Retire on the BSP after the AP consumed the loan.** The AP would mark the task as exiting and leave it. The task would be live but in no queue, record or CPU, and retirement, recalls and domain destruction would all need a new state.
- **A larger interrupt stack.** It would cost every AP that much memory for one path, and would still bound retirement by a size picked in advance.

## Threat model

An exit on an AP ends the task's authority exactly as on the BSP: the same functions revoke its grants, release its capability table and charge back its frames. The frames return to the pool scrubbed. Object pages unmapped on the AP are flushed from the BSP before it next touches object memory. A child cannot choose where it exits. A child with a stream still exits on the BSP, which owns the network driver.

## Consequences

- Children of domain supervisors end where they run, without a trip to the BSP.
- Faults of lent tasks, the exits of programs that do not supervise domains, and the first task's exit still execute on the BSP.

## Results

QEMU TCG on a macOS arm64 host, four vCPUs. In domain guest runs, 1 to 3 children exited on their APs. The rest exited while the BSP held them: they were recalled, or they restarted a call there. An AP retired each exiting child, with its frames, its object pages and its parent's completion.
