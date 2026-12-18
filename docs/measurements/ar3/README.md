# AR3 development baseline

Parent 0babc4d plus the AR3 diagnostic changes. Apple M3 Pro, Darwin
arm64, Rust 1.100.1, QEMU 11.1.4 x86_64 q35 TCG, EDK2, release kernel
builds. [Commands](../../TESTING.md#ar2-and-ar3-development-checks).
[Initial report](initial.txt) starts with image SHA-256 values.
[Failures](failures.txt) are retained even when a later run succeeds.
The scale, lock and benchmark images use 256 MiB. CPU demand uses
128 MiB with two threads per core on SMP. One guest per topology and
profile mode, three trials per benchmark condition and three demand
boots per topology. All four initial commands eventually collected
their matrix, with 24 guest exits at 59. Demand failed host checks.
The earlier rejected benchmark boot is additional.

## IPC under competition

[Raw windows](benchmark.csv) and [domain samples](benchmark.domains.csv)
separate load, trial and instrumentation. Each window times 1,024
request/reply exchanges. The values below are the median of three
per-window p99 values in ns with instrumentation disabled. They are
not pooled percentiles. The benchmark uses a different kernel feature
set from the lock profile and excludes BSP pair admission.

| vCPU | Idle | CPU neighbor | Storage neighbor |
| ---: | ---: | ---: | ---: |
| 1 | 122731 | 163643 | 156657 |
| 2 | 201942 | 195944 | 191946 |
| 4 | 236909 | 246905 | 18123024 |
| 8 | 232933 | 262925 | 16798214 |

The storage tail warrants separate tracing of synchronous BSP work,
AP restart, device polling and queue delay. The data cannot attribute
it to a specific lock. On two CPUs the observer consumes the only AP
in the benchmark and scale guests. Do not interpret those rows as two
worker CPUs. The initial UP harness expected wait and hold despite the
private borrow. The replacement rejects those acquisitions on UP,
requires selection on UP and retains the SMP requirements.

## Capacity and timing

Scale runs first fill the buffer window and exercise table limits, then
create 1,280 workers, exchange 64 peak replies and cancel the workers.
All four restored the frame baseline. The BSP charge exceeded elapsed
time by 4,868,738 us on UP and 1,746,852 us on two CPUs. The benchmark
also exhibits this mismatch. Per-task and domain totals can agree even
when both include the same excess. In tasks.rs activate_selected and
rotation.rs switch the incoming claim starts its clock before outgoing
release stops the old clock. This creates overlapping accounting
intervals. Quantify that overlap before assigning the entire excess
to it. Correct the clock boundary separately from execution ownership.

The demand image initially reserved an observer on two CPUs, yet
requested 140,000 us in a 100,000 us period. All three runs lacked AP
renewals. The eight-CPU second trial exceeded 125,000 us at 133,053 us.
Preserve the original minimum-service and period gates. The diagnostic
control frees the sole AP on two CPUs only. It does not correct policy
admission in the observed image.

## Dispatch

Only 4 and 8 CPUs provide both an observer and an independent worker AP
for the paired profile comparison. The decision counters span the
whole program including two-owner rotation before the scale phase.
Attempts are BSP timer and yield calls to rotation. Every attempt must
equal one switch or one miss. The ordered miss classes are no active
pair, concurrent withdrawal, two-turn bound, eligibility or competing
work, and timer priority or post-charge deadline. Inactive calls include
continuation without runtime entry. A miss does not measure lock waits.

The ns records give count, p50, p95, p99 and maximum for runtime wait,
AP call wait, hold and selection. Unobserved AP call wait p99 was
3,929,860 ns on four and 9,435,438 ns on eight. Counts differ. Profile
metrics cannot be combined with benchmark windows to infer causality.
The measurements establish coverage, not sustained throughput or a
hardware performance claim. Repeated matched native trials and the
extended matrix in the scale audit remain release work.

## Demand control and disposition

[Control report](control.txt) replaces only the CPU-demand image and
its 12 boots. The other three image hashes and results are reused.
[Dispatch and charge records](demand.txt) accompany the control. The
two reports collapse the identical parent and child period rows only
after checking equality. All control guests exited 59. Nine passed
host acceptance. All three two-CPU boots failed (93,665, 94,908 and
95,519 us minimum service against 140,000 us). The AP renewed leases.
The supervisor polls the clock and yields during the timed interval.
Trace placement and BSP availability before attributing the shortfall.
An eight-CPU replay passed but the earlier miss remains recorded.

AR3 records the baseline with failures as allowed by the roadmap.
No thresholds changed. The independent architecture job will fail
when demand misses recur. Its rejection tests passed locally. Remote
Actions execution is unverified. The workflow archives diagnostics
on failure. Neither the control image nor the benchmark is a release
candidate. See [D16–D19](../../audit/TECHNICAL-DEBT.md).
