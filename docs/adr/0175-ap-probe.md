# 0175. Preserve the diagnostic slice across a late mailbox wake

Accepted for the AP boot probe, December 17, 2026.

The BSP publishes a single command before sending its wake IPI. The AP
checks the mailbox on every pass through its service loop. On two vCPUs
the AP can already be running the timed user slice when the wake arrives.
The test observed vector 240 instead of timer vector 241 and retained the
task, preventing subsequent probes from reclaiming their resources.

After normal interrupt acknowledgement, resume the saved context in the
same pinned address space for a wake during a mailbox user command only.
The BSP waits for the reply before issuing another command. Keep the timer
armed. Queue slices (generation zero) and runtime loans (reserved maximum
generation) retain their own wake semantics. Unexpected exceptions still
end the slice and the expected timer, register, exit and fault checks remain.

A single AP must complete all queue work locally. Check for one participant
and zero migrations. The host also requires zero steals. With two or more
APs the probe still requires distribution and stealing. The BSP is excluded.

The synthetic SRAT/SLIT test exercises whole-core exclusion and local then
remote stealing with explicit masks. It does not change runtime placement.
TCG cannot establish physical migration costs, cache or bandwidth isolation.

[Serial extracts](../measurements/175-local.txt) include the 64 CPU
retry with more RAM. The original pre-console failure remains unexplained.
