# M176 local gate replay, December 17, 2026

**Blocked.** Source 778445f, Apple M3 Pro arm64 macOS, QEMU 11.1.4
x86_64 TCG. [Probe manifests and serial extracts](../measurements/176-local.txt).
The different instrumented images exercise one source revision. They
cannot certify a single release image. The additional host diagnostic
reports window edges and has no effect on acceptance thresholds.

- `cargo xtask check` and `cargo xtask test` succeeded. 418 host tests
  passed, one admission benchmark ignored. 118 QEMU exits including
  panic status 35. Final acceptance reported four retired tasks, replies
  42 and 118, CPL=0 HLT=1 IF=0.
- [Inventory](../adr/0175-ap-probe.md) passed on 2/3/6/8/12/16/24/32/64/256.
  Boot success does not imply sustained service.
- `test-cpu-demand` failed one of nine runs. On 16 CPUs round two
  delivered at least 144856 us across 13 complete periods. The first
  159302772 ns were outside those periods, exceeding the 125 ms bound.
- `test-delivery` passed 14/15. Round three wall-clock disk recorded a
  130282 us period. Retain the 125000 us ceiling and inspect time spent
  between budget rollovers during synchronous I/O.
- `test-cpu-topologies` passed 8 and 12 CPUs. At 24 and 32 CPUs the
  longest periods were 176187 and 128816 us. Minimum combined service
  was 0 and 16045 us respectively against 140000 us. Both reached
  sampling. Trace runnable time, lock waits and timer delay together
  before assigning a cause. Emulation alone cannot explain the misses.
- `test-wakes` passed five boots. The first missed the broader mixed
  diagnostic (55 AP, 112 PIT, including 96 PIT without any loan).
  Retain both counters when comparing the outstanding-loan criterion.

- `test-task-scale` passed on 1, 4 and 16 CPUs. Each guest cancelled
  1280 workers, restored its frame baseline and exited with status 59.
  This test uses a dedicated image and does not establish unlimited growth.

## Outstanding acceptance work

Repeat the [original gates](../ROADMAP-TENANT-ISOLATION.md#novaos-020-acceptance-criteria)
after the CPU and disk timing failures are fixed. Reconcile domain and
memory teardown under concurrent exhaustion, remove remaining fixed
capacity bounds and verify 64-tenant churn. Repeat driver containment,
service restart and disk recovery with counters on the candidate.
Independent isolation review, physical inventory and SMT/NUMA costs,
matched Linux comparison and a 24-hour reference soak remain open.
