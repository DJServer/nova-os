# Kernel startup

The x86_64-unknown-none release binary uses no_std, no_main and aborting panic semantics. Limine calls the System V entry symbol _start on its prepared stack. Startup assumes ring zero, a single active CPU and masked interrupts. The build uses static relocation and the kernel code model.

Entry initializes COM1, installs the kernel's GDT, IDT and TSS, copies the boot memory map, and initializes the frame allocator. It builds private page tables, enters a 64 KiB kernel-owned stack and reloads CR3. The new entry verifies CR3 and the task register before taking ownership of the boot state from its kernel-owned slot. It checks temporary mapping and remapping of two freshly allocated frames. It runs at ring zero with maskable interrupts disabled. UART waits have a finite polling budget per byte.

The IDT covers the 32 CPU exception vectors. Vector 8 uses IST1 and its dedicated 16 KiB emergency stack. Other vectors use the current stack at CPL 0 and the TSS RSP0 stack on entry from CPL 3. Assembly normalizes the vector and error code and enters a non-returning System V handler. The ordinary diagnostic contains the vector, error code and saved RIP, with CR2 for page faults. The double-fault diagnostic contains the normalized exception frame address on the emergency stack, since the saved RIP is undefined for this fault. The panic and exception paths attempt one diagnostic and execute the production CLI/HLT loop, or signal a test exit when enabled.

After the root switch, the kernel validates the copied user ELF. On failure it reports the rejection and halts before creating a task. The ordinary boot constructs four task address spaces through the scratch window, programs PIT channel 0 for approximately 100 Hz, queues the second client and enters the first with IRETQ. The legacy PIC enables only IRQ0 and delivers it at vector 0x20. IF is set in user frames and remains clear inside the kernel. The timer acknowledges the PIC, queues the interrupted task at the tail of the BSP's run queue and takes its head, so ready tasks run in FIFO order ([ADR 0109](../adr/0109-per-cpu-run-queues.md)). Every read or change of the task runtime holds the kernel lock with the running CPU's slot, and the runtime records the current task per CPU slot ([ADR 0111](../adr/0111-kernel-lock.md)). The domain supervisor's children may run single slices on idle APs: a system call or fault ends the slice and executes again on the BSP, and a lent task returns before the BSP runs it, changes its address space or retires it ([ADR 0112](../adr/0112-ap-task-loans.md)). The AP serves mailbox sends, receives and yields of the task under the kernel lock; a yield ends the slice, a send or receive continues it, and any other call or fault executes again on the BSP, which runs the task before lending it again ([ADR 0113](../adr/0113-ap-served-calls.md)). A mailbox wait parks the task's context in its record, off the run queues, either at once on the BSP or when the AP that served the wait returns it; a send writes the value into the parked context and queues the task, or leaves it in the record for a task still lent. When the BSP's current task stops and nothing is queued or lent, every live task waits, and the BSP answers the parked waiter with the lowest slot with empty ([ADR 0114](../adr/0114-mailbox-waits.md)). Since [ADR 0115](../adr/0115-bsp-idle.md) the BSP no longer calls a lent task back for want of work: when nothing is queued but tasks are lent, it switches to the bootstrap root, releases the stopped task's execution and waits until an AP returns a task or a lent task answers a waiter. Since [ADR 0116](../adr/0116-halting-idle.md) it marks itself idle, looks at the run queue once more and halts with `STI; HLT; CLI`, then checks the runtime under the kernel lock after each wake. IRQ0 in ring zero is acknowledged and counted as an idle tick. An AP that releases the lock after returning a task or serving a call sends the idle BSP a fixed IPI at vector 0xf0. When lending starts, the BSP enables its local APIC with LINT0 in ExtINT, so the legacy PIC still reaches it. Since [ADR 0117](../adr/0117-ap-heap-calls.md) the AP also serves heap growth and shrinking of its lent task: under the kernel lock it switches to the bootstrap root, unpins the task's root on itself while keeping its execution, runs the BSP's heap change with the domain's admission and charges through the frame window, then pins the root again and resumes the slice. Since [ADR 0118](../adr/0118-per-cpu-placement.md) the program's run queues are per CPU: a task bound to the BSP (a fixed slot, a call to restart there, or any task of a program that lends nothing) joins the BSP's queue, and an ordinary task joins the queue of an AP that is idle or runs a lent task, preferring the AP that returned it, then its home. An AP takes its own queue's head, then steals another AP's, then a lendable task from the BSP's queue. The BSP takes its own queue first, then offers idle APs their queues and runs a task still queued on an AP before it idles (since [ADR 0120](../adr/0120-ap-exits.md)), halts only while tasks are lent and none is queued, and hands an ordinary task it ran to an AP at a tick or yield that finds its queue empty. The runtime check requires every runnable task queued on exactly one CPU and no BSP-bound task on an AP's queue. Since [ADR 0119](../adr/0119-ap-object-calls.md) the AP also serves mailbox create, grant and destroy (create and destroy under the bootstrap root, with the task's root still pinned) and domain query, usage, quotas and release. Any CPU maps and unmaps object pages under the kernel lock; each unmap invalidates locally and increments an unmap count, APs reload their root at every acquisition, and the BSP reloads its active root when it takes the lock and the count moved since it last released it. Since [ADR 0120](../adr/0120-ap-exits.md) a lent child of a domain supervisor without a TCP stream exits on its AP: the ring-three entry saves the context in the AP's slot and serves the exit on the AP's kernel stack, which under the kernel lock switches to the bootstrap root, unpins the root and releases the execution, moves the loan record from RUNNING to FREE, reports the exit, ends the child's grant, retires the task and records its completion for the parent. Since [ADR 0121](../adr/0121-cpu-time-accounting.md) the BSP calibrates the TSC against PIT channel 2 before the first program's first task and reports whether CPUID calls it invariant; claiming a task's execution records the TSC and releasing it adds the difference to the task and to the releasing CPU's counter, retirement adds the task's cycles to its domain, freeing a domain record adds its time to the parent, `TASK_DOMAIN_TIME` returns a subtree's and the domain's own time in nanoseconds, and each program with domains ends with a CPU time report whose identities the kernel asserts. Since [ADR 0122](../adr/0122-cpu-limits.md) a domain has a CPU guarantee and limit in microseconds per 100 ms period, set by `TASK_DOMAIN_CPU` under the admission rules of the other resources with the root's capacity at one period per serving CPU and a tenth of one CPU guaranteed to the system domain; releases and the BSP's ticks add cycles to per-domain period counters up the tree, a task over a limit is throttled when it is queued, taken off a queue or running at a BSP tick, the next period re-queues throttled tasks, and the idle BSP waits for the period instead of ending mailbox waits while any task is throttled. Since [ADR 0123](../adr/0123-cpu-guarantees.md) a task is entitled while a domain on its path below the root has used less than its guarantee in the period. Each CPU has a guaranteed and an ordinary run queue. A task joins the guaranteed one if it is entitled when queued, CPUs take and steal guaranteed tasks first, a BSP tick switches an entitled task only for another entitled one, and each period's start moves queued tasks that are entitled again to the guaranteed band. Since [ADR 0124](../adr/0124-cpu-weights.md) a domain has a CPU weight from 1 to 10 000, default 100, set or read by `TASK_DOMAIN_CPU_WEIGHT`. Of two ordinary tasks, the one whose domain, compared with the other's where their paths from the root part, used less time beyond its guarantee for its weight runs first. Under [ADR 0125](../adr/0125-exclusive-cpu-sets.md) `TASK_DOMAIN_CPU_SET` dedicates whole cores to a child of the root, chosen from APs that serve loans outside other sets and off the BSP's core, with threads grouped by the SMT shift of CPUID leaf 0x1F or 0xB; the set's period per logical CPU must fit in the tenant's CPU guarantee. Tasks of the tenant's subtree are placed, stolen and lent only within the set and other tasks only outside it; a change calls back affected loans, changes the owners and places disallowed queued tasks again. Destroying the tenant or starting a program releases sets. A CPU takes the best of the first 16 tasks of its ordinary queue, first stealing a better one from up to four other APs' queues, and a BSP tick keeps an ordinary task that runs before the best queued one. When there is one runnable task, it resumes the current frame. Otherwise it saves that frame, loads the next task's CR3 and substitutes its frame on the same RSP0 stack. Since [ADR 0103](../adr/0103-task-records.md) the domain supervisor's children take paged slots from 4 on, each with its record in a kernel object page, and the cyclic order runs over every live record. Since [ADR 0104](../adr/0104-tenant-mailboxes.md) those tasks may also create tenant mailboxes, whose records take their own kernel object pages. `run tenants` starts the same supervisor with the argument vector `domains tenants` and a tree that holds every frame ([ADR 0105](../adr/0105-tenant-scale-scenario.md)). Since [ADR 0128](../adr/0128-tenant-namespaces.md) `TASK_DOMAIN_NAMESPACE` binds a domain to a directory of the data volume and an owner, and the supervisor's tasks reach the VFS only through their domain's namespace; each task's VFS handles live in its task record, so paged records hold them too. `run namespaces` starts the supervisor with `domains namespaces`. Since [ADR 0129](../adr/0129-disk-quotas.md) `TASK_DOMAIN_DISK` sets the block guarantee and limit or the record limit of a tenant's namespace owner, `TASK_DOMAIN_DISK_USAGE` reads its usage, and the volume enforces them; `run disk` starts the supervisor with `domains disk`. Since [ADR 0130](../adr/0130-disk-io.md) storage calls of tasks in domains below the root are admitted against the domain tree's disk I/O limits and the unused guarantees of other tenants per CPU period; a refused call is rewound and its task throttled until the next period, and a served call is charged with the device sectors it moved. `TASK_DOMAIN_IO` sets the capacity or a domain's guarantee and limit, `TASK_DOMAIN_IO_USAGE` reads the use, and `run io` starts the supervisor with `domains io`. Since [ADR 0131](../adr/0131-resource-manager.md) `run manager` starts the resource manager, `manager.elf` from the RAM catalog, which holds the root's capability like the supervisor. `TASK_DOMAIN_SPAWN_PACKAGE` starts an installed package in a tenant's domain, and `TASK_CONSOLE_POLL` returns a console byte or `TASK_EMPTY` without waiting. Both serve only the first task of a program with the `MANAGER` authority.

The DPL-3 dispatch gate at vector 0x82 supports a blocking client continuation and an asynchronous launch of its paired service. A terminal trap closes the task's mailbox sides and switches to the bootstrap root to retire its memory. After service completion or fault, the kernel restores its client's saved context under that client's root. The dispatch gate also accepts a single replacement request per pair after a service stops. When a client stops, the kernel cancels its remaining service and schedules the next ready task. It halts when all task slots are retired. Terminal handlers verify the saved CPL, RSP0 frame and active CR3. DPL-3 vector 0x80 completes a task, and vector 0x81 implements IPC. CPU exception and timer gates remain DPL 0.

The IPC gate uses the same saved integer frame as the scheduler. With an empty mailbox and a runnable sender, a blocking receive saves the frame in the receiver's wait slot and hands the CPU to the sender. Sender delivery or closure writes the return registers into the saved frame and moves it to the receiver's runnable slot. The timer selects runnable slots only. All these transitions run on the BSP with interrupts masked.

The console image stops at a COM1 prompt after validating the boot data and user ELF. It polls for input with interrupts masked. It accepts up to 64 printable ASCII bytes, Backspace or Delete editing and CR, LF or CRLF line endings. Input errors and longer lines discard the command. The memory command reports total usable physical memory from the validated map. The `run` command starts the task demo and `run hello` starts the standalone hello task. The `increment <number>` command takes an unsigned 64-bit decimal integer. It starts the increment client and service, and the client prints the reply in decimal. Addition wraps modulo 2^64. When the last task retires, the kernel masks the PIT interrupt, resets the stack and returns to the prompt with the completion status. The next run creates fresh IPC connections and task contexts using the returned frames. Halt stops the guest CPU, and Ctrl-A then X closes QEMU.

`run hello` starts one user task at the entry of the independently linked `hello.elf`. It executes with its own root, stack and writable data, and prints a line via vector 0x83. The normal retirement path returns its six private frames and resumes the console. A rejected module makes the named command report that hello is unavailable.

`run launcher` starts the user launcher from the demo ELF. Its task-control gate identifies the launcher by the active CR3 and runtime role, accepts the validated hello executable, and allocates six frames as a batch before making the child runnable. The launcher can have one outstanding child. Waiting for a running child saves the parent context and switches to the child. Retirement frees the child's frames and either wakes the parent with the result or retains the result for a later wait. If the parent exits or faults first, any live child is retired with it.

`run init` starts a supervisor in user mode. It can have two children outstanding and launch the health and worker services from the validated demo ELF. Each has its own child ID, root and exit state. A blocked wait is satisfied only by the selected child. `init` handles a worker fault by spawning a replacement with a fresh ID. The health service remains runnable and is retired when `init` exits.

A worker starts pending. `init` grants it IPC endpoints and queues its first request before the scheduler can run it. Exit reports and mailbox ownership follow the selected child across scheduling. Fault revokes the worker channel before reclamation. On normal exit, `init` may collect the worker's final reply and then the kernel revokes that grant.

`run shell` starts the first ELF in the RAM filesystem under a private user root. The shell owns serial input while it has no live child. It reads names through the validated catalog and starts one child at a time. For an argument launch, the kernel reads bounded text from the inactive shell stack through the scratch window before creating the child. The child’s initial stack is built from that copy and the catalog name. Child exit or fault wakes the shell if it is waiting and frees the private frames. The child exit status or exception vector stays available until the shell collects the result. A validated executable’s shared read-only frames and its original writable bytes stay in the kernel-owned catalog for the boot session.

The shell may access the note and the named-file directory on the attached data disk while it has no live child. The kernel stages transfer bytes in its private runtime and validates the volume header before disk access to either record set. The HAL performs one bounded polled sector operation at a time. See the [data disk specification](STORAGE.md).

## Period transition and console wait

[ADR 0146](../adr/0146-period-gate.md) allows concurrent ancestry charges
while the period is open. Only the runtime lock holder may close it.
[ADR 0147](../adr/0147-manager-wait.md) permits the manager leader to use
the blocking console operation while alone. Poll remains nonblocking.

The boot prompt uses the BSP idle interrupt gate before launching tasks.
See [ADR 0148](../adr/0148-boot-console-wait.md) for ownership and masking.

## Scheduler table lifetime

[ADR 0154](../adr/0154-scheduler-storage.md) sizes the two run queue link
arrays and atomic CPU account rows at boot. Their permanently mapped
frames come out of the bootstrap allocator before domain capacity is
advertised. The runtime lock still protects record lifetimes. Index
anchors cache the virtual address of the occupied group's bitmap until
transfer or removal. No task root may change that mapping independently.

In the AP loan summary, idle counts completed scheduler halts. The AP
and PIT counters cover interrupts during scheduler waits only. See
[ADR 0156](../adr/0156-scheduler-halts.md) for the queue recheck race.

### AP timer renewals

An AP may continue the same uncapped task after charging a timer quantum
when a full quantum of guarantee remains in its branch. The
[renewal policy](../adr/0164-ap-renewal.md) checks the guaranteed queue
mask, recall flag and renewal bound. All other paths retain ordinary
loan settlement. The diagnostic renewal count excludes new dispatches.

### AP dispatch under placement pressure

When ordinary placement targets this AP, a fresh AP local start may
serve one voluntary yield to a different resident slot before shared
selection. The [handoff rules](../adr/0177-local-dispatch.md#one-ap-peer-turn-under-placement-pressure)
preserve execution claims, root pins and CPU policy validation.
With only [remote ordinary placement](../adr/0177-local-dispatch.md#separate-ap-dispatch-from-remote-stealing),
a busy AP may switch to another local task on yield or timer without
entering shared selection if each eligible remote owner has a changed
low byte of its own dequeue count since this AP last sampled it. Own arrivals take precedence. An idle CPU,
idle BSP, missing distinct winner, recall or expired period retains
the shared refill path under pressure.

[Weighted AP admission](../adr/0177-local-dispatch.md#weighted-ap-workers-after-voluntary-yield)
requires a voluntary return. Neither first placement nor a timer return
can admit a nondefault weight. A non-root guarantee or cap always
requires shared scheduling. The local comparison window is 16 entries per chain.

On SMP a running BSP worker can renew across a tick without requeue
when its ordinary CPU path is unreserved and there is no competing
shared selection or idle refill. The [renewal checks](../adr/0177-local-dispatch.md#retain-a-migratable-bsp-worker-with-no-shared-contender)
preserve the deadline and current root ownership.

### Receiver dispatch

A successful answer to a parked worker can enter its active home
AP's local loan queue without an intermediate shared run-queue entry.
Use the [admission and rollback rules](../adr/0177-local-dispatch.md#publish-a-parked-receiver-to-its-active-home-ap).
A worker that waited on its AP can be answered under the mailbox
[endpoint](../adr/0180-ipc-endpoints.md) alone. Any other sender holds
RUNTIME and the endpoint through publication. The
ordinary comparison window stays at 16. Creating the first loan on
an idle CPU still requires the existing idle protocol.

## AP dispatch ownership

[Committed arrivals](../adr/0177-execution-ownership.md) include new
children, activated packages and successful parked replies. Eligible
frames join an active AP's task queue. The ranking window bounds the
selection scan. Capacity follows the task table. Blocking AP receives
consume their loan before releasing lifecycle ownership. A deferred
recall reservation stays on the departing AP stack until settlement.

The [local ready queue](../adr/0177-preempted-ready.md) compares the
best of up to 16 cooperative or newly runnable entries and the best
of up to 16 preempted entries. Both use the same weight comparison.
Equal ranks alternate between populated chains.
