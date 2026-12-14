# ADR 0137 — Hierarchical storage dispatch

The BSP is the sole issuer. Keep at most one in-flight call and one suspended continuation per throttled task. Backpressure rewinds the gate and retries after period rollover. Destruction before retry drops that continuation. A dispatched operation finishes before the BSP can revoke the caller or recycle a domain. APs cannot submit VFS calls, change namespaces or retire the current BSP task.

At every ancestor reserve active children's unused shares, excluding the requesting branch. A parent's own traffic must respect all its children. Check both units before returning entitlement. A non-root limit is hard. The root capacity is a reservation envelope and spare device service remains work conserving. Keep an incremental sum per parent and recompute on period rollover. Test against a direct sum.

For packet operations, validate user memory and move the caller's row and handle allocator out under the runtime lock. Drop the lock before device access. Check other open rows under a short lock, restore the allocator and row even on error and only then copy results. No borrowed runtime data survives the handoff. The BSP never schedules a second storage operation inside the first.

Drivers, DMA buffers and recovery still run in ring zero. A wedged controller can require reboot. An isolated service needs revocable queue capabilities, generation-tagged completions, bounded pinned buffers and DMA isolation before cancellation can race completion.

## Sector settlement and failure semantics

For known sizes check the entire cost by subtraction. VFS metadata and cache misses make the exact volume cost unknown. The sole issuer reserves the remaining sector window at dispatch. Before each physical transfer it spends one token, including failed device attempts. Unused tokens expire when the call returns. The BSP charges actual attempts and one request if any sector was attempted. An AP rollover during a call puts the settlement in the completion period. No other guest call may issue in between. A cache hit consumes no device token.

If a further transfer would exceed the reservation, refuse it before accessing the device. Unwind the filesystem through its ordinary block error path, invalidate cache state and report TASK_BUSY for the failed call. Never replay a mutation automatically. A transaction larger than a fresh allowance may require reconfiguration. Transport errors retain their existing status. Bounded cleanup and recovery can require multiple calls. A policy reservation does not imply the media committed a write. In particular a caller must check state after a failed multi-step operation.

The manager publication path, binding, legacy storage calls and desktop-specific gates remain synchronous. The runtime lock no longer spans ordinary VFS packet transfers or tenant cleanup. The detached path has one BSP issuer and no independent BSP scheduling while it waits. Peer AP task execution and AP-local mailbox calls can progress. Release evidence must distinguish that from progress on a single CPU during a controller timeout.

## Fault containment probe

The separate storage-progress image arms one forced timeout from the I/O supervisor. After V2 commits unlink, the next real Virtio submission runs the entire poll budget without observing completions. It then executes the production stop path. This tests late completion isolation, not media latency. Only the probe has these counters and controls. A task in an unrelated domain continuously sends to and receives from its own mailbox. Count only successful AP receives while the BSP is inside the relevant operation. No message bytes are recorded. A second boot of the same volume performs the first mutation after interruption, then checks the recovered quota. The controller is not restarted in place.

The continuation test waits for actual disk throttling, cancels the domain, checks its capability before any regrant, creates a replacement in the same domain slot and watches two more periods. A numeric capability slot can be explicitly granted again. It is not a generation identifier.
