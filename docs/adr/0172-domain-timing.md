# ADR 0172 — Per-domain benchmark windows

Only the benchmark image adds an enqueue timestamp per task and six
64-bit atomic counters per mapped account (96 bytes total per account,
48 in ordinary images). The authorized supervisor opens an epoch under
the runtime lock after warmup. Each queue placement records the time
when enabled. Each ordinary, guaranteed or stolen selection records
completed queue residence and time spent selecting its candidate.
Reassignment keeps the original enqueue stamp. Skip requests already
queued at epoch start, unfinished waits and direct cancellation. The
selection interval lies inside the wait interval. It excludes ticket
waiting, context switch and idle scans without a candidate. Count
CPU throttle events separately. Publication runs under the existing
lock, and serial emission follows epoch closure outside that lock.

For every fully contained period, accumulate positive reservation minus
charged subtree time for guaranteed domains. This includes voluntary
idleness. Only a sustained runnable workload such as M165 can prove a
service deficit. Do not add ancestor and child service. The benchmark
keeps domains stable within each window. Slot numbers are local to a
window. Do not export names, capabilities, handles or message contents.

Run `cargo xtask benchmark`. Record an IPC request through its checked
reply. Sort 1024 observations and use nearest ranks 1014 and 1023 for
p99 and p99.9. The latter is the second slowest sample and sensitive to
outliers. Leave p999 empty for approximate kernel histograms. Each of
three trials pairs profiling on and off in alternating order after 32
warmups, with idle, CPU or synchronous storage neighbors. CPU and
storage loads must progress. The host rejects malformed distributions
and missing, duplicate or misplaced domain data.

## Local measurement, December 17

Same M165 host, 256 MiB per QEMU guest. Image SHA-256
`031722b65cf7f4016c19d1b4f565168bf94b98fd27c9db3424d39479af16776f`.
[Raw timing summaries](../measurements/172-timing.csv) and
[domain aggregates](../measurements/172-domains.csv) cover 54 windows,
three exits 59. Median of three profiling-off trial quantiles in ns.

| vCPU | Neighbor | p99 | p99.9 |
| --- | --- | ---: | ---: |
| 1 | idle | 101981 | 222959 |
| 1 | CPU | 323940 | 9442254 |
| 1 | storage | 154971 | 14292357 |
| 4 | idle | 208982 | 262977 |
| 4 | CPU | 378968 | 736938 |
| 4 | storage | 20866228 | 34417077 |
| 16 | idle | 369378 | 1154056 |
| 16 | CPU | 269546 | 431273 |
| 16 | storage | 21631554 | 31822383 |

The measured epochs counted 93571 dequeues, 350285627 ns selecting
tasks and no CPU throttles. These loads do not exercise finite CPU
ceilings. Use the M169 capped runs for enforcement. The storage neighbor
shows a substantial tail on SMP. Investigate blocking I/O and scheduler
wait separately before attributing cause.

Cargo xtask check and test passed with 416 host tests, one ignored
benchmark, 118 QEMU exits and final halt acceptance.
