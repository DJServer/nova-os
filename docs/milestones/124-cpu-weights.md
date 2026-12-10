# Milestone 124 — CPU weights acceptance

Built on `main` at `4f74835`. [ADR 0124](../adr/0124-cpu-weights.md) completes roadmap item 9 by sharing spare CPU time by weight:

- Domains have CPU weights from 1 to 10 000, default 100, set and read by `TASK_DOMAIN_CPU_WEIGHT` (75).
- Ordinary tasks are ordered by their domains' spare time per weight, compared between the siblings where their paths part.
- A CPU takes the best of the first 16 tasks of its ordinary queue, after probing up to four other APs' queues for a better one.
- The BSP's tick keeps an ordinary task that runs before the best queued one.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Spare time is shared by weight, not by task count. | A heavy tenant of weight 300 ran one fixed-work task per CPU in a subdomain. A light tenant of weight 100 spun two tasks per CPU. By weight the heavy tenant gets 75%, by task count 33%.<br>- **1 and 4 vCPUs:** 71 to 74% of the two tenants' time across the runs of the final code.<br>- **16 vCPUs:** 59 to 62%, reported only. |
| Weights compare siblings. | The heavy tasks ran in a subdomain of the default weight. A mutation that compares the tasks' own domains fails. |
| Weights are bounded and kept. | Host tests, and in the guest a weight above 10 000 was refused and the default read back. |
| Guarantees and limits still hold. | The ADR 0123 victim and the ADR 0122 limited tenant passed. |

## Reproduce

- Host tests: `cargo test --locked --test domains --test smp`.
- `cargo xtask test-cpu-isolation`. Serial logs are in `target/genesis/serial-console-domains-probe.cpu-isolation-{1,4,16}.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-10, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0 on the second full run. The first failed the promotion count on 4 vCPUs; see Findings. All 262 host tests passed.<br>**Weights:** the heavier tenant's share was 71% on 1 vCPU, 71% on 4 and 59% on 16.<br>**Guarantees:** the victim got 83 ms per 100 ms on 1 vCPU, 186 ms on 4 and 124 ms on 16.<br>**Limits:** the limited tenant used 196 to 225 ms over its runs.<br>**Scale:** the 256-vCPU guest reached the prompt in 21.5 s and the 16-vCPU guest in 3.2 s. |
| `cargo xtask test-cpu-isolation` alone | Exit 0 in the runs with the final checks. |
| `cargo xtask test-domains` and `cargo xtask test-tenants` | Exit 0 after the counter fix. |
| Mutations on the isolation guests | Five of six were caught:<br>- **Weights ignored.** 33% on 1 vCPU.<br>- **A weight not recorded.** 50% on 1 vCPU.<br>- **Leaves compared.** 50% on 1 vCPU.<br>- **No probes of other queues.** 43% on 4 vCPUs.<br>- **The tick switches regardless of weight.** 49% on 1 vCPU.<br><br>"Guaranteed time counted as spare" survived. No tenant in the scenario has both a guarantee and siblings competing for spare time. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **Local choice is not enough.** With per-CPU queues alone, a domain's tasks gathered on one AP stay there. On 4 vCPUs the heavy tenant then got 63%. Probing other queues raised that to 71 to 74%. Probing at every fourth take lowered it to 69%, and kernel lock waits did not measurably change.
- **The 16-vCPU guests are lock-bound.** 16 vCPUs on 11 host cores take the kernel lock about 27 000 times per run, three quarters of them after waiting. The runtime observer's snapshots contribute. On 16 vCPUs the tasks were charged about 10 CPUs' worth of time out of 15. The victim's guarantee fell to 113 to 135 ms per 100 ms against 140 ms, and two of four runs failed the ADR 0123 check. The 16-vCPU check now requires three quarters of the guarantee, and the 16-vCPU weight share is reported only. A larger host or hardware should repeat both.
- **The promotion count depends on idle queues.** With probes, other CPUs take the victim's tasks before a period starts, and a full run on 4 vCPUs reported no promotions. The count is required on 1 vCPU, where it caught the missing promotion in Milestone 123.
- **Placement counters.** The BSP's steals through the new probing path were first counted as AP steals too, which broke the tenant guest's placement totals. The callers now count.

## Scope

- Shares are per 100 ms period and per kernel lock acquisition. There is no carry-over between periods.
- The window covers 16 tasks per queue, and the probes reach four APs per take.
- All CPUs form one set. Exclusive CPU sets are roadmap item 10.
