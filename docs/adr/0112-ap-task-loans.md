# ADR 0112 — Ordinary task time on application processors

Roadmap item 7 moves ordinary tasks onto every CPU. Until this milestone the BSP ran every ordinary task. [ADR 0111](0111-kernel-lock.md) put the runtime behind a kernel lock that any CPU can take, but the BSP still ran every task and served every call. The BSP's system-call handlers, its trap frames and its device drivers stay BSP-bound for now. This milestone lets idle APs run the user time of ordinary tasks without moving any of that.

## Loans

The runtime lends a runnable task to an idle AP for one slice:

1. **Offer.** At each PIT tick and at each yield, the BSP takes the kernel lock. For every AP that announced idleness, it takes a runnable task from the run queue. The BSP then wakes those APs.
   - **What is lent.** Only tasks of paged slots are lent: the domain supervisor's children. The program's fixed tasks stay on the BSP, and a program without paged slots lends nothing and keeps its queue order.
   - **Record.** A lent task is neither runnable nor current. Its record names the AP, and the runtime records the AP's loan.
2. **Slice.** The AP claims execution of the task, pins its root and enters ring three. Its local timer is armed for 4 ms, less than the BSP's 10 ms PIT period. The slice ends at the AP's first entry to ring zero:
   - its timer or another interrupt;
   - a fault;
   - a system call.
3. **Restart.** A system call or fault ends the slice before anyone serves it. The AP moves RIP back to the instruction that raised it, so the BSP executes it again when it next runs the task and serves it exactly as before:
   - The five system-call vectors can only be raised by `INT imm8`, two bytes, so RIP moves back two bytes.
   - A breakpoint moves back one byte for `INT3` and two for `INT 3`. The AP reads the byte before RIP while the task's root is still active.
   - Faults already report the faulting instruction.
   - An interrupt ends the slice between instructions.
4. **Return.** The AP leaves the root, unpins it, releases execution and publishes the loan back. It then takes the kernel lock and queues the task as runnable, unless the BSP already took it back.

Each AP slot has one loan record. An atomic state hands the record's fields between the kernel lock's holder and the AP, with acquire and release ordering at each transfer:

| State | Owner of the fields |
| --- | --- |
| Free | The lock holder. |
| Offered | The AP claims it. The lock holder may cancel it by moving it back to free. |
| Running | The AP. |
| Returned | The lock holder takes it by moving it to free. |

The AP checks for an offer after announcing idleness and before halting. The offer and that check are sequentially consistent, as in [ADR 0081](0081-cross-cpu-run-queue.md), so no wake is lost.

## Recall

The BSP takes a lent task back whenever it needs it, under the lock. It cancels an offer the AP has not started, or waits for the running slice to end. The AP publishes the return without the lock, so the wait cannot deadlock, and the slice ends at the AP's timer at the latest. The BSP recalls in these cases:

- **To run it.** `take_runnable` recalls the task, as when the supervisor waits for a child or a blocking receive switches to its peer.
- **To change its address space.** `space_mut` recalls the task and queues it before any change. No AP then runs on a root whose mappings change: buffer grants and revocations, and heap changes. ADR 0111 noted that only the BSP invalidates its own translations. That stays sound because a lent task's root never changes.
- **To retire it.** Retirement recalls the task before the root retires, so a cancelled task stops on its AP first.
- **When nothing is queued.** A BSP whose last runnable task exited while others are lent takes one back to run.

The runtime observer of ADR 0111 also checks every loan: a lent task is live, not runnable, and recorded as its AP's loan.

## Proof workload

The domain supervisor gains a `compute` step. Two tenant tasks each fold 8,000,000 rounds of an xorshift sequence into a checksum without a system call and compare it with a precomputed value, which a host test confirms. Timer slices move them between the BSP and the APs. A register lost in a handoff would show as a wrong checksum. A third tenant task, `busy`, computes without end. The supervisor yields between steps so that idle APs keep taking its slices, then grants it a buffer, revokes the buffer and destroys its tenant. The kernel must take the task back from its AP to edit its address space and to retire it, and `wait` must return `TASK_CANCELLED`.

## Results

QEMU TCG on a macOS arm64 host:

- `run domains` on four vCPUs: `AP loans: 16 slices of ordinary tasks ran on 2 APs; 11 system calls and 0 faults restart on the BSP, 5 slices were preempted; the BSP recalled 4 running and cancelled 0 offered.` Both compute tasks matched their checksums, and the busy task was cancelled.
- `run tenants` on four vCPUs: 7411 slices of the 64 tenants' tasks ran on 2 APs. All but the 2 preempted slices ended at a system call that restarted on the BSP.
- **Third AP.** The third AP observed the runtime.

## Checks

- **Domains and tenants.** `cargo xtask test-domains` adds a four-vCPU guest that runs the whole supervisor scenario. It requires the loan report with consistent totals, at least one preempted slice, matching checksums and the observer's report. `cargo xtask test-tenants` requires the loan report in its four-vCPU guest.
- **No AP use.** The single-vCPU runs must report no loan, and every program without paged slots lends nothing.
- **Host test.** The checksum is checked against its precomputed value.

## Consequences

- Ordinary tasks' user time runs on APs. A compute-bound tenant task proceeds in parallel with the BSP.
- Every system call and fault is still served on the BSP. A task whose slices end at system calls gains little: the call costs an AP entry and a restart on the BSP.
- **Next.** Serving calls on the AP under the kernel lock removes that cost. It requires the trap paths to find the current task per CPU, per-CPU frame windows and the BSP-bound drivers kept on the BSP.
- Lending runs at the PIT tick and at yields. Placing tasks on per-CPU queues and balancing them follow with CPU time accounting.
