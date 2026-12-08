# ADR 0111 — Kernel lock and per-CPU task state

Roadmap item 7 moves ordinary tasks onto every CPU. [ADR 0109](0109-per-cpu-run-queues.md) gave every CPU a run queue. [ADR 0110](0110-ap-ipc.md) served IPC between AP probe tasks on the APs. Ordinary tasks still run only on the BSP. All their state lived in one `static mut RUNTIME`, which the BSP reached without synchronization:

- the task records and run queue;
- capabilities, mailboxes, buffers and domains;
- storage, VFS handles, the frame allocator and the frame window.

Every path also assumed CPU slot 0: the current task, root switches, execution claims and pins.

This milestone is the first of the steps that let APs run ordinary tasks. It puts the runtime behind a kernel lock that any CPU can take, indexes the scheduling state by CPU slot, and serializes console output between CPUs. Ordinary tasks still run only on the BSP. An AP proves the lock by checking the runtime while the BSP runs programs.

## The kernel lock

`smp::KernelLock<T>` owns its data:

- **Fair.** It is a ticket lock, so waiting CPUs take it in arrival order. On 256 CPUs no CPU starves behind others that retry faster.
- **Re-entry panics.** The lock records its holder's CPU slot. A CPU that already holds it and asks again panics with `kernel lock re-entered on its holder`, so a nested access fails at its first execution instead of deadlocking. Only the holder can store its own slot, so the check is exact.
- **Counted.** It counts acquisitions and the acquisitions that found the lock held or queued. The counts measure contention before finer locks replace this one.
- **Access.** `with(cpu, access)` runs a closure under the lock. `lock(cpu)` returns a guard instead.

A CPU takes the lock with interrupts masked, and no interrupt handler takes it. Ordinary kernel paths already run with IF clear in ring zero.

## The runtime

- **Behind the lock.** `RUNTIME` is now a `KernelLock`. `with_runtime` and `with_runtime_mut` take it with the CPU's slot for one access each. Program start publishes the runtime under the lock, and final retirement takes it out under the lock. Service restart and task retirement, which used to borrow the static directly, now run inside one locked access. The full test passes without a nested acquisition.
- **Per-CPU state.** The runtime keeps the current task of each of the 256 CPU slots instead of one current task. Root switches, execution claims, pins, trap identification and retirement use the slot of the running CPU, which `this_cpu` reports. Today it is always slot 0. Retirement asserts that no other CPU runs the retired task.
- **Built in place.** The runtime takes 32 to 64 KiB, and the BSP's kernel stack is 64 KiB. The first version built the runtime as a local and moved it into the lock. Those copies overflowed the stack without a fault, and corrupted memory made the root domain's frame quota 55 instead of 29447. Program start now builds the runtime directly in its locked slot.
- **Still BSP-bound.** Parts of the runtime are bound to the BSP, and `RuntimeSlot` documents them:
  - The frame window remaps its scratch page with a local invalidation.
  - The storage and network drivers own their device rings.
  - Unmapping a kernel object page invalidates only the BSP's translations.

  Only the BSP uses them, because only the BSP runs ordinary tasks and the console. Before an AP runs ordinary tasks, each of these needs a per-CPU window or a shootdown.

## Console output

`Serial`'s formatted writes take a transmit lock in `hal`, so one `writeln!` line from one CPU never lands inside another CPU's line. Raw `write_str` calls stay unlocked inside a formatted write. A writer that waits about 16 million polls for the lock writes anyway, so a panic in the middle of a line cannot silence the panic report. Any CPU may write. Only the BSP receives.

## The runtime observer

Probe builds with a ready AP check the lock while programs run:

- **Start.** Each program start asks one idle AP to observe. The AP announces itself with `Runtime lock: AP n observes the program.` That line competes for the transmit lock with the BSP's output.
- **Snapshots.** The AP then repeatedly takes the kernel lock with its own CPU slot, reloads its root to drop stale object-page translations, and checks the runtime's invariants:
  - A task slot is runnable exactly when it is queued.
  - Only live slots are runnable.
  - The queue length equals the runnable slots.
  - Every CPU's current task is live and owned by that CPU.
  - No task waiting for IPC is runnable.
- **Report.** When the last task retires, the BSP stops the observer and reports the snapshots, the most live and runnable tasks seen, and the lock's acquisitions and waits. A failed check is reported instead.

With four vCPUs, `run tenants` reported `Runtime lock: AP 1 checked 7431 snapshots of up to 66 live and 65 runnable tasks; the kernel lock was taken 45850 times, 13146 after waiting.`

## Checks

- **Tenants.** `cargo xtask test-tenants` adds a four-vCPU guest. It runs the 64-tenant scenario with the observer and requires the start line whole and once, a report without a failure, and at least 65 live tasks seen at once. The single-vCPU runs must not report an observer.
- **Topology and scale.** `cargo xtask test-cpu-topology` and `cargo xtask test-cpu-scale` require the same report after the task demo on 4, 8, 16 and 256 vCPUs.
- **Every other scenario** runs its programs through the locked runtime. The domain supervisor's mailbox check now fills the request mailbox before it spawns the echo task. Since Milestone 104 a timer tick between its two sends could let the echo task empty the mailbox, and the first full run of this milestone hit that race.
- **Host tests:**
  - four threads take the lock 80,000 times without overlapping, with an exact count;
  - the holder and the counts are reported;
  - a nested acquisition panics;
  - a slot past the ceiling is refused.

## Consequences

- Every access to the ordinary task state is serialized and attributable to a CPU. Another CPU can safely reach it, as the observer does under load.
- One lock serializes the whole runtime. The observer's counts show how contended it is with one extra CPU. Finer locks or per-CPU structures follow once APs run ordinary tasks and contention can be measured on real workloads.
- **Next.** The next step lets APs run ordinary task slices and serve their calls under this lock. That requires per-CPU current-task lookup in the trap paths, per-CPU frame windows and the BSP-bound drivers to stay on the BSP.
