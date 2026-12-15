# 0160 — Preserve the selected task slot through a BSP switch

The BSP scheduler already returns a slot, address-space root and saved
context. Previously several callers discarded the slot. schedule_root
then scanned live records under the runtime lock to recover it from CR3.
That repeated lookup grew with the position of the chosen task and
touched unrelated task records in the critical section.

Carry the selected slot through preemption, yield, blocked calls,
IPC, task exit, service return and initial launch. The scheduler removes
a selected task from the queues before handing it to the BSP. Selection
and switch remain separate lock acquisitions. Only the BSP can republish
a selected task in between and it stays in the masked switch path.
Do not retain a reference to a record across the gap. Resolve the live
slot again under the runtime lock and require its root to equal the
selected root, including on a same-task return. Keep the existing
execution claim, residency tracking and release ordering.

This removes one scan, not the runtime lock. It introduces no new
lookup cache, mutable directory or task identity exposed to users.
The paired probe measures the whole workload, not an isolated switch.
