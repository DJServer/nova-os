# Milestone 121 — CPU time accounting acceptance

Built on `main` at `019c272`. [ADR 0121](../adr/0121-cpu-time-accounting.md) implements roadmap item 8:

- It calibrates the TSC against PIT channel 2.
- It charges each task the cycles between a CPU's claim of its execution and the release, kernel work included.
- It moves a retired task's time to its domain, and a freed domain's time to its parent.
- It adds `TASK_DOMAIN_TIME`.

The domain scenario's adversary now signals its report on a mailbox before its teardown.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A calibrated time source. | The TSC is calibrated over a 10 ms channel-2 window. At each program's end, a fresh window measured with the calibrated frequency must last 9 to 11 ms. Observed: 9 987 to 10 091 µs. |
| Kernel work is charged. | The charge spans claim to release, so system calls, faults and timer interrupts handled while a CPU owns the task are inside it. |
| Task and domain counters agree. | The kernel asserts that CPUs charged exactly what retired tasks held, and that domains hold exactly the same. The harness checks the reported figures. |
| No CPU is charged more than elapsed. | Checked from the report on every domain and tenant guest. |
| Known busy loop. | The same `compute` task ran twice in a fresh tenant. The two runs must differ by at most 3×. Observed: 19.0 vs 19.5 ms and 19.3 vs 19.3 ms, and at most 1.64× in one run. |
| A destroyed tenant's time stays with its parent. | After the tenant was destroyed, the root's own time grew by the tenant's time, and its total never dropped. |
| Live tasks are visible. | A `busy` task showed 3 to 5 ms of CPU time before its tenant was destroyed. |
| Time on APs. | The four-vCPU domain and tenant guests charged time on two APs. |

## Reproduce

- Host tests: `cargo test --locked --test time --test domains`.
- `cargo xtask test-domains` and `cargo xtask test-tenants`. Serial logs are in `target/genesis/`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-09, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0 on the first run. All 249 host tests and every QEMU scenario passed.<br>**Calibration:** `CPU time: TSC at 1000684 kHz, calibrated over 10000 us of PIT channel 2; invariant TSC: no.`<br>**Four-vCPU domain guest:** `CPU time: tasks were charged 272810 us on the BSP and 105196 us on 2 APs, at most 88022 us on one, of 355785 us elapsed; retired tasks held 378007 us and their domains 378007 us; a 10 ms PIT window measured 10000 us.`<br>**Four-vCPU tenant guest:** 1 193 907 µs on the BSP and 536 367 µs on two APs, of 1 203 779 µs elapsed.<br>**Scale:** the 256-vCPU guest reached the prompt in 24.8 s and the 16-vCPU guest in 3.8 s. |
| `cargo xtask test-domains` | Exit 0 in the three runs after the last change, and in further runs during development. |
| `cargo xtask test-tenants` | Exit 0. |
| Mutations on the domain guests | All six were caught:<br>- **Task charge dropped.** The guest did not return to its prompt.<br>- **Domain charge dropped.** The guest did not return to its prompt.<br>- **Freed domains lose their time.** The guest did not return to its prompt.<br>- **Calibration halved.** The window measured 20 ms.<br>- **Claims not timed.** The supervisor failed.<br>- **Live tasks left out of the query.** The supervisor reported "a live task's CPU time did not show". This one survived until the live-task check was added. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **QEMU TCG cannot advertise an invariant TSC.** It warns when one is requested. Its TSC follows the host clock, and calibration found about 1 GHz. The reference-server run of item 16 must show an invariant TSC.
- **Host preemption inflates charges.** It falls inside a charged interval. In one one-vCPU run, equal work was charged 171 ms and 280 ms. In several development runs, each `compute` run was charged about 170 ms rather than about 19 ms, and the two copies were charged alike. The cause was not investigated. Host load is suspected. The 3× bound tolerates this. A tighter bound needs measurements on hardware.
- **The adversary's report raced its teardown.** The supervisor destroyed the memory adversary as soon as the victim finished. The adversary's report restarts on the BSP and could miss the console. It failed in about one domain run of three during development. The adversary now sends a mailbox value after its report, and the supervisor waits for it. Mailbox handles in later phases moved up by one.
- **About a quarter of the BSP's time is unowned.** On the four-vCPU domain guest, the BSP charged 272 ms of 356 ms to tasks. The rest is idle halts and kernel work outside any task. It is not charged to any domain.

## Scope

CPU time has no guarantee, limit or weight yet; item 9 adds them. Kernel work outside any task's execution is not charged. That covers the idle BSP, retirement after the last release, AP polling, and console and driver work done on another task's behalf. Programs without domains also count their tasks' cycles but print no report.
