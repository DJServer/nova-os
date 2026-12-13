# Milestone 136 — Kernel performance baseline

Measured locally on 14 December 2026 at `34c6972`. See [ADR 0136](../adr/0136-kernel-timing.md), [host samples](../measurements/136-host.csv) and [guest samples](../measurements/136-guest.csv). These are emulation and host-model observations. Reference-server performance and release acceptance remain open.

## Reproduction

- Apple M3 Pro, 11 cores, 18 GiB RAM, macOS 27.2.1 (26B131), Rust 1.100.1, locked workspace. Run the commands separately with no concurrent builds or other guests.
- `cargo test --locked --release --test domains admission_cost -- --ignored --nocapture` measures the production tree on the arm64 host with Instant. Occupied slots include two permanent domains. Each child has two units guaranteed in both dimensions, an unlimited cap and one charge. The last child has consumed both units and requests shared service. Warm up 1,000 times per size and time 3 × 10,000 decisions. Elapsed time includes clock reads and sample collection.
- `cargo xtask benchmark` uses x86_64-unknown-none release builds, benchmark feature, panic abort, one codegen unit, static relocation, kernel code model, software AES and POLYVAL and serial Curve25519. QEMU 11.1.4, q35 TCG, 256 MiB, default topology with -smp 1, 4 or 16 and a fresh 8 MiB V2 virtio disk per VM.
- EDK2 firmware under /opt/homebrew/share/qemu. SHA-256 for edk2-x86_64-code.fd is `33090cc07675baa5190d9f1e84bf5176b33bcbfa9bacac522961150cdb6dbb2a`. For edk2-i386-vars.fd it is `5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e`.
- Per topology, run one supervisor and a separate relay domain with an idle, spinning or storage neighbor in turn. Storage loops over file creation, a 4 KiB write, close and unlink. Run three pairs per load, alternating which window records first. Each window warms up for 32 exchanges then verifies 1,024 sequential replies. Yield before every sixteenth exchange including the first. Throughput includes yields. Individual round trips exclude the explicit yield. Earlier 128-exchange trials sometimes saw no neighbor progress. Reject a CPU neighbor without charged time and a storage neighbor without physical requests.
- The probe domains executable requests a 32 KiB stack per task, including space for the supervisor's 8 KiB sample array. Kernel histogram state occupies 16,464 bytes. A disabled window retains instrumentation branches. The overhead column is the median paired change in elapsed time from disabled to enabled, including workload variation. Negative values indicate noise or scheduling differences. Neighbor counters bracket the timed loop and include surrounding control calls.

## Interpretation

Report the median of window percentiles, median throughput, total samples and largest individual maximum. For sparse metrics use only the windows with observations. Each CSV metric row repeats the same window's progress fields. Count them once per window. Guest IPC and host percentiles use sorted samples. Kernel percentiles use histogram upper bounds. Zero can reflect virtual clock resolution. The counters overlap and cannot be added.

- wait covers runtime lock acquisition via with. ap_wait covers AP call and exit attempts including recalls. hold covers instrumented critical sections. select covers BSP next-task selection.
- admit measures guest disk admission. storage covers data volume service. poll includes virtio completion processing after notification. orphan measures V2 reclamation during removal. These nested scopes do not identify the owner of a particular maximum.

## Verification and decision for 137

The first four-CPU storage probe hit the loan assertion with state RUNNING. The revised idle selection retained the assertion. The SMP regression and histogram boundary test passed. In an isolated source copy, cargo xtask check and cargo xtask test exited 0 with 384 host tests and 116 expected QEMU exits. The host timing test runs separately. The panic probe exited 35. Ordinary boot reported `Acceptance: four tasks retired, replies 42 and 118, CPL=0 HLT=1 IF=0`. The 16-CPU guarantee case delivered 1,642,959 us in 1,332,488 us. Keep the [135 timing failures](135-isolation-regressions.md) visible. No thresholds were relaxed.

Proposed for review before 137, pending owner agreement. Compare identical topology, load, machine, firmware and collection mode. Investigate a median p95 increase above 15% or a throughput decline above 10% in repeated runs. Reject any loss of active-domain progress. Check sibling delivery separately. These provisional thresholds are not an automated acceptance gate.

## Findings

All three guests printed `Disk I/O completed.` and exited 59 after 18 windows each. AP startup reported 0/0, 3/3 and 15/15 parked. Calibrated frequencies in vCPU order were 1,000,084,913, 1,000,284,909 and 999,484,922 Hz.

1. Prioritize storage under the runtime lock. At four CPUs the longest hold was 76.006 ms and the longest data service was 75.992 ms. At sixteen CPUs, IPC p95 rose from 0.213 ms idle to 16.077 ms with storage. Check request ownership and completion outside the lock as an experiment. Preserve cancellation, accounting and durability. The similar maxima alone do not prove causation.
2. Profile batched reclamation and interrupt-driven completion separately. At sixteen CPUs orphan cleanup p95 was 6.819 ms. The three enabled storage windows recorded 405,872 poll intervals for 940 orphan samples. Count device completions separately from domain charges.
3. At 1,024 slots host admission p95 was 8.125 us versus 0.125 us at eight. Compare incremental active-sibling accounting against the existing scan and verify both delivery and idle borrowing before adopting it. Do not treat faster admission as proof of the missing 50/50 guarantee.

## Host admission

| Slots | Samples | p50 ns | p95 ns | p99 ns | Max ns | Calls/s |
| --- | --- | --- | --- | --- | --- | --- |
| 8 | 30000 | 83 | 125 | 125 | 8959 | 7776050 |
| 64 | 30000 | 625 | 917 | 917 | 49166 | 1501962 |
| 256 | 30000 | 1833 | 1875 | 1959 | 4916 | 534265 |
| 1024 | 30000 | 7833 | 8125 | 8375 | 14000 | 126655 |

## Guest progress and recording cost

| vCPUs | Neighbor | Off RTT/s | On RTT/s | Paired elapsed change | Neighbor CPU ms (on) | Neighbor requests (on) |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | idle | 16965.8 | 15508.0 | +9.2% | 0.0 | 0 |
| 1 | cpu | 1452.0 | 1450.4 | +0.1% | 638.83 | 0 |
| 1 | storage | 1463.6 | 1452.4 | +0.8% | 635.93 | 118 |
| 4 | idle | 5936.2 | 5212.0 | +14.8% | 0.0 | 0 |
| 4 | cpu | 6074.4 | 5213.4 | +16.5% | 198.22 | 0 |
| 4 | storage | 151.3 | 166.0 | -8.8% | 6033.67 | 941 |
| 16 | idle | 6164.1 | 5235.2 | +17.5% | 0.0 | 0 |
| 16 | cpu | 5830.0 | 5093.1 | +11.2% | 199.52 | 0 |
| 16 | storage | 143.1 | 150.1 | -4.5% | 6681.31 | 941 |

## Guest distributions with recording enabled

| vCPUs | Neighbor | Metric | Windows | Samples | p50 ns | p95 ns | p99 ns | Max ns |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | idle | hold | 3 | 68455 | 0 | 7166 | 7166 | 252978 |
| 1 | idle | ipc | 3 | 3072 | 61994 | 62995 | 69994 | 316974 |
| 1 | idle | select | 3 | 6353 | 3070 | 4094 | 4094 | 13998 |
| 1 | idle | wait | 3 | 68455 | 0 | 1022 | 1022 | 9999 |
| 1 | cpu | hold | 3 | 69036 | 1022 | 7166 | 7166 | 62994 |
| 1 | cpu | ipc | 3 | 3072 | 61995 | 67994 | 82993 | 10541104 |
| 1 | cpu | select | 3 | 6548 | 3070 | 5118 | 6142 | 30997 |
| 1 | cpu | wait | 3 | 69036 | 0 | 1022 | 1022 | 11998 |
| 1 | storage | admit | 3 | 590 | 1022 | 2046 | 3070 | 4999 |
| 1 | storage | hold | 3 | 74349 | 1022 | 7166 | 9214 | 21303191 |
| 1 | storage | ipc | 3 | 3072 | 62995 | 69994 | 82993 | 16027639 |
| 1 | storage | orphan | 3 | 118 | 4718190 | 4960578 | 4960578 | 11591015 |
| 1 | storage | poll | 3 | 50976 | 32764 | 45051 | 53242 | 5470535 |
| 1 | storage | select | 3 | 6549 | 4094 | 5118 | 6142 | 13998 |
| 1 | storage | storage | 3 | 472 | 3931825 | 8387894 | 8808252 | 21290192 |
| 1 | storage | wait | 3 | 74349 | 0 | 999 | 999 | 1999 |
| 4 | idle | ap_wait | 3 | 6144 | 12283 | 30710 | 40947 | 689803 |
| 4 | idle | hold | 3 | 75088 | 4093 | 22520 | 22520 | 647815 |
| 4 | idle | ipc | 3 | 3072 | 172950 | 214939 | 235933 | 947730 |
| 4 | idle | select | 3 | 6359 | 1022 | 5117 | 6141 | 36989 |
| 4 | idle | wait | 3 | 68945 | 1022 | 24568 | 30710 | 646815 |
| 4 | cpu | ap_wait | 3 | 6144 | 16378 | 30710 | 40947 | 112967 |
| 4 | cpu | hold | 3 | 75093 | 4093 | 22520 | 24568 | 128963 |
| 4 | cpu | ipc | 3 | 3072 | 177950 | 213939 | 242931 | 346901 |
| 4 | cpu | select | 3 | 6348 | 1022 | 5117 | 6141 | 14995 |
| 4 | cpu | wait | 3 | 68949 | 1022 | 24568 | 30710 | 129962 |
| 4 | storage | admit | 3 | 4726 | 1022 | 2046 | 3070 | 7997 |
| 4 | storage | ap_wait | 3 | 6144 | 16378 | 45042 | 57326 | 6500148 |
| 4 | storage | hold | 3 | 120163 | 4093 | 24568 | 4717247 | 76006345 |
| 4 | storage | ipc | 3 | 3072 | 4583694 | 14823776 | 18443745 | 24559003 |
| 4 | storage | orphan | 3 | 946 | 5241385 | 6289663 | 7337940 | 11957593 |
| 4 | storage | poll | 3 | 408448 | 36852 | 49137 | 61421 | 58430352 |
| 4 | storage | select | 3 | 4166 | 4093 | 7164 | 10236 | 104970 |
| 4 | storage | storage | 3 | 3780 | 4717247 | 10482772 | 11531049 | 75992349 |
| 4 | storage | wait | 3 | 114018 | 1022 | 36852 | 5241385 | 76004345 |
| 16 | idle | ap_wait | 3 | 6144 | 12293 | 30734 | 36881 | 89045 |
| 16 | idle | hold | 3 | 74940 | 4097 | 22538 | 22538 | 77039 |
| 16 | idle | ipc | 3 | 3072 | 178092 | 213110 | 234120 | 280144 |
| 16 | idle | select | 3 | 6356 | 1023 | 5121 | 5121 | 23011 |
| 16 | idle | wait | 3 | 68796 | 1023 | 24587 | 30734 | 74038 |
| 16 | cpu | ap_wait | 3 | 6144 | 14342 | 30734 | 49176 | 471242 |
| 16 | cpu | hold | 3 | 75218 | 4097 | 22538 | 24587 | 428220 |
| 16 | cpu | ipc | 3 | 3072 | 177091 | 224115 | 416215 | 767395 |
| 16 | cpu | select | 3 | 6366 | 1023 | 5121 | 8195 | 58029 |
| 16 | cpu | wait | 3 | 69076 | 1023 | 24587 | 32783 | 413212 |
| 16 | storage | admit | 3 | 4697 | 2048 | 3072 | 4097 | 12006 |
| 16 | storage | ap_wait | 3 | 6144 | 20489 | 45078 | 53274 | 10588453 |
| 16 | storage | hold | 3 | 121584 | 4097 | 24587 | 5245580 | 28867869 |
| 16 | storage | ipc | 3 | 3072 | 5250705 | 16077281 | 17025769 | 29255069 |
| 16 | storage | orphan | 3 | 940 | 5770139 | 6819255 | 9442046 | 13528968 |
| 16 | storage | poll | 3 | 405872 | 40980 | 57372 | 65568 | 4373252 |
| 16 | storage | select | 3 | 4467 | 4097 | 7170 | 10244 | 37019 |
| 16 | storage | storage | 3 | 3757 | 5245580 | 10491162 | 11540279 | 28854862 |
| 16 | storage | wait | 3 | 115441 | 2048 | 36881 | 5245580 | 28868869 |
