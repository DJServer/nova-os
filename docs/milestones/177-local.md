# M177 — CPU-local dispatch

Open. [ADR 0177](../adr/0177-local-dispatch.md) describes the clock
lifetime and placement scope. Local commands use NOVA_LOCAL_SMP=1.

The first full test stopped at tenants-smp (four vCPUs). The guest
exited 59 but the host rejected 124 own removals, 11 steals and one BSP
removal against 135 placements. Inspection found that steal_local
incremented the shared steal counter without a matching shared enqueue.
The old trace cannot distinguish the sources retrospectively. The
regression fixture models one local steal, rejects an extra shared
removal and rejects local steals exceeding local publications.

After separating the counters, xtask check and test passed (427 host
tests passed, one ignored, 120 QEMU exit records, panic exit 35, final
four tasks retired with replies 42 and 118, CPL=0 HLT=1 IF=0).
The dedicated tenants test also passed. One four-CPU run recorded
135 shared placements, 124 own removals, nine shared steals and two
BSP removals. It reported 133 local publications and no local steal.
The profile-lock, test-cpu-demand and test-wakes commands passed.
These results do not establish lock elimination or a speedup.

## BSP-owned switching

Local QEMU x86_64 TCG, 128 MiB scheduler probe with icount shift 5,
1 and 4 vCPUs. The probe reported 0/0 and 3/3 parked APs. Both runs
alternated client and service 17 times (exit 51), checking different
roots, saved user instruction pointers and unchanged BSP runtime
attempts. The console init test exercised explicit yield to child 2.
The private slot retains an extra RuntimeSlot in static kernel storage.

With NOVA_LOCAL_SMP=1, xtask check and test passed, 427 host tests
passed, one ignored, 121 QEMU exit records. Five wake, nine CPU demand
and four profile guests completed with exit 59. The unobserved eight
CPU tenant profile still recorded 8,926 waits in 44,173 runtime tickets.
There is no claim of an improvement for that shared configuration.
