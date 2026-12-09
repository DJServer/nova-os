# Milestone 122 — CPU limits acceptance

Built on `main` at `184a80d`. [ADR 0122](../adr/0122-cpu-limits.md) is the first step of roadmap item 9:

- It adds CPU guarantees and limits per 100 ms period, with admission against the CPUs' capacity less a system reserve.
- It keeps per-domain period counters up the tree, charged at releases and at the BSP's ticks.
- It throttles a subtree at its limit until the next period.
- It adds `TASK_DOMAIN_CPU`, `TASK_DOMAIN_CPU_QUOTAS` and `TASK_CLOCK`.

Guarantees are admitted but not yet served first, and weights are not implemented.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Admission | The host test covers guarantees above limits, limits above the parent's, guarantees past the capacity less the system reserve, parents below their children's guarantees or limits, inheritance and return on destroy. In the guests, a guarantee above its limit and a guarantee of the whole capacity were refused. |
| A limited tenant stays under its limit on an idle machine. | Two fixed-work `burn` tasks ran in a subdomain of a tenant limited to 20 ms per 100 ms, while the supervisor waited. The tenant used 20 to 29 ms in each period its run touched, on one and four vCPUs. The harness bound is the limit plus a tick or slice per task: 40 ms. |
| Limits are hierarchical. | The tasks ran in a subdomain, and the limit was set on its parent. |
| Throttled tasks return. | The burn tasks finished after several periods. Each run needed at least three periods' limits: 190 to 218 ms of CPU time. |
| Accounting holds. | The CPU time report of ADR 0121 still passed. |

## Reproduce

- Host tests: `cargo test --locked --test domains`.
- `cargo xtask test-domains`. Serial logs are in `target/genesis/`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-09, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0 on the first run. All 250 host tests and every QEMU scenario passed.<br>**One-vCPU domain guest:** `Domains: a tenant limited to 20 ms per 100 ms used 211107 us of CPU time in 706995 us.` and `CPU limits: 28 periods of 100 ms rolled and tasks were throttled 13 times.`<br>**Four-vCPU domain guest:** 190 698 µs in 852 749 µs, with 16 throttles.<br>**Scale:** the 256-vCPU guest reached the prompt in 22.3 s and the 16-vCPU guest in 3.1 s. |
| `cargo xtask test-domains` | Exit 0 in the runs after the last change. Across them the limited tenant used 19.9 to 28.8 ms per touched period. |
| `cargo xtask test-tenants` | Exit 0 before the tick charge, and inside the full test after it. |
| Mutations on the domain guests | Six of eight were caught:<br>- **Throttling never applies.** The supervisor failed.<br>- **Counters never cleared.** The guest did not return to its prompt.<br>- **Throttled tasks never re-queued.** The guest did not return to its prompt.<br>- **The tick ignores limits.** The supervisor failed.<br>- **Charges reach only the task's own domain.** The supervisor failed.<br>- **The idle BSP ends waits while tasks are throttled.** The guest did not return to its prompt.<br><br>Two survived. Both only tighten the overrun, and the tolerance does not separate them:<br>- **No charge of the running task at the tick.**<br>- **No check of a task taken off a queue.** |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **The tick must charge the running task.** Charging only at release let the next task run one more tick. The tenant then used up to about 40 ms per period against its 20 ms limit, right at the harness bound. With the tick charge it used 20 to 29 ms.
- **The first limit scenario was too weak.** It spun two busy tasks while the supervisor yielded in a loop. The supervisor was always runnable, so three mutations survived, including "the tick ignores limits". The scenario now has the supervisor wait for fixed-work tasks, which is what "on an idle machine" asks.
- **The overrun is structural.** A domain can run past its limit by up to one BSP tick or AP slice for each running task in each period, and periods start at the tick that notices their end. A one-shot timer at the limit would remove this.
- **TCG timing.** Ticks are host-scheduled, so the measured overrun on hardware may differ. No hardware run was made.

## Scope

- Guarantees are admitted but not enforced, and there are no weights.
- All CPUs form one set.
- The idle BSP waits for a period roll on its PIT ticks.
- The 16-vCPU victim scenario of item 9 belongs to the next milestone.
