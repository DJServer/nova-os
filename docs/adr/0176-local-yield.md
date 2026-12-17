# M176 follow-up — Complete an AP yield before settlement

The lent-task path used the runtime lock twice for a successful yield.
The first acquisition validated program policy and wrote the return
registers, then settlement acquired the same lock to place the task.
During the first acquisition the AP polled while checking for recall.

Program identity is fixed from startup to the final recall. Derive the
yield permission once from the same allowlist as the BSP. Every offer
overwrites this bit before publishing OFFERED. The AP's acquire claim
observes the bit, which cannot change while the AP owns RUNNING.
A permitted task-control yield only modifies the AP-owned saved frame
(status OK, value zero), increments existing statistics and ends the
slice. No object-page mapping or shared task record is accessed by
this handler. A disallowed yield follows the ordinary BSP restart path.
A recall racing a completed yield can take the returned context without
replaying it. The AP never waits on the recalling CPU to finish the call.

Preserve charging, unpinning, root switching and single-owner settlement.
Settlement wakes the BSP after it has made the result visible. The
earlier redundant wake before publication is removed. Mutable mailbox,
heap and domain operations retain their lock and translation refresh.
On the BSP the required trap ownership check also returns the immutable
program identity, avoiding another lock read. Check mutable authority
under the runtime lock as before.

For the lock-profile epoch, let S be served calls, Y completed yields,
R restarted calls and A AP call lock attempts (including exits). Require
S - Y <= A <= S - Y + R and Y > R. A restart can have an abandoned
poll or bypass polling altogether. With these bounds, one lock attempt
per yield fails even if all restarts bypass polling. This invariant
depends on the current set of locally completed calls. Revisit it when
adding more local operations. See [ADR 0159](0159-lock-profile.md).
