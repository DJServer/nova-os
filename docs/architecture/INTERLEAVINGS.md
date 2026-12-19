# AR2 bounded handoff models

Run `cargo test --locked -p nova-tests --test handoff -- --nocapture`.
[Source](../../tests/tests/handoff.rs) enumerates every shuffle of two
ordered streams, with no random seed. The eight tests cover 56 schedules
each in reference and mutated mode. Every reference schedule passed.
Each mutant must fail and reproduce its shortest witness, breaking ties
by byte order. Terminal liveness checks evaluate only complete schedules.

| Rule | Streams and shortest mutant witness | Kernel replay target |
| --- | --- | --- |
| I1 | Accept vs withdraw. AW duplicates execution when withdrawal ignores acceptance. | profile-lock, rotation::switch and claims in paging.rs |
| I1 | Two BSP checks vs AP restart. PC misses a published restart if the ordinary mask excludes the BSP. Uses CpuQueues. | profile-lock, open-period settlement |
| I1 | BSP acceptance vs withdrawal and lending. WL loses restart affinity if withdrawal clears the bit before the first switch. | profile-lock, offer_restart and restore |
| I2 | Flush then unpin vs retire. R recycles while pinned. | test-task-scale, loans::depart and object unmap |
| I3 | Queue then ticket poll vs recall then holder wait. QRHT strands the holder if the AP insists on entry before departure. | profile-lock, call_guard and settle_loan |
| I4 | Publish then halt vs enqueue. EPH sleeps through an early enqueue without the final check. | test-wakes, final BSP queue check and IRQ counters |
| I5 | A reserves then spends, B reserves then cancels. AB overspends when held time is omitted. Six orders at five rollover boundaries including the no-intervening-roll case. | test-cpu-demand, reserve_slice and roll_period |
| I6 | Wait vs close then new generation. CNW accepts a stale waiter. Wait then close vs send. WSC delivers twice if the sender retains the waiter. | test-domains, mailbox transfer, wait and destruction |

Each stream completes, pending polling is fair and each transition is
atomic. One generation change, two actors, one root budget unit and one
endpoint suffice for these counterexamples. I5 uses the actual ABI
slice_budget calculation. Other state transitions are specifications.
Probe targets exercise the corresponding subsystem without forcing every
interleaving. These models cannot establish weak-memory ordering, timer
delivery or implementation equivalence. The first I3 test expected QRTH.
Enumeration also found QRHT, the earlier equal-length witness now pinned.
