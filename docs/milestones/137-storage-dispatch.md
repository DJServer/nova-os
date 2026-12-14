# 137 — Storage dispatch and hierarchical guarantees

Revision `b260afa`, [ADR 0137](../adr/0137-storage-dispatch.md), [guest CSV](../measurements/137-guest.csv), [host CSV](../measurements/137-host.csv). Same M3 Pro host, firmware, toolchain, commands, warm-up, units and aggregation as [136](136-kernel-timing.md). The 54 sample windows completed with exit 59 on all three guests. Compare instrumented runs with instrumented runs. The results do not establish hardware latency.

## Isolation and performance

- The [135](135-isolation-regressions.md) one-sector model now delivers 50/50 for active siblings and 100/0 for idle borrowing in each unit. Mixed costs and the final over-budget request are compared with a direct sum over four children for 16 periods. Reconfiguration, destruction and subsequent rollover also change the reserve. Each domain stores two extra u64 sums. Admission walks the path to the root. Rollover rebuilds the sums in two bounded passes.
- Run `cargo xtask test-disk-io`. Two writers in child domains sharing one namespace overwrite different files after a warm-up phase. The guest checked mean requests and physical sector attempts per 100 ms over an 800 ms phase including setup. The serial line was `Sibling I/O: left 2 157, right 2 131, parent peak 4 256.` Each child was guaranteed 2 requests and 64 sectors. Parent caps were 4 and 256. The separate capped tenant peaked at 2 and 99, exactly its limits. Exit 59. This checks aggregate service and peak limits, not minimum successful application bytes in every period.
- The first strict-cap trial failed when a write ran out of tokens. A failed operation now returns TASK_BUSY on exhaustion. The probe retries a fixed-offset overwrite within its original deadline. The host no longer allows a sector overshoot. Tiny quotas may prevent a whole mutation from fitting.
- At 1,024 slots host admission p95 went from 8,125 to 83 ns, close to timer granularity. At 16 vCPUs with storage, lock hold p99 went from 5,245,580 to 30,707 ns. IPC p95 went from 16,077,281 to 15,728,945 ns. At four vCPUs instrumented throughput fell from 166.0 to 149.9 exchanges/s. Extra CPUs do not remove BSP serialization. The proposed 136 thresholds remain provisional.

## Remaining release evidence

The additional [fault probe](../TESTING.md#storage-interruption-and-cancellation) on four CPUs reported 22,584 successful AP mailbox receives during a 128 KiB removal, including 22,450 during the forced completion timeout. A reboot recovered the 32 outstanding blocks on the next create with 423 concurrent receives. The stopped controller refused a further mutation before reboot. Both boots exited 59. The host reopened the volume independently and checked the final tree. A throttled task was cancelled and domain 2 reused without a late charge over the next 220 ms. An initial test incorrectly expected a regranted numeric capability slot to stay invalid. Check revocation before the new grant and test the new domain separately. No isolated storage process, DMA protection or asynchronous cancellation is claimed. A BSP-only caller still waits behind another BSP device operation. Keep C2 and C6 open for release review.

## Host admission

| Slots | Samples | p50 ns | p95 ns | p99 ns | Max ns | Calls/s |
| --- | --- | --- | --- | --- | --- | --- |
| 8 | 30000 | 42 | 83 | 84 | 334 | 11280316 |
| 64 | 30000 | 42 | 42 | 42 | 167 | 13864818 |
| 256 | 30000 | 42 | 42 | 84 | 21500 | 13573125 |
| 1024 | 30000 | 42 | 83 | 84 | 41167 | 9797524 |

## Guest progress and recording cost

| vCPUs | Neighbor | Off RTT/s | On RTT/s | Paired elapsed change | Neighbor CPU ms (on) | Neighbor requests (on) |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | idle | 16861.9 | 15068.7 | +11.5% | 0.0 | 0 |
| 1 | cpu | 1448.0 | 1445.6 | +0.0% | 629.22 | 0 |
| 1 | storage | 1450.3 | 1461.6 | -0.4% | 628.53 | 115 |
| 4 | idle | 6065.4 | 5052.9 | +14.8% | 0.0 | 0 |
| 4 | cpu | 6131.9 | 5184.4 | +18.3% | 192.7 | 0 |
| 4 | storage | 141.7 | 149.9 | -7.7% | 6667.37 | 1019 |
| 16 | idle | 5845.9 | 5235.9 | +11.7% | 0.0 | 0 |
| 16 | cpu | 5976.7 | 5149.4 | +16.7% | 195.6 | 0 |
| 16 | storage | 133.4 | 150.0 | -9.6% | 6664.96 | 957 |

## Guest distributions with recording enabled

| vCPUs | Neighbor | Metric | Windows | Samples | p50 ns | p95 ns | p99 ns | Max ns |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | idle | hold | 3 | 68458 | 1022 | 7165 | 8189 | 427920 |
| 1 | idle | ipc | 3 | 3072 | 62989 | 66988 | 75986 | 496909 |
| 1 | idle | select | 3 | 6355 | 3070 | 4094 | 4094 | 38992 |
| 1 | idle | wait | 3 | 68458 | 0 | 1022 | 1022 | 37992 |
| 1 | cpu | hold | 3 | 69039 | 1022 | 7165 | 12284 | 533901 |
| 1 | cpu | ipc | 3 | 3072 | 63988 | 102981 | 253953 | 11082951 |
| 1 | cpu | select | 3 | 6549 | 4094 | 7165 | 18427 | 120977 |
| 1 | cpu | wait | 3 | 69039 | 0 | 1022 | 1022 | 24995 |
| 1 | storage | admit | 3 | 573 | 2046 | 4094 | 6998 | 6998 |
| 1 | storage | hold | 3 | 74762 | 1022 | 7165 | 10237 | 73986 |
| 1 | storage | ipc | 3 | 3072 | 64988 | 73987 | 101981 | 16139015 |
| 1 | storage | orphan | 3 | 115 | 4717718 | 5241909 | 5579968 | 5730940 |
| 1 | storage | poll | 3 | 49568 | 32760 | 45046 | 53237 | 401925 |
| 1 | storage | select | 3 | 6547 | 4094 | 5118 | 9213 | 25995 |
| 1 | storage | storage | 3 | 458 | 3931432 | 8387056 | 9204298 | 9267286 |
| 1 | storage | wait | 3 | 74762 | 0 | 1022 | 1022 | 6998 |
| 4 | idle | ap_wait | 3 | 6144 | 9182 | 32649 | 48975 | 179357 |
| 4 | idle | hold | 3 | 74017 | 5100 | 22446 | 24487 | 174374 |
| 4 | idle | ipc | 3 | 3072 | 176368 | 236154 | 329818 | 652660 |
| 4 | idle | select | 3 | 6272 | 1019 | 5100 | 6121 | 49821 |
| 4 | idle | wait | 3 | 67874 | 1019 | 24487 | 32649 | 421489 |
| 4 | cpu | ap_wait | 3 | 6144 | 16324 | 30609 | 57138 | 206260 |
| 4 | cpu | hold | 3 | 74284 | 4080 | 22446 | 24487 | 108610 |
| 4 | cpu | ipc | 3 | 3072 | 174375 | 216225 | 298928 | 561985 |
| 4 | cpu | select | 3 | 6280 | 1019 | 5100 | 6121 | 40853 |
| 4 | cpu | wait | 3 | 68140 | 1019 | 24487 | 30609 | 232167 |
| 4 | storage | admit | 3 | 5119 | 2039 | 5100 | 6121 | 66760 |
| 4 | storage | ap_wait | 3 | 6144 | 20405 | 48975 | 73463 | 231171 |
| 4 | storage | hold | 3 | 434276 | 22446 | 24487 | 36731 | 4094322 |
| 4 | storage | ipc | 3 | 3072 | 6095149 | 14742152 | 18315342 | 60339691 |
| 4 | storage | orphan | 3 | 1025 | 5224151 | 6268981 | 10448303 | 39521321 |
| 4 | storage | poll | 3 | 442384 | 36731 | 48975 | 89789 | 12603817 |
| 4 | storage | select | 3 | 4525 | 4080 | 11222 | 14283 | 263056 |
| 4 | storage | storage | 3 | 4094 | 4701735 | 9403472 | 12537964 | 54723822 |
| 4 | storage | wait | 3 | 428132 | 0 | 22446 | 36731 | 501203 |
| 16 | idle | ap_wait | 3 | 6144 | 9211 | 30707 | 36848 | 86966 |
| 16 | idle | hold | 3 | 74701 | 4093 | 22518 | 22518 | 66974 |
| 16 | idle | ipc | 3 | 3072 | 171934 | 215917 | 245906 | 307881 |
| 16 | idle | select | 3 | 6337 | 1022 | 5117 | 5117 | 27989 |
| 16 | idle | wait | 3 | 68558 | 1022 | 22518 | 32754 | 105959 |
| 16 | cpu | ap_wait | 3 | 6144 | 11258 | 32754 | 57320 | 361860 |
| 16 | cpu | hold | 3 | 74659 | 4093 | 22518 | 24565 | 165936 |
| 16 | cpu | ipc | 3 | 3072 | 171934 | 229912 | 300885 | 704729 |
| 16 | cpu | select | 3 | 6300 | 1022 | 5117 | 6140 | 93963 |
| 16 | cpu | wait | 3 | 68515 | 1022 | 24565 | 32754 | 199923 |
| 16 | storage | admit | 3 | 4796 | 2046 | 5117 | 6140 | 29988 |
| 16 | storage | ap_wait | 3 | 6144 | 20471 | 49132 | 61415 | 344867 |
| 16 | storage | hold | 3 | 422434 | 22518 | 24565 | 30707 | 805689 |
| 16 | storage | ipc | 3 | 3072 | 5092040 | 15728945 | 17476273 | 50871419 |
| 16 | storage | orphan | 3 | 959 | 5764948 | 6813120 | 10481724 | 15176158 |
| 16 | storage | poll | 3 | 414384 | 40943 | 53226 | 90076 | 40303486 |
| 16 | storage | select | 3 | 4531 | 4093 | 11258 | 14329 | 115955 |
| 16 | storage | storage | 3 | 3837 | 5240861 | 10481724 | 13626242 | 50237663 |
| 16 | storage | wait | 3 | 416291 | 0 | 22518 | 36848 | 395847 |
