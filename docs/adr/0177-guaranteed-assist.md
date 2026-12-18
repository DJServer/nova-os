# D18 — Honor a supervisor yield beside guaranteed AP work

A polling supervisor can keep the BSP active while two entitled
workers compete on the only AP. The fixed-task early return used only
the local queue. Even with a spare BSP, an AP alone cannot deliver
140 ms per 100 ms. A blocked supervisor already permits stealing.

Let the yielding parent consider a queued guarantee when it has no
local replacement. Use the existing BSP steal transaction under
scheduler ownership. Check peer sets, dequeue accounting, execution
claims and throttling as for idle stealing. Do not take ordinary work
on this fallback. Keep the normal turn for a pending supervisor reply.
A racing dequeue leaves no result and no new ownership. The queue
mask is advisory. A later enqueue remains eligible at the next yield.

This fixes the measured cooperative workload. It does not establish
service for a non-yielding supervisor or remove the shared transaction.
Keep timer policy and period thresholds unchanged. A dedicated CPU set
cannot supply tasks to the shared BSP through this path.
