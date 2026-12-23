# ADR 0119 — Object calls on APs with a lazy object-page shootdown

After [ADR 0118](0118-per-cpu-placement.md), ordinary tasks ran on APs. Their mailbox creates and destroys and their domain queries still ended the slice and restarted on the BSP. In the 64-tenant guest, mailbox creates were the commonest restart: 15 of 18. Domain usage queries made 2 more.

A destroy unmaps an object page: the kernel page that holds the mailbox's record. Object pages had a rule: only the BSP maps or unmaps them, and its local invalidation flushes the only translation. That rule kept these calls on the BSP. This milestone replaces it, and serves the calls on the AP that runs the caller.

## Who may hold a translation

Object pages live in the kernel half of every root. Any CPU that reads a task record, mailbox record or domain record under the kernel lock may cache a translation of it. Since [ADR 0113](0113-ap-served-calls.md), an AP reloads its root each time it takes the lock, which drops every cached translation: PCID and global pages are off. The BSP did not need to, because it was the only CPU that unmapped object pages.

## The lazy shootdown

When an AP unmaps object pages, the BSP must not use a translation it cached earlier. The frame behind the page returns to the pool scrubbed, and the next owner may be another tenant.

- **Counting unmaps.** Each object-page unmap invalidates the page on its own CPU and increments a global unmap count, under the kernel lock.
- **Checking on the BSP.** When the BSP takes the lock, it compares the count with the one its translations reflect. If the count moved, it reloads its active root before it touches anything. When it releases the lock, it records the count: its own unmaps under the lock invalidated its own translations.
- **The rule this relies on.** Every CPU touches object pages only under the lock. APs flush at every acquisition, as before. A translation the BSP caches speculatively while an AP holds the lock is dropped before the BSP's next access.

No IPI is sent and no CPU waits for another. A flush happens only when the BSP next needs the runtime, and only if an AP unmapped something since its last view. Mapping needs no flush: no CPU caches a translation of an unmapped entry, and every CPU dropped its translations of the page's earlier mapping.

## Calls served on the AP

- **Mailbox create and destroy.** These run under the bootstrap root, because the frame window zeroes and scrubs the record page there ([ADR 0117](0117-ap-heap-calls.md)). The task's root stays pinned on the AP, since its tables do not change. The AP switches back to the task's root afterwards. Admission, charges, reports and the frame accounting are the same functions the BSP runs. A destroy that ends a parked or lent waiter answers it exactly as on the BSP.
- **Mailbox grant.** It needs only the runtime.
- **Domain query, usage, quotas and release.** These read the domain tree or empty one of the caller's capability slots. None maps anything or touches user memory.

The loan report counts them as `N of them object calls`. A new line reports the object pages unmapped on APs and the BSP's flushes:

`Object pages: APs unmapped U object pages, and the BSP flushed stale translations F times before touching object pages.`

## Tests

The 64-tenant hoarder now creates and destroys 64 mailboxes before it hoards. Each new mailbox must have a new handle and an empty record, so the page mapped after a destroy carries no data from the record before it. The harness requires:

- object calls served on APs;
- at least 64 unmaps on APs;
- at least one BSP flush;
- no more flushes than unmaps on APs;
- the mailbox create and destroy lines, counted with the churn included.

## Alternatives

- **An IPI shootdown at each unmap.** The AP would interrupt every CPU and wait for acknowledgements while holding the kernel lock. A halted or lent CPU would delay the call, and the cost would grow with the number of CPUs. The lazy scheme costs nothing until a CPU next takes the lock.
- **Reloading the BSP's root at every acquisition.** Simple, but the BSP takes the lock thousands of times per program. The count limits flushes to the acquisitions that follow an AP unmap.
- **Per-CPU object windows.** These would avoid shared translations altogether. They are a much larger change to how records are addressed.

## Threat model

The shootdown protects tenants against a stale kernel translation that would let the BSP read or write a scrubbed frame after it went to another owner. The calls served on APs make the same capability and quota checks as on the BSP. A tenant can make the BSP flush once per acquisition at most, by destroying mailboxes. That costs the tenant one call per flush and is bounded by its mailbox quota.

## Consequences

- Restarted calls in the 64-tenant guest fell from 18 to 4.
- Object pages may be mapped and unmapped by any CPU under the lock.
- Buffer creation and destruction, domain creation and destruction, spawning, exits, console writes and device calls still execute on the BSP. Buffers and domains can use this shootdown next.

## Results

QEMU TCG on a macOS arm64 host, four vCPUs, 64-tenant guest:

- The APs served 1861 calls, 452 of them object calls: the hoarder's 64 churned creates and destroys, its 320 hoarded creates, and the tenants' calls.
- 3 system calls restarted on the BSP. Milestone 118 restarted 18 in the same scenario.
- `Object pages: APs unmapped 64 object pages, and the BSP flushed stale translations 64 times before touching object pages.`

## Later change

Since [M177](0177-lock-holder-work.md#lazy-object-flush-on-aps) an AP also
compares the count and reloads its root only when it moved.
