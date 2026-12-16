# M166 — Deterministic CPU reference

Run `cargo test --locked -p nova-tests --test cpu_reference`. The four
original tests cover arrival, sleep, wake, exhaustion, rollover, weighted
spare time and insufficient runnable parallelism on 1–256 modeled CPUs.

The independent model advances in integer microseconds. In each step
assign at most one CPU per ready worker, in domain order for tied
guarantees, then by least excess divided by weight. Charge immediately,
checking spent plus idle equals elapsed times CPUs and each cap holds.
Explicit tick events close at most one eligible period. With two CPUs
and a cap of 140000, a delayed tick at 162402 leaves 184804 idle CPU
microseconds. Replay M164 and M165 durations as inputs. The serial
summaries lack event order, so this cannot recreate their actual dispatches.

The reference models a flat shared pool with perfect accounting and
no switching overhead. It deliberately excludes tree placement, kernel
lock waits and hardware interrupts. Compare invariants and feasible service
with measured execution. Never use simulated time as guest evidence.

## Additional guest probe

Run `cargo xtask test-cpu-topologies` for one cold boot each at 8, 12,
24 and 32 logical CPUs with two threads per core. It uses the M165 demand
image, checks minimum service, aggregate, weights and exclusive sets,
and retains individual serial logs in target/genesis. Above 32 the weight
workload saturates its 64-task group. The original three rounds on 1, 4
and 16 remain mandatory. The separate 256-vCPU boot probe covers topology
enumeration without this workload.

### First local sweep, December 16, 2026

[M165 setup](165-cpu-contract.md), same demand SHA-256. See [results](../measurements/166-topologies.txt).
8 and 12 vCPUs exited 59 with minima of 184632 and 163897 µs.
24 and 32 vCPUs missed the 240 s prompt deadline. Last logged domain
spawns were 25 and 26. The positions changed slowly, so these are
timeouts without proof of deadlock. In a separate 24-vCPU QEMU monitor
snapshot after a serial pause, 18 APs sampled in settle_loan and the BSP
in nova_timer_handler polled the same RUNTIME ticket word. This motivates
testing shorter queues in M168. A single sample cannot establish cause.
