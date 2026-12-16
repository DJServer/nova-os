# M165 — CPU contract and local evidence

December 16, 2026. [Contract](../specifications/CPU.md) and
[serial excerpts, failures and image hashes](../measurements/165-local.txt).
Same M164 guest code and [host setup](159-160-local.md), 128 MiB guests.
The host verifier now rejects contradictory minimum and total service,
impossible longest durations and zero CPU demand. The duration consistency
check also applies to disk. No threshold or guest policy changed.

| Command after cargo xtask | Result |
| --- | --- |
| check | Passed |
| test-domains | Two exits 59. One window charged 211015 µs in 688046 µs at a 20% nominal cap. The test permits 280000 µs here. |
| test-cpu-demand | Host exit 1. Seven exits 59. Two 16-vCPU minima missed 140000 µs despite sufficient aggregate service. |
| test-delivery | Host exit 1. Thirteen exits 59 including all nine CPU cases. Two wall-clock disk cases exceeded 125000 µs. |

The host stopped failed cases before normal guest halt. No successful guest
exit is inferred for them. The sustained image matches M164 by SHA-256.
Retain the 97191 and 71053 µs minima as negative host fixtures. Replay
the 162402 and 148603 µs disk periods as delayed ticks in M166. The
summaries cannot identify the causal schedule. Collect dispatch,
publication and rollover timing before attributing the misses to the
guest or emulator. Keep both failures open through M170 and M176.

The contract and verifier are delivered. Local timing acceptance remains
blocked. No kernel or boot changes, full guest suite or hardware run here.

Host tests passed for xtask (19), domains (39) and time (4). The optional admission timing baseline was ignored.
