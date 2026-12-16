# ADR 0167 — Match reservation to exclusive placement

Supersedes the one-sided capacity check in ADR 0125. A tenant with
exclusive CPUs cannot use shared APs. An eight-CPU machine could admit
a four-CPU guarantee and then narrow it to two CPUs. Even if the BSP
served this tenant alone, the promise would exceed placement capacity.

Require equality between an active exclusive allocation and its guarantee
in both update directions. A limit can remain higher for later release.
Count neither exceptional BSP execution nor incidental idle workers as
reservation capacity. Reject a mismatch with the existing overcommit
status before updating the tree, counters, masks or queues. A controller
must release a set before resizing the reservation and requesting new cores.
The existing release and regrant are separate operations. No ABI change.

The current placement choices are disjoint whole cores or a common pool.
Selection excludes previously dedicated CPUs, the bootstrap core and
incomplete sibling groups. All descendants share their top-level placement.
For capacity C, system reserve S and disjoint exclusive sizes D, the root
admission bound leaves shared reservations at most C − S − sum(D).
This follows by substituting each exclusive guarantee exactly once.
Child guarantees stay within the parent and limits stay nested. Arbitrary
overlapping affinity masks are unsupported and would require separate
feasibility checks before adding such an interface.

Rejecting a guarantee when few tasks currently run would prevent reserving
capacity before spawn. Instead test the independent runnable parallelism
constraint in M166. Reservation admission does not prove actual delivery.

Host tests compare parent, sibling and child quotas across failed updates
and cover whole-core selection. The guest attempts both excess directions
by one microsecond before exercising release and regrant under load.

December 16 local validation on the M165 setup passed cargo xtask check,
40 domain and 43 SMP tests (one optional admission benchmark ignored)
and cargo xtask test-cpu-isolation on 1, 4 and 16 vCPUs, each exit 59.
