# 139 — Reference hardware and release acceptance

**Release blocked.** The [local follow-up](139-local-verification.md) supersedes the CPU, disk and scale observations below for candidate `233687b`. Physical acceptance and independent review remain outstanding.

## Historical baseline

Local evidence from 14 December 2026 applies to candidate `01320de922f64ead8838eab65d2855bc6a57bb9b`. This record does not authorize publication of NovaOS 0.2.0. The [release gates](../ROADMAP-TENANT-ISOLATION.md#novaos-020-acceptance-criteria) are cumulative. Do not transfer results across candidate changes.

## Machines

| Item | Local host and emulation | Physical release server |
| --- | --- | --- |
| Identity | Apple M3 Pro, macOS 27.2.1 build 26B131, QEMU 11.1.4 q35 TCG | No assigned server available |
| CPU and topology | 11 host cores, x86_64 guests at 1, 4 and 16 vCPUs, separate topology tests up to 256 | Unmeasured. One socket, 16–64 logical CPUs, enumerate SMT and NUMA |
| Memory | 18 GiB host, 128 MiB scale guest, 256 MiB interruption guest | Unmeasured. 64–256 GiB required |
| Firmware | EDK2 code and variable templates as in [136](136-kernel-timing.md) | UEFI model and revision unknown |
| Storage | Fresh virtual test disks. V2 manager and timeout tests use legacy Virtio-blk | No PCI inventory, controller or spare test volume provided. Native NVMe or AHCI bring-up outstanding |

The implementation has Virtio-blk and ATA paths. Neither establishes compatibility with a specific server controller. Physical testing needs an identified machine in [ADR 0098](../adr/0098-target-server-profile.md), inventory and a disposable disk designated for destructive fill, interruption and teardown tests. Record firmware settings, invariant TSC status, socket, core, SMT and NUMA maps, memory layout, PCI identifiers, controller firmware, device geometry, flush behavior and IOMMU state before testing. Keep the OS and unrelated data disks outside the test path.

## Gate matrix

| Gate | Local candidate observations | Hardware | Disposition |
| --- | --- | --- | --- |
| Domains | Recovery and lifecycle scenarios, configured workload subdomain, tenant cancellation and independent V2 inspection | Not run | Local coverage, pending hardware |
| Memory | Victim obtained all 20 reserved frames and then hit its limit. The grower reached 1,024 charged frames and teardown returned 1,025 including its domain. | Not run | Pending hardware |
| CPU | See table below. No foreign starts on the 16-vCPU exclusive set across 530 own starts. The weighted workload did not give the heavier tenant a majority on 16 vCPUs. | Not run | Open |
| Disk | Capped owner held 64 blocks and four records, filler held 280 blocks and victim wrote all 64 guaranteed blocks. Namespace checks ran across reboot. See I/O evidence below. | Not run | Open for controller and delivery evidence |
| Isolation and security | Host capability, accounting, rollback and history regressions, serial ownership, cancellation and timeout probes. No independent sign-off on every queue, side channel or accounting path. | Not run | Review and hardware pending |
| Scale | 64 tenants answered mailbox requests. Teardown cancelled 65 tasks and returned 960 frames to the 11-frame baseline. The domain scenario reports 1,021 task slots. A simultaneous 1,024-task run has not been demonstrated. | Not run | Open |
| Reference server | No physical results inferred from emulation. | Not run | Blocked |

## CPU observations

The victim numbers are CPU microseconds across its tasks divided by elapsed microseconds. The existing harness accepts an interval tolerance. It does not establish a per-period lower bound on reference hardware.

| vCPUs | Tasks | Spinners | Victim CPU us | Elapsed us | Target ms per 100 ms | Weight 300 share vs 100 |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 1 | 8 | 563951 | 669218 | 70 | 70% |
| 4 | 2 | 32 | 1140614 | 652622 | 140 | 72% |
| 16 | 2 | 64 | 1741751 | 1426430 | 140 | 41% |

The 16-vCPU result is about 122 ms per 100 ms. The weight assertion in tools/xtask/src/console/cpu.rs applies only on 1 and 4 CPUs. Repeat on a non-oversubscribed machine and investigate weighted selection, execution placement and accounting before accepting this gate. Do not use the overall suite exit status as a substitute for the rate.

## Storage observations

- The guaranteed victim rose from 0 requests and 19 sectors per period to 15 and 769 against guarantees of 10 and 525. The capped tenant peaked at 2 and 112 against caps of 2 and 131. The sibling probe reported `Sibling I/O: left 2 144, right 2 147, parent peak 4 256.` These are aggregate charges and parent maxima. Successful user bytes and minimum service in every period still require separate verification.
- The forced timeout saw 22,961 successful AP mailbox receives during the missed-completion window and 23,150 over the entire delete. The next boot saw 415 receives during the recovery create. Reopened accounting fell from 32 orphan blocks to zero. The controller remained stopped until reboot. Domain 2 was reused without late charges. Both guests exited 59.

## Audit disposition

These are implementation and local regression links. Hardware verification and independent review are separate.

| Finding | Change and evidence | Remaining work |
| --- | --- | --- |
| P0-01, P0-02 | [132 arithmetic and reservation model](132-resource-accounting.md) | Retain release and debug coverage |
| P0-03, P1-05 | [134 durable cleanup, owner and recovery checks](134-tenant-cleanup.md) | Review legacy owner records before reuse |
| P0-04, P1-01, P1-02, P1-06 | [133 atomic policy and publication tests](133-transactional-manager.md) | Repeat interruption on physical storage |
| P1-03, C3 | [137 sibling admission, delivery and incremental totals](137-storage-dispatch.md) | Measure completed application work in every period |
| P1-04, C1 | [135 logical history and serial ownership](135-isolation-regressions.md) | No physical erasure claim |
| C2 | [137 packet handoff and timeout probe](../adr/0137-storage-dispatch.md) | Synchronous manager publication, legacy gates and BSP stalls remain |
| C4, C5 | [138 manager scale and module boundaries](138-manager-scale.md) | Deferred mutation and desktop splits listed there |
| C6 | [Privileged storage boundary](../adr/0137-storage-dispatch.md) | Open. Driver isolation, DMA containment, reference controller, hardware fault recovery |

## Candidate commands and outcomes

Use the pinned Rust 1.100.1 workspace at the candidate revision. Run each workload separately. The host used the checked-in freestanding flags and Cargo.lock. The default artifact remains a 0.1.0 prototype.

| Command | Local result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting and Clippy, including probe builds |
| `cargo xtask test` | Exit 0. 385 host tests passed, one opt-in timing test skipped. 116 expected QEMU process exits, including panic 35. Ordinary boot reported `Acceptance: four tasks retired, replies 42 and 118, CPL=0 HLT=1 IF=0` |
| `cargo xtask test-storage-progress` | Exit 0. Timeout and recovery guests each exited 59 |
| `cargo xtask test-manager-scale` | Exit 0. Both guests exited 59. Reopened volumes showed 4,925 to 27 configuration bytes and 2,240 to 0 reserved blocks. All 64 tenants restarted. Survivor CPU use increased from 956,243 to 6,367,344 us before final removal. Kernel stack peak 162,832 of 262,144 bytes |
| `cargo test --locked --release -p nova-tests --test domains --test volume_v2 --test data_vfs --test transmit` | Exit 0. 75 passed. The host timing test is separate |
| `cargo xtask release` | Exit 0. Local archive built and ordinary boot checked. No release uploaded |

The performance comparisons in 137 are historical measurements of the implementation revision. The host admission timing test and the 54-window benchmark are not part of cargo xtask test.

## Reproduction comparison

Extract the candidate twice with `git archive 01320de | tar -xf - -C "$empty_directory"` into separate empty directories. Run `cargo xtask release` in each and compare each file with the workspace build using cmp. All three builds agreed byte for byte on the following files. This comparison covers the ordinary local artifacts only. No cloud CI or physical machine result is implied.

| File | SHA-256 |
| --- | --- |
| `target/x86_64-unknown-none/release/nova-kernel` | `17e7d04cc3a8310ce5668cf9a9986055195927cf17210a72139334d9ff893519` |
| `target/x86_64-unknown-none/release/nova-user` | `d95d826f5b71139f1fb4dae19d7c346a5f03dc0adb851f0557fa6ac451f86ec5` |
| `target/genesis/novaos.img` | `33baa9112905e954ae79cbecc28c736f4f0b4f01e7d2aa92dfd9d09a646fa6f6` |
| `target/genesis/novaos-0.1.0-x86_64.zip` | `d1ee9df17e302614ddef18db226cf2cd20723f65ed6f1f0331dbc486f66be3fa` |
| `target/genesis/novaos-0.1.0-x86_64.zip.sha256` | `7f23f7bd869d280bf04756a06b07ad43e55faee58258b3e6b90763af88957050` |

## Candidate measurements

The explicitly selected release test `cargo test --locked --release --test domains admission_cost -- --ignored --nocapture` passed. The [host CSV](../measurements/139-host.csv) includes all 120,000 decisions. The median p95 was 42 ns at each size, near the clock resolution. Do not infer sub-tick differences. `cargo xtask benchmark` recorded [54 windows](../measurements/139-guest.csv), 18 each at 1, 4 and 16 vCPUs. Each guest exited 59. Follow the sampling and aggregation rules in [136](136-kernel-timing.md). Quantiles below are medians of the three enabled windows with a storage neighbor.

| vCPUs | Runtime hold p99 µs | IPC p95 ms | Exchanges/s | Neighbor requests |
| --- | ---: | ---: | ---: | ---: |
| 1 | 8.167 | 0.071 | 1457.9 | 116 |
| 4 | 24.565 | 14.666 | 159.6 | 1001 |
| 16 | 24.560 | 15.174 | 170.7 | 870 |

At 16 vCPUs the corresponding 136 measurements were 5,245.580 µs for hold p99 and 16.077 ms for IPC p95. The critical section shrank while mailbox round trips still took milliseconds. These workloads do not certify server latency or fairness.
