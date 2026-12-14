# 0139 — Compare CPU weights under sustained demand

Accepted for local acceptance testing. Keep the fixed checksum workload to
measure end-to-end behavior, including sequential startup and drain. Its
shorter group can finish while its competitor still accrues CPU time.
Do not use that ratio alone to infer scheduler shares.

Run both groups continuously, warm up for 300 ms, measure subtree CPU
deltas over at least two seconds, swap weights without moving tasks and
repeat. Require the group with weight 300 to receive between two thirds
and five sixths of combined service in both directions. This symmetric
band around 75% retains the original lower threshold and detects starvation
of the smaller weight. This measures aggregate service under competition,
without changing dispatch or establishing a minimum in every period.

On the M139 emulation host, cargo xtask test-cpu-isolation exited successfully
(guest status 59 each). Forward/reverse heavier shares were 71.8/72.4%,
74.2/74.5% and 73.8/73.3% on 1/4/16 CPUs. On 16 CPUs the fixed workload
received 17,577,516 of 29,354,537 CPU us. Its variability remains relevant
for completion latency. See the M139 record for the earlier 41% observation.
