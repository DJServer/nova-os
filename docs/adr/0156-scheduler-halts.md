# 0156 — Count completed scheduler halts

The four-vCPU tenants probe once reported one idle and no interrupts.
The BSP incremented its counter before the last queue check. Between
releasing the runtime and announcing the wait, an AP can queue work.
The BSP then skips HLT. A single idle episode can also execute several
HLTs. Keep the one-time task release separate from halt accounting.

Count a completed scheduler wait only after the instruction returns.
Only count AP interrupts and PIT ticks while the scheduler's BSP idle
flag is set. This excludes the boot console, task console waits and late
notifications delivered outside the wait. Every completed HLT requires
at least one observed interrupt. Multiple interrupts can be delivered
before IF clears again. A PIT wake is valid even with no AP wake. The
relay test still requires repeated AP wakes and checks their frequency
against PIT ticks. These counters are aggregate evidence, not a trace
of which individual interrupt resumed each halt.
