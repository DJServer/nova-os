# ADR 0177 — Local dispatch boundaries

Status: incremental. M177 remains open.

The BSP cannot keep a reference into a reclaimable task page between
interrupts. Allocate one execution clock per configured task slot after
the scheduler account array and before the two link arrays. This costs
24 bytes per slot before page rounding. The frame probe independently
checks the resulting allocation. Private clocks cover unpublished spaces.
Attach a published clock before enqueue, after the previous occupant
has ceased executing. Reinitialize its totals and domain on reuse.
An execution claim keeps the slot live and serializes charging. APs and
the BSP use the same clock across handoffs.

The BSP can renew an uncontested slice for fixed slots, pinned desktop
children and dynamic tasks on a uniprocessor. AP slots are contiguous
and registered before user execution. Hotplug would require a new
publication protocol. Preserve the deadline recheck, limits, pending
mailbox replies, deferred writes and idle AP balancing checks. An
ordinary migratable child on SMP still enters shared placement.

On APs, use the same peer mask as ordinary stealing to decide whether
placed work warrants interrupting local rotation or probing at idle.
Always consider the local queue even during ownership changes. Never
use the snapshot to authorize execution. Recall, admission, final CPU
checks and the global guarantee veto remain in force. A concurrent
arrival can require a subsequent wake or tick.

The next transition must move saved contexts and execution residency
together. Moving a queue head alone would let the observer see a running
task still queued, or allow retirement during a root switch. Require
zero measured attempts through a switch between distinct runnable
tasks before closing local dispatch.
