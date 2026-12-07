# ADR 0096 — Memory guarantees and limits

[ADR 0093](0093-tenant-resource-model.md) gives every domain a guarantee and a limit for memory, and [ADR 0095](0095-memory-accounting.md) charges every run-time frame to one domain. This milestone enforces both at the charge points and adds admission control for the settings.

## Quotas

`nova_abi::domains::Quotas` keeps a guarantee and a limit in frames for each domain slot:

- **Capacity.** The root's guarantee and limit are the capacity: every frame the domain tree may hold. That is the frames of the program's first tasks plus every frame the allocator can still supply. The domain supervisor's tree is capped at 48 frames, a small machine that its test can exhaust.
- **System domain.** It is guaranteed the frames of the program's first tasks, and its limit is the capacity.
- **New domains.** A new domain has no guarantee and its parent's limit.
- **Teardown.** A destroyed domain's guarantee returns to its parent, because only live domains count.

The root's and the system domain's quotas cannot be changed.

## Admission of settings

Configure sets a domain's guarantee and limit. The kernel refuses a setting when any of these holds:

- **Invalid.** The guarantee is above the limit.
- **Over the parent.** The limit is above the parent's limit.
- **Overcommitted.** The guarantees of the parent's children would sum above the parent's guarantee. Guarantees are carved out of the parent's and never overcommitted. Limits may overcommit.
- **Below the children.** The domain's children's guarantees would sum above the new guarantee, or a child's limit would pass the new limit.
- **Below what is held.** The subtree already holds more than the new limit.
- **Not backed.** The new guarantee needs frames that are not free now.

Statuses:

| Status | Value | Meaning |
| --- | --- | --- |
| Bad argument | 12 | The guarantee is above the limit. |
| Overcommit | 40 | Any of the other refusals above. |

## Reserved frames

A guarantee reserves frames whether or not its domain uses them. The reserve is computed bottom-up:

- **Pool.** A domain's pool is its guarantee less what it carved out for its children.
- **Demand.** A domain's demand is its own frames plus what its children spill.
- **Spill and unused.** The pool covers the demand. A domain spills what its pool does not cover, and the part of its pool that is not covered stays reserved and unused.

The unused parts of all domains below the root are the reserved frames. A sibling without a guarantee therefore cannot spend frames reserved for another domain, at any depth.

## Admission of charges

Every new charge is admitted first: a child's address space, heap growth and a new shared buffer. A charge of n frames to a domain succeeds only when both hold:

- **Limit.** The domain and every domain above it stay within their limits. Otherwise the request fails with over limit (39).
- **Reservation.** The frames in use, the n new frames and the reserved frames after the charge fit in the capacity. A charge within the domain's own unused guarantee, or an ancestor's, always passes this check. A charge above the guarantee passes it only from frames that no guarantee reserves. Otherwise the request fails with no memory (4).

A refused heap growth or buffer allocates nothing. A spawn builds the address space first, because the frames that an argument line adds are known only then. If the domain cannot hold it, the address space is retired, scrubbed and returned at once, and spawn fails. Frames that a restarted service returned just before are placed again without admission.

The kernel asserts after every charge that the frames in use and the reserved frames fit in the capacity. No frame is ever taken from another domain's tasks.

## Operations

Two task-control operations join 53 to 57 for the domain supervisor's tasks:

- **Configure (58).** Takes a slot with the new configure right (16) in RDI, the guarantee in RSI and the limit in RDX, all in frames. It is denied for the root, the system domain and any domain the caller runs in. A member capability does not carry configure, so a tenant cannot raise its own quotas. It can set those of the subdomains it creates, within its own.
- **Quotas (59).** Takes a slot with read. Returns the guarantee, with the limit in the auxiliary value.

The kernel reports `Domain configure: id= guarantee= limit=` and each refused setting with its status.

## Test program

`domains.elf` adds a final phase to the scenarios of Milestones 094 and 095:

1. The root's quotas are the 48-frame capacity, and a new domain has no guarantee and the root's limit.
2. The victim is guaranteed and limited to 20 frames. A guarantee above its limit, an adversary guarantee of 19 frames when only 18 remain, a limit above the root's and a change to the root are refused.
3. The adversary, with no guarantee, grows its heap until memory runs out. It stops with no memory after 8 pages, holding 18 frames, and only the victim's guarantee is free.
4. The supervisor cannot create a one-page buffer above the system domain's guarantee or start a second adversary task, and the refused spawn keeps no frames.
5. The victim task starts in its reserve and grows its heap to its 20-frame guarantee. One more page fails with over limit.
6. Destroying both tenants returns their frames, and a new tenant can be guaranteed every frame except the system domain's.

Tenant B's task may limit a subdomain it creates. It cannot guarantee that subdomain a frame, because its own domain has no guarantee, and it cannot configure its own domain.

## Consequences

- A tenant that exhausts memory fails alone, and every guarantee holds whatever the other tenants allocate.
- Per-domain counts of kernel objects are still unbounded. [ADR 0097](0097-kernel-object-limits.md) bounds them with the same quotas. It also leaves limits at the capacity, the root's and the defaults, to the reservation check, so a full tree returns no memory rather than over limit, and it names the resource in the configure reports.
- Frames above a guarantee are not lent and reclaimed later. A domain keeps what it was admitted until it frees it. Reclaimable caches with their own bound come with the storage milestones.
- The reserve walk costs a pass over at most eight domains per charge.
