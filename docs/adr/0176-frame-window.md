# M176 — One runtime entry per BSP frame-window operation

The scheduler publishes the current root, program and immutable task
role together at a BSP root switch. Use that role to gate domain
and child operations, including the leader check. The check grants
no object rights. Domain generations, ownership, capability rights
and mutable resource charges still need their normal validation.
A role change for a live task would require invalidating the BSP
snapshot and all current loans before publishing new authority.

The frame window maps physical frames for the calling kernel on its
bootstrap root. Previously the BSP read the bootstrap root, switched
to it, executed a closure and restored the caller through four
separate runtime acquisitions. Each acquisition could queue behind
the CPUs whose tasks the caller was managing.

For heap changes, buffer operations, user memory transfers, package
control, spawn allocation, paged collection, mailbox lifecycle and
selected domain mutations, hold one guard across both switches and
the closure. The BSP keeps the execution claim while removing the user
pin on entry. Validate the active bootstrap root before touching the
window. Restore the requested root and trap snapshot before unlocking,
including when the operation returns an error. A caller already on the
bootstrap root can request that root again. Retirement instead leaves
the BSP on the bootstrap root and releases the retiring claim.

The closure cannot re-enter the runtime or block on another CPU
needing it. Multi-stage VFS calls that deliberately release the
runtime between stages retain separate transitions. This decision
can lengthen a hold. Count completed calls, including errors, in the
lock profile and examine waiting times alongside total tickets.
