# Milestone 123 — CPU guarantees acceptance

Built on `main` at `7d5c211`. [ADR 0123](../adr/0123-cpu-guarantees.md) continues roadmap item 9:

- A task is entitled while a domain on its path below the root has guaranteed CPU time left in the period.
- Each CPU has a guaranteed band of run queues, which CPUs take and steal before the ordinary band.
- A BSP tick switches an entitled task only for another entitled task.
- The period roll moves queued tasks that are entitled again into the guaranteed band.
- `run cpu` and `cargo xtask test-cpu-isolation` run the victim scenario on 1, 4 and 16 vCPUs.

Weights are not implemented.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A victim keeps its guarantee while another tenant spins on every CPU. | The victim had a guarantee of 70 ms per 100 ms for each task, and its tasks ran in a subdomain. The adversary spun eight tasks per CPU, at most 64.<br>- **1 vCPU, one task:** 77 ms per 100 ms.<br>- **4 vCPUs, two tasks:** 148 ms per 100 ms.<br>- **16 vCPUs, two tasks:** 122 ms per 100 ms. This is inside the harness tolerance but below the 140 ms rate. See Findings. |
| Guarantees are hierarchical. | The victim's tasks ran in a subdomain without a guarantee of its own. A mutation that ignores the domains above the task's own fails the harness. |
| The adversary is busy. | The victim and the adversary together used at least half of the CPUs that run tasks. |
| Programs without domains are unchanged. | Their tasks are never entitled and wait in the ordinary band. Every other guest of `cargo xtask test` passed. |
| Limits still hold. | The ADR 0122 limited tenant used 192 to 215 ms over its runs, within its bound. |

## Reproduce

- `cargo xtask test-cpu-isolation`. Serial logs are in `target/genesis/serial-console-domains-probe.cpu-isolation-{1,4,16}.serial`.
- `cargo xtask test-domains` and `cargo xtask test-tenants`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-10, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0 on the third full run. The first two failed in other guests, and the fixes are described in Findings. All 260 host tests passed.<br>**1 vCPU:** `CPU: a victim guaranteed 70 ms per 100 ms used 573 ms of CPU time with 1 tasks in 749 ms beside 8 spinning tasks`, and the adversary used 170 ms meanwhile.<br>**4 vCPUs:** 1329 ms in 898 ms, against 32 spinners that used 1319 ms.<br>**16 vCPUs:** 1772 ms in 1451 ms, against 64 spinners that used 13 115 ms.<br>**Scale:** the 256-vCPU guest reached the prompt in 22.5 s and the 16-vCPU guest in 3.1 s. |
| `cargo xtask test-cpu-isolation` alone | Exit 0 in three runs after the last change to the scenario. The victim got 141 to 148 ms per 100 ms on 4 vCPUs and 117 to 122 ms on 16. |
| Mutations on the isolation guests | All seven were caught:<br>- **No task is entitled.** The supervisor failed.<br>- **The guarantee is not recorded.** The supervisor failed.<br>- **Entitlement ignores ancestors.** The supervisor failed.<br>- **The tick switches to any band.** The supervisor failed on 1 vCPU.<br>- **An AP takes its ordinary queue first.** The supervisor failed on 4 vCPUs.<br>- **The BSP takes its ordinary queue first.** The guest did not return to its prompt.<br>- **No promotion at the roll.** Only the moved-ahead count caught this.<br><br>The first scenario guaranteed 50 ms to one task against four spinners per CPU, and three of these mutations survived it. The scenario now guarantees 70 ms per task, runs two tasks with more than one CPU and puts them in a subdomain. The "BSP ordinary first" and "guarantee not recorded" mutations were run against that first scenario only. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **The 16-vCPU shortfall.** On 16 vCPUs the victim's rate stayed below its guarantee: 117 to 122 ms per 100 ms against 140 ms. The vCPUs outnumber the host's 11 cores, and the CPUs that ran tasks were busy only about two thirds of the time. A probable cause is that host scheduling stretches AP slices, so an entitled task waits longer than one slice. This was not verified. A hardware run or a host with 16 free cores would settle it.
- **A guarantee of half a CPU proves little.** Strict alternation with the adversary already gives one task half of a CPU. On more than one CPU, the BSP's stealing of guaranteed tasks serves one victim task without help from the APs. The scenario's numbers are therefore chosen to exceed both.
- **Promotion at the roll is invisible in the victim's time.** A victim left in the ordinary band runs late once and then stays in the guaranteed band. Only the count of tasks moved ahead shows the missing promotion.
- **The console's help may not grow.** The first full run failed the keyboard guest's scrollback check: one more line of `help` moved the earlier output out of four pages. `run cpu` now shares the `run tenants` line.
- **Polling scenarios race the entitled supervisor.** The second full run failed `test-tenants`. The supervisor saw the adversary's last mailbox and tore it down before the adversary printed its report. The adversary now creates a subdomain after its report, and the supervisor waits for it, as for the heap grower.

## Scope

- Weights for spare time are not implemented.
- Entitlement is checked when a task is queued, not when it is taken.
- All CPUs form one set.
- In probe builds one AP observes the runtime and runs no tasks, although the CPU capacity counts it.
