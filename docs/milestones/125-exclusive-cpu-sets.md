# Milestone 125 — Exclusive CPU sets acceptance

Built on `main` at `95ce087`. [ADR 0125](../adr/0125-exclusive-cpu-sets.md) completes roadmap item 10 by dedicating whole cores to tenants:

- `TASK_DOMAIN_CPU_SET` (76) gives a child of the root a set of whole cores, every hardware thread of each, within its CPU guarantee, or releases it.
- Placement, stealing, lending and every change of a set keep the tenant's tasks on its set and every other task off it.
- Each AP counts every task that starts, or ends a slice, on a CPU that does not allow it.

## Criteria

| Criterion | Evidence |
| --- | --- |
| No other tenant's task runs on a set. | A crowd tenant spun 32 tasks on 4 vCPUs and 64 on 16, and ran on every AP before the set was given. Over three runs of the final code each, the APs then counted no start or slice end of another domain's task on the set. The owner's tasks started on it 116 to 119 times on 4 vCPUs and 607 to 713 times on 16. |
| Hyperthread siblings are kept out of other tenants. | The guests had two threads per core. The sets held APIC IDs 2 and 3 on 4 vCPUs and 2 to 9 on 16: whole cores off the BSP's. The same cores came back after a release. |
| A tenant with a set stays on it. | No task with a set started or ended a slice on a shared AP. |
| The set is backed by the guarantee. | Host tests, and in the guest a set beyond the tenant's guarantee was refused as overcommitted, a second set as a bad argument, and a core beside the BSP alone, on 1 vCPU, as busy. |
| The owner gets its cores. | Each owner task, one per core, ran 97 to 98% of the window on 4 vCPUs and 78 to 86% on 16, against a required half. |

## Reproduce

- Host tests: `cargo test --locked --test domains --test smp`.
- `cargo xtask test-cpu-isolation`. Serial logs are in `target/genesis/serial-console-domains-probe.cpu-isolation-{1,4,16}.serial`. The 4- and 16-vCPU guests run with `-smp N,sockets=1,cores=N/2,threads=2`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-10, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 267 host tests passed.<br>**Sets:** on 4 vCPUs the owner held APIC IDs 2 and 3 and used 598 ms in 609 ms with one task; on 16 vCPUs it held 2 to 9 and used 3390 ms in 989 ms with four. Kernel counts: 119 and 636 own starts, no other start or slice end.<br>**Guarantees:** the victim got 84 ms per 100 ms on 1 vCPU, 179 ms on 4 and 122 ms on 16.<br>**Weights:** the heavier tenant's share was 71% on 1 vCPU, 71% on 4 and 54% on 16.<br>**Limits:** the limited tenant used 210 to 263 ms over its runs.<br>**Scale:** the 256-vCPU guest reached the prompt in 29.4 s and the 16-vCPU guest in 3.3 s. |
| `cargo xtask test-cpu-isolation` alone | Exit 0 in two runs with the final checks. |
| Mutations on the isolation guests | Seven of eight were caught:<br>- **Placement ignores sets.** 114 foreign starts on 4 vCPUs.<br>- **Steals ignore sets.** 1260 foreign starts and 175 escapes on 16 vCPUs.<br>- **Lending from the BSP's queue ignores sets.** 125 foreign starts on 4 vCPUs.<br>- **Queued tasks not moved at a change.** 30 foreign starts on 4 vCPUs.<br>- **Lent tasks not called back before a change.** 2 foreign slice ends on 4 vCPUs. This one survived the first version of the check, which counted only starts. The slice-end count was added for it.<br>- **Threads ignored.** The set held one CPU, and the guest stopped.<br>- **A release that keeps the owners.** The second grant failed.<br><br>"A refused AP ends the lending round" survived. It only delays the crowd's tasks on shared APs and does not breach a set. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **A start check misses running tasks.** An AP that counts only the tasks it starts cannot see a task that started before its CPU was dedicated and ran on afterwards. The kernel now calls lent tasks back before it changes an owner, and the APs count slice ends too.
- **The lending round.** An idle AP with nothing to run ended the round. With sets that is wrong, because an AP of a set may have nothing while a shared AP has work. The round now continues while sets exist.
- **The observer.** In probe builds one AP observes the runtime. It is excluded from sets, and on 4 vCPUs the shared tasks then run on the BSP alone while the set exists.
- **Weights with SMT topology.** With two threads per core, the 16-vCPU weight share, which is only reported, was 54 to 58% against 59 to 62% before. The 1- and 4-vCPU shares are unchanged.

## Scope

- Sets belong to children of the root and hold whole cores, never the BSP's.
- Calls that APs return to the BSP, interrupts and the kernel lock stay shared.
- QEMU TCG threads share no real core. Item 16's reference server must repeat the scenario on SMT hardware.
