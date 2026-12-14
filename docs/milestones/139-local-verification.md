# 139 — Local verification on 14 December 2026

Candidate `233687b0b4d8b98eb91e1a11e3742f10ff9ee287` on the [original
host](139-release-acceptance.md#machines). Apple M3 Pro, 11 cores, 18 GiB,
macOS 27.2.1, QEMU 11.1.4 q35 TCG, EDK2, Rust 1.100.1. These results
cover the current local changes. Historical measurements and the audit
dispositions remain attached to their original revision.

## Findings

- [CPU weights](../adr/0139-weighted-service.md). On 16 vCPUs the fixed
  workload received 14,404,862 of 23,158,415 CPU us. With sustained demand
  weight 300 received 15,052,069 of 20,354,577 us (74.0%). After exchanging
  weights the other subtree received 14,808,910 of 19,880,324 us (74.5%).
  Exclusive CPUs saw 547 own starts and zero foreign starts. No scheduler
  change was required to reproduce the sustained split. The fixed-work
  result remains sensitive to arrival and completion times.
- [Scale](../adr/0140-task-scale.md). The dedicated 256 MiB guest reached
  1,024 acknowledged children in 64 domains plus their supervisor. Teardown
  collected 1,024 cancellations, released 2,048 grants and restored the
  11-frame baseline. The regular tenant scenario reclaimed 960 frames.
- Memory and disk quotas. The victim allocated its full 20 frames before
  hitting the limit. The filler took 280 blocks, the capped owner stopped
  at 64 blocks and four records, and the victim wrote all 64 reserved blocks.
- Storage recovery. The forced timeout saw 22,600 successful AP receives
  during the timeout and 22,727 during deletion. The recovery boot saw
  484 during service and reopened 32 orphan blocks before cleanup.

## Full scheduler periods

The dedicated [probe](../adr/0141-period-delivery.md) measures a continuous
load distinct from the checksum test. CPU times below are microseconds.

| vCPUs | Full periods | Longest period | Guaranteed | Minimum delivered |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 13 | 110024 | 70000 | 100007 |
| 4 | 14 | 104884 | 140000 | 165599 |
| 16 | 14 | 102832 | 140000 | 171966 |

On one vCPU with icount shift 2, seven full periods of protected I/O
delivered minima of 28 requests, 1,392 sectors and 14,336 bytes against
16 requests and 809 sectors reserved. Both siblings delivered at least
two requests, 96 sectors and 1,024 bytes each in both seven-period windows.
Their parent peaked at four requests and 200 sectors. The separate full
suite calibrated a guarantee of 16 requests and 811 sectors and delivered
an average of 27 and 1,351. The initial wall-clock suite failed after 72
guest exits. The [failed observations](../adr/0141-period-delivery.md)
remain relevant to host jitter and device sizing. No wall-clock disk
guarantee follows from virtual time.

## Local regression record

- `cargo xtask test` passed with 387 host tests, one opt-in timing test
  skipped, 116 expected QEMU exits including panic 35 and final ordinary
  acceptance with replies 42 and 118.
- `cargo xtask test-periods` passed all four boots. The separate
  `test-task-scale` and both `test-storage-progress` boots passed.
  These seven QEMU processes each exited 59.
- Release-mode host tests for domains, volume_v2, data_vfs and transmit
  passed 75 tests. No fresh benchmark or physical result is claimed.
- `cargo xtask check` and `cargo xtask test-manager-scale` passed. Both
  manager guests exited 59. Reopening after teardown showed 27 configuration
  bytes and zero reserved blocks, down from 4,925 and 2,240.
- `cargo xtask release` passed. Direct byte comparisons of the final local
  build with two clean git archives matched for all five files. The first
  checksum listing accidentally read the workspace before its release
  rebuild. The checksums below were taken after comparing all three builds.

[Selected serial output and host summaries](../measurements/139-local.txt)
include the probe windows and failure observations.

```text
ec81301bae13bd2d3f1fef697149fc3a598422611e315bb01469511236c64785  target/x86_64-unknown-none/release/nova-kernel
d95d826f5b71139f1fb4dae19d7c346a5f03dc0adb851f0557fa6ac451f86ec5  target/x86_64-unknown-none/release/nova-user
ae1723a28b3ccd63457663af902e3f9be2120e21076bf3f21370bdb9563c8f99  target/genesis/novaos.img
f34d12ccb5904ff32609e2e3d818ae0e488d6be5c320a685afdbd5eb62da76a5  target/genesis/novaos-0.1.0-x86_64.zip
8bceb7af32d03066b9cecbad90c14692103d560681ccad4eeb13298c6214b9f7  target/genesis/novaos-0.1.0-x86_64.zip.sha256
```

## Open gates

Keep 0.2.0 blocked. The 0.1.0 archive is the ordinary prototype. The tests
above use dedicated images. The higher object ceiling is finite. Independent
coverage review of all service queues, accounting paths and side channels,
driver isolation and DMA containment remain open. Recheck delivery with
larger cache-conflicting workloads. Physical topology, firmware, native
controller support, wall-clock service and power interruption remain
unverified. No hardware or independent sign-off is inferred.
