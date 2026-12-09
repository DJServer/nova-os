# ADR 0117 — Heap calls served on application processors

[ADR 0113](0113-ap-served-calls.md) served only the calls that need nothing but the runtime on the AP that runs a lent task. Calls that use the frame window still restarted on the BSP. Heap growth and shrinking are the commonest of them: the 64-tenant guest's grower grows its heap one page at a time to its domain's limit. Each growth ended the lent slice, travelled to the BSP and waited there for its turn. This milestone serves heap growth and shrinking on the AP.

## The frame window on any CPU

The frame window is one PTE in the bootstrap root's window table. A CPU maps a frame there to zero, copy or scrub it, and unmaps it afterwards. Each change of the PTE invalidates the window's page, but only on the CPU that makes the change. That is why ADR 0111 kept the window on the BSP.

The invalidation turns out to be enough for any CPU, given two rules that already hold:

- **Under the lock.** The window belongs to the runtime, and only the CPU that holds the kernel lock changes or reads it.
- **Inside its own mapping.** A CPU touches the window's address only between its own map and unmap.

A translation another CPU cached is never used. A CPU can cache one speculatively while another CPU has a frame mapped, but it drops it at its own next mapping: the write of the PTE is followed by the local invalidation, before any access.

A CPU uses the window only under the bootstrap root, which maps the window table. `FrameWindow` still checks this.

## Changing a lent task's address space

Heap growth maps fresh frames and page tables into the task's root. A shrink unmaps and scrubs them. Both need the task's residency edit guard, which is granted only while no CPU pins the root. On the BSP, the call recalls a lent task before it changes it. An AP that runs the task cannot recall it from itself: the recall would wait for the AP's own slice to end.

The AP serves the call in these steps, under the kernel lock:

1. It switches to the bootstrap root. The CR3 load flushes the task's translations.
2. It unpins the task's root on itself. It keeps the task's execution, so no other CPU can take the task, and the task stays lent.
3. It runs the same growth or shrink as the BSP. That includes the domain's admission and charges, and the frame accounting that ADR 0106 checks. It reaches the address space through `lent_space_mut`, which asserts that the task is lent to this AP, instead of recalling it.
4. It pins the task's root again and switches back to it. A shrink's unmapped pages leave no translation behind, because step 1 flushed them.
5. The slice goes on with the call's status and value.

No other CPU holds translations of the task's root. A CPU that ran the task earlier flushed them when it switched away. While the AP holds the lock, the BSP cannot reach the task to change it.

## Alternatives

- **Per-CPU frame windows.** Each CPU would map frames at its own address, and frame work could run in parallel. The runtime is still behind one kernel lock, so nothing would run in parallel yet, and each window would need its own PTE in every root that maps the window table. Rejected for now. It becomes worthwhile when allocation leaves the single lock.
- **Recall to the BSP.** The AP would give the call back and the BSP would serve it, as before. That keeps the frame window on the BSP, but every heap call costs a trip, which is what this milestone removes.
- **A shootdown of the window.** Broadcasting an invalidation of the window's page after each unmap would also make the window safe from any CPU. It is unnecessary given the two rules above, and costs an IPI per frame.

## Threat model

A tenant's heap call on an AP gets the same checks as on the BSP. The domain admits the growth against its quotas before any frame is taken, the charges follow the frames, and a failed growth returns what it mapped. The AP changes only the address space of the task whose call it serves: `lent_space_mut` asserts that the task is lent to this AP. A tenant cannot point the call at another task. The scrubbed frames return to the shared pool through the same path as on the BSP, so a shrink leaks no data to the next owner.

## Acceptance tests

- **Heap calls on APs.** The 64-tenant harness requires heap changes served on APs.
- **No faults.** The same harness requires that no lent slice faulted. A heap call that resumed its task under the wrong root would fault and restart on the BSP.
- **Accounting.** The scale scenario's grower and adversaries check their domains' charges as before.

## Counting

The loan report adds `N of them heap changes` to the served calls. The 64-tenant harness requires heap changes served on APs.

## Results

QEMU TCG on a macOS arm64 host, four vCPUs. In the 64-tenant guest, the APs served 1240 calls, 999 of them heap changes. Milestone 116 served 203 calls in the same scenario. The domain guest's heap steps ran on the BSP in that run.

## Consequences

- The grower's thousand heap calls no longer each cost a trip to the BSP.
- The frame window is no longer bound to the BSP. It is still a single window behind the kernel lock, so frame work on different CPUs is serialized. Per-CPU windows would let it run in parallel, once more of the runtime leaves the single lock.
- Calls that use devices, the RTC, user memory copies or buffer mappings still execute on the BSP. Buffer and mailbox record pages are object pages, so mapping them from APs needs an object-page shootdown. That remains for item 7.
