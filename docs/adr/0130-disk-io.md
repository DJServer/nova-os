# ADR 0130 — Disk I/O guarantees and limits

Since [ADR 0128](0128-tenant-namespaces.md), tenants' tasks reach the data volume through their namespaces. Since [ADR 0129](0129-disk-quotas.md), the volume bounds the space each tenant holds. But nothing bounded how often a tenant used the device. One tenant could keep the device busy and leave another none of it. This milestone implements roadmap item 14. A domain has disk I/O guarantees and limits per period, in requests and in sectors.

## How the device is used

All data-volume I/O runs on the BSP, which drives the controller synchronously with interrupts masked ([ADR 0127](0127-volume-v2-mount.md)). A task's storage call is served in full before any other task's. The device's time is therefore the BSP's time spent in the calls that reach it, and that time is charged as CPU time to the caller.

## Units and periods

A domain's disk I/O is counted per period in two units:

- **Requests.** Storage calls that transferred at least one sector.
- **Sectors.** The 512-byte sectors that the device read or wrote during those calls. These are counted below the sector cache, so a cache hit costs nothing.

The period is the CPU's period of 100 ms ([ADR 0122](0122-cpu-limits.md)). Its roll clears every domain's use of the period and keeps the busiest period, for usage reports. A served call is charged to the calling task's domain and every domain above it.

## Settings

`TASK_DOMAIN_IO` (80) takes the capability slot in RDI bits 7–0 and the unit in RDI bits 15–8, `IO_REQUESTS` (0) or `IO_SECTORS` (1).

- **The capacity.** On the root, RSI is the device's capacity per period in the unit, and RDX must be zero. This is the operator's statement of what the device sustains. Guarantees are carved from it, so none is admitted before it is set. It may not fall below the guarantees already carved.
- **A domain's quota.** On another domain, RSI is its guarantee and RDX its limit per period, zero for none. The rules of CPU guarantees apply:
  - the guarantee must be within the limit;
  - the limit must be within the parent's;
  - the siblings' guarantees must fit in the parent's guarantee;
  - the setting may not fall below what the domain's children hold.
- **Who may set it.** The caller needs the configure right and must be outside the domain. The system domain is refused.
- **Usage.** `TASK_DOMAIN_IO_USAGE` (81) returns a subtree's requests or sectors in all, and in its busiest period. It needs the read right.
- **Log.** The kernel logs `Domain disk I/O: capacity C unit per period` or `Domain disk I/O: id=D unit guarantee=G limit=L`.

## Admission

Each call that may reach the device is admitted before it is served. These are the VFS calls and the older file, listing, staging and theme calls. Only calls of a task in a domain below the root, in the domain programs, are checked:

1. **Limited.** If a domain on the task's path below the root has used its limit in either unit this period, the call waits.
2. **Entitled.** Otherwise, if a domain on that path is within its guarantee, it is served. Within means it has a guarantee, and has used less than it in every guaranteed unit.
3. **Reserved.** Otherwise the call waits if, in some unit, the root's use plus the unused guarantees of the other children of the root reaches the capacity.
4. **Shared.** Otherwise it is served.

Only a child of the root that reached the device in this period or one of the previous 10 holds its unused guarantee. An idle tenant therefore does not hold the device back for longer than a second. A tenant that wakes is entitled at once, and holds its guarantee from its first request on.

The window of 10 periods matters when a tenant has no CPU time. A first version held a guarantee only for a tenant active in this or the previous period. In one run of the acceptance test, the victim then got no CPU time for a whole period, while the adversary held 70% of the CPU. It lost its reservation, and the adversary kept the device: the victim made 2 requests in 800 ms. With the longer window, one request in a second keeps the reservation. When no guarantee is at stake, every tenant may use the device.

A waiting call is rewound to its `INT` instruction, and its task is throttled like a task over its CPU limit. The BSP runs another task or idles. At the next period the task is queued again and makes the call again. A call is charged after it is served, since its cost is known only then. A domain may therefore pass a bound in a period by its last request.

Without a calibrated TSC no period ends, so disk I/O is then not checked.

## Deviation from the roadmap item

The roadmap asks to tag block requests, also through storage services, and to schedule per-domain queues.

- **No storage services.** No storage service lies between tenants and the device: every tenant's I/O is a kernel call of its own task, tagged with that task's domain.
- **No queues.** Requests are not queued per domain, because the BSP serves each call synchronously. The admission decides at each call whether its domain's queue would be served this period, and a throttled task is that queue.

Per-domain request queues, and tags carried through a service, belong with asynchronous drivers and storage services outside the kernel. That is not yet in scope.

## Coupling with CPU time

A call's device time is CPU time of the calling task on the BSP. A tenant whose tasks get no CPU time issues no requests, whatever its I/O guarantee. In the acceptance test, the adversary was guaranteed 70% of the one CPU, and its writers took the whole device: the victim got 0 or 1 request per period. The victim's I/O guarantee, without any CPU setting of the victim's, held the adversary back once the victim's unused guarantee was at stake. The victim then reached its guarantee.

## Alternatives

- **Per-domain queues in a storage service.** A user-space service with asynchronous requests could reorder and merge them. It needs interrupt-driven drivers and a service boundary that the kernel does not have yet.
- **Charging time instead of requests and sectors.** Device time on the BSP is already CPU time. Requests and sectors are what a hosting plan states for disk I/O, and they do not depend on the speed of the CPU.
- **Estimating a call's cost before serving it.** The cost of a call depends on the volume's tree and the cache. Charging the measured cost afterwards bounds the error to one request per domain and period.
- **Reserving guarantees whether or not tenants use them.** This is simpler, but it wastes capacity that guarantees leave unused, which the vision rules out.

## Threat model

- **A tenant saturating the device.** It stops when its unused guarantees of others reach the capacity, or at its own limit.
- **Subdomains.** A tenant's subdomains are charged to it, and their guarantees come from its own.
- **Cost overshoot.** One request per domain and period may pass a bound.
- **Charged to the caller.** I/O the kernel does during a call is the caller's, such as finishing another owner's interrupted removal ([ADR 0126](0126-volume-format-v2.md)).
- **Not governed.** Tasks of the root, the shell and the desktop.
- **An overstated capacity.** If the operator states more capacity than the device sustains, guarantees can fall short. The acceptance test states three quarters of a measured rate.
- **Out of scope.**
  - Network I/O.
  - Asynchronous drivers.
  - Persistent settings (item 15).
  - Measurements on the reference server (item 16).

## Acceptance tests

- **Host test.** `domains::disk_io_guarantees_and_limits_follow_the_tree` covers:
  - admission against the capacity, the parent's guarantee and the limit;
  - an idle victim that holds nothing back;
  - a guarantee held for 10 periods after the last request and released after that;
  - the adversary held at the capacity less the victim's unused guarantee;
  - the victim's subdomain entitled for the guarantee;
  - a sector limit;
  - the period roll;
  - the return of a destroyed domain's guarantee.
- **`cargo xtask test-disk-io`.** On one CPU and a version-2 volume, all writers of a phase run in one window of 800 ms:
  1. The victim is measured alone, then the adversary's four writers alone.
  2. With 70% of the CPU guaranteed to the adversary, the two run together.
  3. The supervisor refuses 5 settings. It sets the capacity to three quarters of the adversary's rate and guarantees the victim half of it. The two run again.
  4. A tenant limited to an eighth of the capacity runs alone.
  - **What the host checks.** The victim fell below its guarantee without settings and reached it in both units with them. The limited tenant's busiest period was within its limits. Calls waited for a period.
- **Mutations.** See the milestone record.
