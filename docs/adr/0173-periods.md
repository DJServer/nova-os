# ADR 0173 — Keep the 100 ms default pending measured rollover costs

Run `cargo test --locked -p nova-tests --test cpu_reference -- --nocapture`.
Seven host tests and clippy passed on December 17. [Model output](../measurements/173-periods.txt)
covers 5, 10, 20, 50 and 100 ms. No guest policy change.

In the five-CPU model, four parallel workers share a one-CPU cap beside
a tenant guaranteed three CPUs. Compare no credit with carrying unused
service up to 25% of a period after one quiet period. A fifth CPU allows
spare competition. Check total usage against elapsed entitlement at every
rollover and the neighbor's minimum every period. No cycles are borrowed
from future periods.

Without burst, the domain spends three quarters of the period capped.
At 100 ms this means a 75 ms service gap. Credit reduces the first
post-idle tail to 10 ms but the longest gap is still 55 ms due to
competing guaranteed work. The following two saturated periods return
to 75 ms. At 5 ms the steady gap is 3.75 ms, with 200 rather than 10
rollovers per second. These counts do not measure CPU overhead. The
model has perfect timers. A 5 ms policy would also require revisiting
the current 10 ms BSP tick and shared disk window. Keep burst disabled
and require hardware latency distributions before changing defaults.
