# ADR 0169 — Reserve bounded CPU time at AP offer

M165 measured aggregate tolerance but multiple CPUs could all observe
the same final portion of a capped ancestor's period. Under the runtime
lock, take the least of one AP quantum and the residual on every finite
non-root ancestor. Subtract both published service and outstanding grants
using saturating arithmetic. No finite cap means unrestricted dispatch.
Zero residual means park through normal placement and try at rollover.

One offer owns one grant. Record its domain and cycles before publishing
OFFERED. Increase held cycles along the entire non-root path, including
currently uncapped ancestors so an intervening cap change does not alter
refund membership. The running AP may read the grant only after claiming
the offer. Scale the existing one-shot timer down for a partial grant,
rounding up to a minimum of one hardware tick. A grant forbids local
continuation. A policy update cannot prolong an already issued grant.

Keep execution accounting independent. At the handoff back to the runtime
the AP has published its actual consumption or the offer never ran.
Retire the full reservation exactly once on cancellation, recall, normal
return, failed start or in-place exit. A later CPU reserves afresh.
Published service plus outstanding work can temporarily double-count a
return awaiting settlement, which is conservative for admission. Rollover
resets usage but retains grants until return. Quiescent assertions check
zero outstanding rows and equal issued and settled cycles. A domain slot
cannot be reused with a live reservation. Already parked work may wait
until rollover even after an early refund.

The runtime lock serializes grant changes. Charge publication remains
independent, so a late timer or a concurrent BSP claim can overshoot.
BSP execution still checks the current slice at PIT boundaries. This
does not provide a strict wall-clock cap. Timer conversion uses the
existing QEMU APIC assumption. Physical validation is outstanding.

The mapped domain account grows from 40 to 48 bytes. Update the independent
frame calculation accordingly. No persisted format or syscall changes.
The guest domains test requires a nonzero balanced ledger on SMP. Host
tests cover the final partial quantum, ancestor competition, simultaneous
claimants, cancellation and rollover arithmetic.

December 17, same M165 host. [Five four-CPU boots](../measurements/169-wakes.txt)
passed, all exit 59. The full suite passed with 412 host tests, one
ignored optional benchmark and 118 QEMU exits including panic 35 and
final halt acceptance. In its SMP domains guest 165698790 issued cycles
matched settlement. Mixed wakes were 47 AP to 96 PIT including 2 AP
and 82 PIT without loans. The loan cohort passed 45 to 14. Keep the
raw mixed miss visible. The capped workload used 198271 µs in 923672 µs.
Reservations do not eliminate overruns. Cargo xtask check passed.
