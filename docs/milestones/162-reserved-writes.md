# M162 — Shared writes and outstanding reservations

Same host, topologies, workloads and thresholds as [M161](161-delivery.md).
[ADR 0162](../adr/0162-reserved-write-window.md) documents scheduling,
the demand proxy and the limits of synchronous service.

- [First trial](../measurements/162a-local.txt) passed 15/15 with a
  midpoint wake. It did not separate hard throttle counts from deferrals.
- [Early release trial](../measurements/162b-local.txt) passed 13/15.
  One ordinary-clock sibling window left 156704557 ns uncovered at
  the end. One instruction-clock victim averaged 781 sectors against
  809 while passing full periods. Remove release before the midpoint.
- [Fixed midpoint trial](../measurements/162c-local.txt) passed 14/15.
  A victim completed nine writes, 432 sectors against 462. The host
  regression covers that residual after the request count is met.
- [Final run](../measurements/162-local.txt) passed 15/15, all guest
  exits 59. Outstanding claims may now extend a pending batch until
  75 ms. The six disk boots deferred 32 to 36 calls each, with 28 to
  32 requeues before rollover. The ordinary-clock guaranteed writer's
  minimum requests/sectors were 15/720, 13/624 and 14/672 against
  10/507, 9/476 and 10/521. These samples do not establish a hard
  bound under host scheduling delays or device failures.

Cargo xtask check and test passed with 399 passing host tests, one
optional timing test ignored, 118 QEMU exits and final halt acceptance.
The previous suite attempt failed the four-CPU wake ratio (36 AP
interrupts against 78 timer ticks). The final run recorded 44/77.
The ratio remains variable. The storage progress and disk reopen tests
passed on the intermediate early-release version.
