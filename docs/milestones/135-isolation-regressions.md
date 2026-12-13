# Milestone 135 — Isolation regressions and privacy

Implementation `7a426aa` follows [ADR 0135](../adr/0135-isolation-regressions.md). The [audit](../audits/2026-12-12-tenant-isolation.md) identified a stale history tail, non-owner COM1 release and a gap between admission and sibling guarantees.

## Sibling baseline for 137

The host uses the production domain tree and a deterministic, single-sector service model. The parent has a guarantee and limit of 100. A and B each have a guarantee of 50 and limit of 100. Test requests and sectors separately. The active case first serves B once, then A attempts 100 calls, then B attempts its remaining 49. In the idle case B makes no calls for the full activity window. The values are simulated period units, with no device timing claim.

| Configured unit | B active | Admission for A after 50 | A delivered | B delivered | Target |
| --- | --- | --- | ---: | ---: | --- |
| Requests | yes | Entitled | 99 | 1 | 50 / 50 |
| Sectors | yes | Entitled | 99 | 1 | 50 / 50 |
| Requests | no | Entitled | 100 | 0 | 100 / 0 |
| Sectors | no | Entitled | 100 | 0 | 100 / 0 |

P1-03 remains open. The regression records today's behavior so that a change to dispatch must update the evidence. Milestone 137 needs an active-sibling check at every level and tests of actual device delivery.

## Privacy, ownership and recovery

- New history writes cover the full logical record in one transaction. The test reopens after shortening and clearing, reads raw file contents and checks every byte after the new payload. A failed write leaves the previous committed line. This does not erase earlier generations or physical sectors.
- The Terminal child in the desktop test image checks denial of direct file open, dedicated load and dedicated save before proceeding with the existing output tests. The dedicated Terminal still has to recall its last command after closing and reopening.
- Only the HAL guard releases COM1. A blocked owner stays locked through four forced timeout budgets. Four host threads each complete 128 intact messages of 16 fragments. A panic diagnostic is capped at 512 bytes and can be lost when another writer holds the port.
- Release CI runs the complete domains, v2 volume, data VFS and transmit targets. Existing capability tests check out-of-range slot values, missing rights, destroyed generations, explicit removal and reuse of a full 256-slot table. The manager regression checks live quotas and reopened volume records. Further module boundaries and scale work remain in 138.

## Local verification

On Apple M3 Pro with QEMU TCG, `cargo xtask check` passed. All 382 host tests passed and the four release targets passed 74 tests. The panic probe printed `Genesis panic probe` and exited 35. The desktop probe reported `Desktop Terminal: a reopened Terminal recalled the last command of the closed one.` and the guest exited 59.

The full test command stopped after 49 expected guest exits. At 16 vCPUs the victim received 2,998,120 us in 5,222,231 us. A separate CPU isolation run also failed with 2,433,175 us in 3,317,230 us. Both printed `Domains: FAILED: the victim did not get its CPU guarantee` and the host command returned 1. Other work was running on the 11-core host in both cases. The cause is unconfirmed. Keep the original thresholds and repeat in isolation. This revision alone has no full-suite pass.

An isolated repeat on the same 135 sources passed on 1, 4 and 16 vCPUs, each with exit 59. At 16 vCPUs the two tasks used 1,728,048 us in 1,589,819 us beside 64 spinners. The combined 136 tree passed the complete suite. Avoid overlapping TCG timing tests and builds. Investigate variability on the reference machine before release.
