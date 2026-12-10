# Milestone 130 — Disk I/O guarantees and limits acceptance

Built on `main` at `b44e749` and rebased onto `e240d27`, which changed only the desktop. After the rebase, `cargo xtask check`, `test-desktop`, `test-disk-io` and the keyboard, display, pointer and surface host tests passed again. [ADR 0130](../adr/0130-disk-io.md) completes roadmap item 14:

- Each domain's device requests and sectors are counted per 100 ms period.
- Tenants' storage calls are admitted against their limits and against other active tenants' unused guarantees, within a capacity that the operator states.
- A call that is not admitted waits, throttled, for the next period.
- `TASK_DOMAIN_IO` sets the capacity and the quotas, and `TASK_DOMAIN_IO_USAGE` reads the use.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A tenant that saturates the device starves a victim without settings. | The adversary's four writers, with 70% of the one CPU guaranteed, left the victim 0 or 1 request per period in each run. |
| The victim reaches its guarantee while the adversary saturates the device. | In five runs of the final scenario, the capacity was stated as 18 to 20 requests per period, and the victim was guaranteed 9 or 10. The victim then made 10 to 19 requests and 475 to 913 sectors per period, each at least its guarantee in both units. The victim had no CPU setting. |
| A limit is never passed in a period. | The capped tenant's busiest period was 2 requests and 112 sectors, under limits of 2 requests and 115 to 124 sectors, in every run. |
| Settings follow the tree. | The supervisor refused 5 settings: a limit on the root; a guarantee before any capacity; an unknown unit; a guarantee above its limit; and a guarantee beyond the capacity. The host test covers the parent's guarantee and limit, the capacity's floor, and the return of a destroyed domain's guarantee. |
| An idle tenant holds nothing back. | The host test lets the adversary pass the victim's share while the victim is idle. A guarantee is held for 10 periods after the victim's last request, and released after that. |

## Reproduce

- Host test: `cargo test --locked --test domains disk_io`.
- `cargo xtask test-disk-io`. The serial log is in `target/genesis/serial-console-domains-probe.disk-io.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-10, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guest used x86_64 UEFI on Q35 with TCG, one CPU and 128 MiB, and a 4 MiB version-2 volume over Virtio-blk. Each writer overwrote 512 bytes at the start of its file. One such write moved about 49 sectors.

Five runs of `cargo xtask test-disk-io`, each pair in requests and sectors per period:

| Run | Capacity | Without settings | Guarantee | With the guarantee | Adversary | Capped peak (limit) |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 18, 930 | 0, 19 | 9, 465 | 19, 913 | 10, 466 | 2, 112 (2, 116) |
| 2 | 18, 925 | 0, 37 | 9, 462 | 10, 475 | 9, 430 | 2, 112 (2, 115) |
| 3 | 20, 993 | 1, 67 | 10, 496 | 17, 817 | 11, 508 | 2, 112 (2, 124) |
| 4 | 18, 934 | 0, 19 | 9, 467 | 18, 871 | 9, 436 | 2, 112 (2, 116) |
| 5 | 19, 948 | 0, 19 | 9, 474 | 17, 829 | 11, 532 | 2, 112 (2, 118) |

These rates are TCG measurements of a synchronous, polled device on one emulated CPU. They do not describe a device's speed. In run 2, the victim and the adversary together reached 19 requests per period, so the victim's 10 was the capacity less what the adversary was allowed.

| Check | Result |
| --- | --- |
| `cargo test --locked --test domains` | 31 tests passed. |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0: 299 host tests in 36 suites, and every guest. Its `test-disk-io` run, a sixth, stated 20 requests and 975 sectors, guaranteed 10 and 487, and the victim made 12 and 571 against 0 and 31 without settings. |
| `cargo xtask image` | Exit 0. |

Mutations, each run against the `domains` host test unless named:

| Mutation | Result |
| --- | --- |
| No limit check. | Caught by `test-disk-io`: the capped tenant peaked at 25 requests. |
| No reservation for others' guarantees. | Caught by the host test and by `test-disk-io`: the victim made 0 requests per period against a guarantee of 9. |
| A request is charged only to its own domain. | Caught. |
| An idle tenant holds its guarantee. | Caught, after the host test let the adversary pass the victim's share while the victim was idle. |
| A guarantee is held for one period only. | Caught. |
| No entitlement. | Caught. |
| A destroyed domain's guarantee stays carved. | Caught. |
| No sibling admission. | Caught. |
| No period roll for disk I/O. | Caught by `test-disk-io`: the guest never finished. |
| A waiting call is not rewound. | Caught by `test-disk-io`. |
| No call is charged. | Caught by `test-disk-io`: no call waited. |

## Findings

- **The supervisor's stack.** The first full run failed `test-tenants`. The domain supervisor faulted just below its stack page, because the new scenario was inlined into `main`, whose frame every role shares. The scenario's functions are now kept out of `main`.
- **A one-period activity window.** A first version held a guarantee only for a tenant that reached the device in this period or the previous one. In one run the victim got no CPU time for a whole period. It lost its reservation, and the adversary kept the device: the victim made 2 requests in 800 ms. The window is now 10 periods, and the host test covers it.
- **Measurement windows.** Rates over each writer's own time, or over the supervisor's phase, varied with the writers' start times. All writers of a phase now wait for one start time and stop at one end time.
- **The coupling with CPU time.** Device time is the caller's CPU time on the BSP. A CPU guarantee alone let the adversary take the device. The victim's I/O guarantee, without any CPU setting, then took it back.

## Scope

- Per-domain request queues and storage services between tenants and the device come with asynchronous drivers. The deviation is recorded in ADR 0130.
- The capacity is stated by the operator. Measurements on real devices are item 16.
- Settings are made again at each boot until item 15.
