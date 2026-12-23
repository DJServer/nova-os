# M177 — CPU-local dispatch

**Resumed after D16–D18.** See the [review gate](../ROADMAP-RESOURCES.md#architecture-review-before-m177).
Historical progress below does not close this milestone.

[ADR 0177](../adr/0177-local-dispatch.md) describes the clock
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

## Blocking handoff and late interrupt observation

[Profile extracts](../measurements/177-bsp.txt) cover BSP-only ownership
(bsp2), activation in the blocking transaction (commit177) and bounded
IRQ recovery (irq177). The second revision failed the aggregate wake
check on domains-smp, 147 halts against 146 gates. A subsequent HAL
experiment with PAUSE before CLI failed domains-wake-1 at 134 against
132 and was removed. The final profile had 214 initially unconfirmed
returns across four boots, with a gate observed during polling in 206.
Eight remain unexplained. Do not infer exact causation from timing.
The mixed AP/PIT wake ratio missed in all five wake runs. The required
ratio excluding quota-only waits passed. The BSP can still spend time
polling and still reacquires shared scheduling state after waking.

Final local check and test passed (427 host tests passed, one ignored,
121 QEMU exits, final replies 42 and 118). The five wake, two domains,
four profile, two storage progress and nine CPU demand boots exited 59.

## Intermediate quota ticks

Five four-CPU domain runs recorded 64/72, 63/71, 73/82, 78/87 and
73/82 local decisions per quota-only PIT ticks. All 351 decisions
checked the BSP runtime attempt count. The mixed wake ratio still missed.
The separate 1,280-worker profiles exercised zero quota skips. Do not
attribute changes in their ticket counts to this path.

Check, full test (427 passed, one ignored, 121 QEMU exits), storage
progress and profile-lock passed. The first CPU demand matrix failed
demand-3-1 with 148,757 us against the 125,000 us period bound. It
reported 81,180 us minimum versus 70,000 us required, no throttles and
no AP dispatch wait. The nine-case rerun passed without code or threshold
changes. The cause remains unresolved. Retain the failed sample with
the [measurements](../measurements/177-bsp.txt).

## Cancellation and the idle publication boundary

The first cancellation build (cancel177) passed domain, tenant and
profile tests. A host migration test failed to acquire the v1.img lock
and passed in isolation and on repeat without changes. The repeat
stopped on domains-smp, 137 halts against 136 gates. Keep both failures
on record. The host file lock cause is unknown.

The subsequent build (armed177) published idle before releasing the
guard. Check, test, wakes, domains, profile-lock, CPU demand and storage
progress passed. Five wake guests recorded 365 local quota ticks in 410.
The four profile guests reported 211 initially unconfirmed halts, 199
with a gate during recovery. The remaining 12 are unresolved. The
unobserved eight-CPU profile had 7,846 waits in 35,441 tickets.
The cancellation stress test exercises recall and teardown but does
not deterministically force every ordering of AP exit and cancellation.
Shared task scheduling, frame windows and resource teardown remain
serialized. M177 stays open.

## Mixed supervisor and worker dispatch

A shared BSP selection can now publish two contexts during AP loans.
The first implementation stalled after cancellation of task 2 on four
CPUs. The guest was terminated. Withdrawal now exchanges address spaces
in place rather than moving the pair to the AP stack. The original cause
was not established. Initial profile runs with a strict ordinary-domain
filter had zero admissions even though guests exited successfully.
SYSTEM is permanently reserved. The revised path allows voluntary yield
and respects its remaining entitlement on preemption.

The test isolates dispatch with two buffer owners before the larger
scale workload. It does not demonstrate that the same switches happen
at peak occupancy. The first full matrix had 149 and 213 unobserved
local switches on four and eight CPUs respectively. Of 176 initially
unconfirmed halts, 169 had a late interrupt. The remaining seven are
unexplained. Whole-profile ticket counts now include additional work.

M177 remains open. Shared admission, placement, withdrawal by unrelated
readers, ordinary queue refill, caps and policy transitions still take
tickets. The two-turn bound is a migration safeguard. The next change
must distinguish readers of unrelated slots from actual recall and
prove accounting and cancellation during longer ownership intervals.

## Observer snapshots

The observer now validates the detached pair without withdrawing it.
The four- and eight-CPU observed guests validated 2,603 and 4,266
snapshots respectively. Unobserved guests recorded zero. Five initially
unconfirmed halts had no matching late interrupt across the matrix.
See docs/measurements/177-mixed.txt. These are coverage results only.
On the preceding candidate all five wake runs missed the diagnostic
mixed ratio despite passing the required non-quota gate. No wake
threshold changed. Mutating entrants still withdraw the pair and
observers still take a ticket to stabilize shared records.

## AR3 decision

[AR1](../architecture/HANDOFF.md), [AR2](../architecture/INTERLEAVINGS.md)
and [AR3](../measurements/ar3/README.md) supply the development review
evidence. Keep M177 paused for this review. On resumption first separate
the accounting boundary from execution pin transfer (D16), then trace
two-CPU demand with and without a spare AP (D17–D18). Require the same
period and conservation gates before lengthening local ownership.
The original stall, unmatched wakes and physical gates remain open.

## D16 charge repair

With the [shared boundary](../adr/0177-charge-boundary.md), all twelve
[AR3 scale, benchmark and profile runs](../measurements/177-d16.txt)
reconciled and stayed within elapsed bounds. Check and test passed
including 121 QEMU exits. The host parser also rejects a balanced
overcharge. This closes the reproduced overlap locally. Repeat the
bounds during demand testing and hardware qualification.

## Resume after D16 through D18

The D17 admission boundary test and three isolation guests passed.
The first D18 run met the two-CPU period requirement but the host
expected the normal command echo for the unobserved control. Require
the precise selected banner and count both serving CPUs in that arm.
The [repeat](../measurements/177-d18.txt) passed all twelve boots.
The original observer configuration is not a two-worker service test.

Resume M177 with the accounting repair and observer reservation in
place. Preserve the global fallback until quiescence is demonstrated.

On the D18 candidate, local xtask check and test exited 0, including
121 QEMU exits. Final acceptance retired four tasks with replies 42
and 118, CPL=0 HLT=1 IF=0.

## Open-period settlement and bounded turns

[Matched profile settings](../measurements/177-quantum.txt) on four
and eight CPUs exercised AP settlement while the BSP pair remained
detached. All four guests exited 59. Local turns require no runtime
attempt from trap entry. At eight CPUs without the observer, 519 of
1,445 switches occurred after turn two. Settlement retained the pair
427 times. These are counts from a time-bounded phase, not throughput
or a comparison of equal operation counts. The profile still records
13,262 inactive decisions, one withdrawal, 451 expirations and two
priority fallbacks. An inactive decision can also be a no-work return.
Do not interpret the decision count as runtime tickets.

All twelve demand boots passed. All five wake boots passed the required
gate and missed the separate mixed AP/PIT target. The restart model
exercises the BSP queue publication that was previously impossible
during detached ownership. Shared admission, other runtime writers,
competing queues and period renewal remain open under D01.

Local xtask test exited 0 with 439 host tests passed, one ignored
and 121 QEMU exits. Final acceptance retired four tasks, replies
42 and 118, CPL=0 HLT=1 IF=0. Repeated check and profile-lock with
the settlement coverage gate both exited 0.

## Retained timer decisions and actual attempts

[Two profile runs](../measurements/177-paths.txt) now separate the
number of decisions from the number of lock attempts including retries.
In the repeat on eight CPUs without observation, 870 of 15,889 yields
and 139 of 1,292 PIT decisions took the shared path, with 870 and 278
attempts respectively. Two priority decisions kept the current owner.
These are whole-program counts including no-work decisions and syscall
restarts. They do not establish a speedup or zero competitive attempts.
D01 remains open. The BSP must still readmit a worker after withdrawal
and global selection still owns migration and competing queue bands.

Local check, profile-lock, test-cpu-demand and test exited 0.
Four profile boots and twelve demand boots exited 59. The full suite
had 440 host tests passed, one ignored and 121 QEMU exits, including
panic exit 35 and final retirement of four tasks with replies 42 and
118, CPL=0 HLT=1 IF=0.

## Repeated AP restarts

A worker reading TASK_CLOCK must currently restart that call on the
BSP. Reoffering it after every admission can trigger a return to the
same pair. The [bounded placement policy](../adr/0177-local-dispatch.md#placement-after-consecutive-ap-restarts)
uses actual consecutive restart outcomes regardless of syscall.
The host test enumerates 256 eight-return histories, checks one-shot
consumption and discards an unused preference on a normal return.

The [measurements](../measurements/177-restarts.txt) include all four
profile arms, whole-program p95 and p99 histograms, lock attempts,
retries, the fixed 64-reply batch and two seconds of mixed work. In
the final eight-CPU unobserved run, shared yields fell from 870 to
499 against cfc3699. Expiry decisions fell from 411 to 221. Local
yield counts also varied, so these counts cannot establish a speedup.
The 64 replies took 192 ms versus 173 ms on eight CPUs and 177 ms
versus 209 ms on four. With the observer on eight CPUs, p99 wait
rose from 2.10 to 2.62 ms. The fixed batch runs separately from the
mixed phase and cannot isolate the policy's effect. More matched
trials and hardware measurements are needed before a performance claim.

All twelve demand and five wake boots exited 59. Mixed AP/PIT wake
ratio missed in every wake boot. D01 remains open for competing
shared queues and migration, including readmission after expiry.

The first full suite stopped after 48 exits at tenants-smp. Guest
exit 59, host exit 1. Charges reconciled but the 10 ms PIT check
measured 11,206 us outside 9,000–11,000 us. No BSP pair was admitted
in that guest. The PIT measurement includes time until the BSP
observes terminal count by polling port B. The trace cannot assign
the excess to polling, the host or calibration. Three unchanged
test-tenants reruns passed with 10,004, 10,004 and 9,999 us on four
CPUs. Retain the failure and the original gate.

Local xtask check and the unchanged full retry exited 0. The retry
passed 441 host tests with one ignored and 121 QEMU exits, including
tenants-smp at 9,999 us and panic exit 35. Final acceptance retired
four tasks with replies 42 and 118 at CPL=0 HLT=1 IF=0.

## Direct restart delivery

The [AP restart handoff](../adr/0177-local-dispatch.md#deliver-an-ap-restart-directly-to-the-running-supervisors-bsp-queue)
bypasses the shared queue when an otherwise eligible BSP supervisor
can take the worker directly. The first prototype exposed a transient
ready bit. On eight CPUs without observation only 2 of 506 offers were
accepted. The direct version accepted 238 of 262 in development and
240 of 261 in the final profile. The other 21 final offers returned
to the shared queue with BSP affinity. The host rejects imbalance,
missing acceptance, excess first turns and arithmetic overflow.

[Measurements](../measurements/177-offers.txt) include all settings
and the rejected prototype. Compared to 4faf593 on eight CPUs without
observation, yields taking RUNTIME fell from 499 to 267 and PIT decisions
taking it rose from 101 to 109. There were 227 expiry decisions.
The fixed 64-reply batch took 184 vs 192 ms, but four CPUs with the
observer took 259 vs 232 ms. The timed loop has variable operation
counts. No general latency or throughput improvement is established.
All four profile arms, twelve demand guests and five wake guests
exited 59. The mixed wake ratio missed in all five. The AP still needs
a settlement ticket. Shared queue competition and placement expiry
keep D01 open.

Full suite attempt one stopped after 111 QEMU exits in the guest
repository launch check. The echo task exited 0, but the parent's
wait diagnostic interrupted its line before CRLF. The repository
checker now uses the VFS parser's matching spawn ID to remove that
diagnostic. It still requires exact application output and termination.
Tests exercise all byte boundaries, a wrong ID, missing text and failure.

The host parser fix passed both focused tests. Local xtask check
and the full retry exited 0 with 444 host tests passed, one ignored
and 121 QEMU exits. Panic exit 35. Final acceptance retired four tasks,
replies 42 and 118 at CPL=0 HLT=1 IF=0.

## BSP FIFO

[Queue profiles](../measurements/177-bsp-queue.txt) compare the restart
baseline with service renewal and then matched competing worker phases
with and without a FIFO. At eight CPUs without observation the fixed
512 operations took 53.64 ms before FIFO and 32.56 ms with FIFO. The
four-CPU observed 64-reply batch regressed from 233 to 243 ms. Each is
a single TCG sample. The separate in-place candidate includes an extra
timer phase. Direct peer timers occurred 1/6/12/7 times on 4 off/on,
8 off/on. Local turns assert zero runtime attempts. Whole-program
paths still include shared decisions. D01 remains open.

The aggregate-space trial hung in all five wake probes. A drain-only
change still timed out in domains-smp after 46 QEMU exits. Disassembly
of serial-console-probe showed 16440 bytes of fixed stack reservation
in the publication closure and 4312 in restore. AP kernel/interrupt
stacks are 16384/8192 bytes. In-place heads and drain reduced the
reservations to 1384 and 680 (712 and 680 in lock-profile). The stack
screen exits 1 on the failed ELF and 0 on both revised images.
collect_return still reserved 4984 bytes. No guard fault was captured.
Two diagnostic runs with QEMU interrupt logging failed to reproduce
the hang, one reported domain errors. Do not infer a cause for every
stall. Two subsequent five-run wake series exited 59 throughout,
with the mixed wake ratio missed throughout.

The supervisor no-work shortcut uses bsp_queue_is_empty, which
already rejects active rotation. A trial duplicate check was removed.
Local xtask check and test exited 0 (447 host tests passed, one ignored,
121 QEMU exits including panic 35, final replies 42 and 118 with CPL=0
HLT=1 IF=0). All twelve demand probes exited 59.

## Two-round reconsideration

[Matched runs](../measurements/177-rounds.txt) record one 2274234
control and two candidate runs per arm. FIFO service renewal occurred
11 to 21 times per run. At eight CPUs without observation, expiry fell
from 47 to 31 and 43, shared yields changed from 196 to 198 and 115,
shared timer paths from 159 to 146 and 138. The fixed 512 yields took
61.0 vs 31.4 and 30.8 ms. Earlier control trials were also near 31 ms.
The 64-reply batch got slower on all four arms in the first comparison
and on three in the second. At eight CPUs without observation the
control took 170 ms vs 196 and 193 ms. No general speedup is established.
Retain the local placement decision for demonstrated independent turns.
D01 still requires attribution of shared dispatch, including paths
outside the active FIFO. Never infer shared decisions by subtracting
all inactive probes, since many return locally.

Local xtask check and test exited 0. 449 host tests passed, one ignored.
121 QEMU exits including panic 35. Acceptance retired four tasks with
replies 42 and 118, CPL=0 HLT=1 IF=0. All 12 demand probes, five wake
probes and both four-arm profiles exited 59. Wake ratios still missed
in five of five. Both linked stack screens passed. The repeat used
the new host renewal bound. The AR3 reader accepted these profile
traces. Other AR3 workloads were not refreshed as a release matrix.

## Shared decision attribution

[Profile outcomes](../measurements/177-shared.txt) isolate the next
dependency. On eight CPUs without observation, 85 timer handoffs
accounted for 217 of 306 runtime attempts. Only 14 timer decisions
rolled the period. Of 198 shared yields, 71 selected dynamic tasks
from fixed slots and 94 did the reverse. All four arms reconcile
including retries. These are initial decisions, not a completion
count for AP migration.

Local profile-lock exited 0 with four QEMU exits 59. The AR3 reader
accepted all four profiles. Check initially failed Clippy on constant
chunks in the host parser. Using fixed-size arrays passed the focused
parser test and repeated check. Full test exited 0 (450 host tests
passed, one ignored, 121 QEMU exits, replies 42 and 118, CPL=0 HLT=1
IF=0). The host-only iterator correction was tested separately.

## Ordinary BSP requeue

[Trial and gated profiles](../measurements/177-requeue.txt) use the
[same work as 37f9eda](../measurements/177-shared.txt). The trial that
combined all requeues failed demand-1-2, demand-2-2 and demand-3-2.
All three guests exited 59 without an AP renewal line. The host rejected
the matrix. Restricting combined requeue to ordinary ancestry restored
70, 70 and 65 renewals on two CPUs. All 12 demand guests, four profile
guests and five wake guests exited 59. All five missed the mixed ratio.
The AR3 reader accepted the profiles.

At eight CPUs without observation the control used 217 attempts for
85 timer handoffs. Unrestricted used 94 for 67 and ordinary-only used
93 for 68. Total timer attempts were 306, 164 and 175. The gated result
still required 162 shared yields and 150 shared timer decisions. Hold
p99 was about 3.41 ms in both control and gated runs. Peak reply time
regressed from 157 to 188 ms and on four CPUs with observation from
223 to 310 ms. One TCG sample per arm cannot establish causality.
The change removes a mandatory acquisition. It does not establish a
latency improvement or close D01. Ordinary selection and placement
still need shared state.

Local xtask check and test exited 0, with 450 host tests passed,
one ignored and 121 QEMU exits. Panic exited 35. Acceptance retired
four tasks, replies 42 and 118 at CPL=0 HLT=1 IF=0. The linked
dispatch stack screens passed for both probe and profile builds.

## Last AP return

[Matched trial and single-worker probe](../measurements/177-last-return.txt)
record two accepted last returns in each original profile arm. At
eight CPUs without observation shared yields rose from 162 to 178
and timer attempts rose from 175 to 204. Hold p99 rose from 3.41 to
3.91 ms. Peak 64-reply time fell from 188 to 180 ms. These are single
TCG samples. Removing a dependency on unrelated loans does not establish
faster dispatch. The separate single-worker probe added eight ordered
clock requests before any companion. Whole-run last-return first turns
were 11, 10, 10 and 9 on four off/on and eight off/on. The AR3 reader
accepted all four traces. Shared fallback remains open under D01.

Local check and test exited 0. 451 host tests passed, one ignored.
121 QEMU exits including panic 35. Final acceptance retired four tasks
with replies 42 and 118 at CPL=0 HLT=1 IF=0. Both linked stack screens
passed. The twelve demand and five wake guests exited 59 before the
profile-only workload extension. The mixed ratio missed in all five.

## Competing sibling domains

[Sibling profiles](../measurements/177-siblings.txt) compare df73fb5
with the added workload, a mixed queue without service renewal, and
two runs with per-worker service evidence. Each sibling must answer
after 128 timed bursts and increase its own CPU total. The first
candidate build failed borrow checking when ranking a queue while a
reference into it survived. Resolve the incoming member after ranking.
The first per-worker run had no mixed residency on four CPUs without
observation. Counts vary across runs. Test each domain's progress in
every arm and require mixed yield, timer and priority coverage over
the full matrix.

The validated run recorded 859 yield and 11 timer switches with
different payers present and 133 worker head promotions. Each local
switch verified zero runtime attempts. This does not count only direct
worker-to-worker switches. On eight CPUs without observation, shared
yield decisions went from 146 to 127, shared timer decisions from 154
to 148. The sibling phase regressed from 261 to 429 ms there and from
236 to 520 ms on four CPUs without observation. Four CPUs with
observation improved from 740 to 327 ms. The probes establish progress,
not a latency win. D01 remains open for shared competitive selection.

Local xtask check, test, test-cpu-demand, test-wakes and profile-lock
exited 0. 454 host tests passed, one ignored. 121 QEMU exits including
panic 35. Final acceptance retired four tasks, replies 42 and 118 at
CPL=0 HLT=1 IF=0. Twelve demand, five wake and four profile guests
exited 59. Mixed wake ratio missed throughout. The linked stack screen
passed on both images. The AR3 reader reconciled the new profile and
demand traces. Benchmark and task-scale were not refreshed as a matrix.

## Busy AP queues and worker-only turns

[Pressure experiments](../measurements/177-pressure.txt) introduce
twelve background tenants. Yielding background work alone covered
only one local switch beside remote placement in four runs. Changing
the twelve weights to 101 through 112 and using spinners reproduced
a ten-second sibling timeout on ed169ba with four CPUs and observation
off. This is a timeout in the guest test, not proof of a kernel deadlock.
The guest reported 1931 BSP handoffs and 1934 steals. The split trial
kept busy AP placements remote through the current BSP window and all
four configurations completed.

Combining unreserved weighted handoffs removed mandatory reacquisition.
Admitting a second worker on arbitrary steals caused all three two-CPU
fixed-work runs to fail. Wake run 3 also recorded 123 halts but only
122 interrupts, one unconfirmed and none late. Preserve this unresolved
counterexample. Restricting worker-only pairing to voluntary handoff
passed all twelve CPU demand cases and all five wake cases with no
threshold change. The mixed wake ratio still missed throughout.

At eight CPUs without observation, comparing the weighted and validated
runs, shared yield attempts fell from 1900 to 533 and shared timer
attempts from 392 to 209. The two siblings finished in 1.44 vs 1.15 s.
The minimum background CPU delta fell from 32.2 to 28.0 ms. Hold p99
increased from 2.88 to 3.14 ms. With observation on four CPUs the
sibling phase took 3.74 vs 4.87 s. Local worker-only turns in the
validated eight-CPU unobserved arm included 29182 yields and 129 timers
with zero runtime attempts. Counts cover the entire variable-work run.
D01 remains open for admission, expiry, placement and shared decisions.

Final local check and test exited 0 with 457 host tests passed, one
ignored, 121 QEMU exits including panic 35 and final replies 42 and
118 at CPL=0 HLT=1 IF=0. Both linked stack screens passed. Both
cooperative profiles completed all four arms with exit 59. The final
profile also enforced the new host counter bounds. The AR3 reader
accepted these profiles and demand traces. This was not an M184 matrix.

### Rejected cross-queue renewal after 7111c14

A trial inspected up to four busy placement queues with a nonblocking
16-candidate comparison per queue before granting one additional BSP
worker quantum. All four profile arms exited 59. It granted 82/674
and 66/670 extensions at four CPUs (observer off/on), then 0/698 and
0/378 at eight. At eight without observation, shared yield attempts
rose from 533 to 917, timer attempts from 209 to 265 and pressure time
from 1.151 to 1.490 s. One run per arm cannot establish causation.
The trial added remote queue traffic without enabling a single renewal
at eight CPUs. It was removed.

### AP peer dispatch under competing placement

[Raw measurements](../measurements/177-relay.txt) compare the same
profile on 7111c14, the rejected BSP scan, and two runs with the
[AP handoff](../adr/0177-local-dispatch.md#one-ap-peer-turn-under-placement-pressure).
The second AP run enforces the host bounds. The AP may consume one
competing voluntary turn per fresh local start, never on a timer or by
selecting the outgoing slot. The queue test orders peer recall both
before and after selection.

All eight AP profile guests exited 59. The second run counted 24238,
19812, 40644 and 45162 competing yields (4 off/on, 8 off/on), each
covered by the no-ticket assertion. At four CPUs without observation,
AP collection/refill samples fell from 65881 to 40824 and 30652,
while p99 rose from 115 to 163 us in the second run. At eight without
observation the samples were 48893, 45450 and 48926 and p99 was
164, 179 and 180 us. Minimum background CPU in the last arm was
43.8 ms vs 28.0 ms on the control. At eight with observation the
second run had 1470 shared BSP yield attempts. Neither a general
speedup nor zero shared decisions follows from direct switch counts.

All twelve demand boots and five wake boots exited 59. The heavier
tenant received 71–74% in the forward windows. Mixed wake ratios
missed in every boot (AP/PIT 35/107, 35/97, 40/97, 37/102, 39/92).
No late interrupts or unconfirmed halts were reported. AR3 accepted
the fresh profile and demand traces only as part of a mixed-age data
set. D01 still includes the next competing turn and timer selection.

Local check and test exited 0 with 459 host passes, one ignored test
and 121 QEMU exits including panic 35. Final replies were 42 and 118
at CPL=0 HLT=1 IF=0. Both linked dispatch stack screens passed.

### Weighted AP admission and late wake delivery

[Profile and CPU records](../measurements/177-weighted-ap.txt) include
the rejected unrestricted policy, two voluntary admission trials and
a timed sibling probe. Each profile guest runs 1280 workers. Timed and
final add work and cannot be compared directly with earlier whole-run
numbers. CPU records labelled final before the last repeat were taken
after extracting LocalPolicy and before extending idle delivery.

Allowing all unreserved weighted workers into AP queues passed the four
profile guests but failed fixed-work service in 2/3 two-CPU boots and
3/3 four-CPU boots. On two CPUs the lower share was 1312438 us vs
1450496 us for the lighter tenant. Restricting weighted admission to
voluntary returns passed all twelve demand cases twice. In the matched
eight-CPU unobserved trial the AP collection/refill count fell from
48926 to 23894 and p99 from 180 to 164 us. Four-CPU observed sibling
pressure elapsed time rose from 2.89 to 5.84 seconds. Single samples
and variable background work do not establish a general improvement.

The next wake test failed case 5 despite balanced reserved cycles. Its
125 halts had 32 AP wakes, 91 PIT ticks, three unconfirmed returns and
no late interrupt. The [bounded delivery change](../adr/0177-local-dispatch.md#idle-delivery-after-publication)
then passed ten wake boots. The first profile with it observed six
interrupts after work was already visible beyond the initial polls.
Two of 219 initially unconfirmed halts remained unmatched. All four
guests exited 59 but the profile failed overall because no timer turn
occurred with a mixed payer queue. Keep that failure. The original
250 us sibling bursts provide little opportunity for PIT overlap.

The additional timed pair retained the original phases and produced
17, 5, 2 and 4 mixed timer turns across four guests. One of 266
initially unconfirmed returns remained unresolved. The measurements
count queue composition on real switches. They cannot attribute a
particular interrupt to the new phase or establish hardware behaviour.

The final profile had 1706, 924, 1171 and 1087 direct weighted AP
switches and 3, 6, 11 and 15 mixed BSP timer switches. All 201
initially unconfirmed halts had a late gate, seven after ready work.
All twelve repeated CPU cases, five wake guests and four profile
guests exited 59. The mixed wake ratio still missed in all five cases.
The AR3 reader consumed the new demand and profile data with older
unrelated samples. In the eight-CPU unobserved guest, 311 BSP yield
attempts and 224 timer attempts still reached shared scheduling.
M177 and D01 remain open.

The first full test failed at the Page Down screen comparison after
35 QEMU exits. The captured 1280x800 frame differed on 518 scanlines
from the live capture. End and typing matched exactly. A fixed delay
after sending input gives no evidence of redraw completion. With
bounded frame observation and explicit intermediate history checks
three focused keyboard guests exited 59. No keys were resent.

Final local check and full test exited 0 with 460 host tests passed,
one ignored and 121 QEMU exits including panic 35. Final replies were
42 and 118 at CPL=0 HLT=1 IF=0. Both linked stack screens passed.

### Attribution at 138c922

[All four arms](../measurements/177-tickets.txt) reconcile actual BSP
ticket attempts by initial dispatch outcome. At eight CPUs without
observation, 535 requests comprised 160 selections, 282 handoff-path
attempts (242 initial and 40 additional), zero throttle-only and 93
retentions. Twenty attempts were on ticks with period rollover.
Rollover and retry counts overlap the outcome groups. A handoff is
a requeue request and may result in BSP reselection. It does not
demonstrate migration. Of 160 selections, 119 went from dynamic to
fixed slots, 34 fixed to dynamic and seven dynamic to dynamic.

Separate first placement from returns to the same owner before
changing transfer policy. A successful local claim must keep the
outgoing frame unavailable for stealing until root departure and
release. Do not bypass weighted selection based only on an AP mask.
The failed unrestricted admission trial above remains a counterexample.

### Handoff destination evidence

[Profile results](../measurements/177-destinations.txt) record the BSP
trap slot after Next is drained. On eight CPUs without observation
79 of 91 timer handoffs selected the same slot, 28 of those after
multiple tickets. Only three of 91 yields did so. On four CPUs without
observation 115 of 123 timer handoffs selected the same slot. No
inference about AP acceptance or uninterrupted ownership follows from
a slot comparison. These are whole-run counts with variable work.

Four profiles exited 59. Two initially unconfirmed halts remained
unmatched in the eight-CPU observed arm. Check and test exited 0,
461 host tests passed, one ignored, 121 QEMU exits including panic
35, final replies 42 and 118 at CPL=0 HLT=1 IF=0. Both linked stack
screens passed. The AR3 reader reconciled all four destination rows
against the initial handoff decisions and attempt totals.

### Uncontested migratable BSP timer

[Matched profiles](../measurements/177-migratable.txt) use the same
timed workload as 6a20303. The strict trial allowed only 7, 0, 4 and
4 renewals. The [accepted rule](../adr/0177-local-dispatch.md#retain-a-migratable-bsp-worker-with-no-shared-contender)
separates shared placement and idle refill from work already admitted
on busy APs. The gated repeat renewed 149, 80, 85 and 73 migratable
ticks. At eight CPUs without observation, timer attempts were 209,
198, 96 and 106 for control, strict, relaxed and final. The final
guest returned to the same slot on just one timer handoff after a
retry. Yield attempts rose from 226 to 297. Total BSP attempts fell
from 435 to 403, with 147 selections, 136 on the handoff path and 120
retentions. Twenty-three requests involved a period change.
Hold p99 rose from 3.41 to 3.67 ms. With observation at four CPUs
pressure took 8.81 s vs 8.19 s. One sample per configuration cannot
establish an overall speedup. D01 remains open for actual contenders.

All twelve profile guests after the control exited 59. Both variants
with idle refill checks passed all twelve demand boots. All five final
wake tests passed but missed the mixed wake ratio. The final profile
left two unconfirmed halts without late gates at eight CPUs without
observation. The AR3 reader checked the profile and demand records,
not a fresh full matrix. Local check and test exited 0, 461 host
passes, one ignored, 121 QEMU exits including panic 35. Final replies
were 42 and 118 at CPL=0 HLT=1 IF=0. Both stack screens passed.

### Distinguish waiting work from runnable work after acab06d

[Receiver queues](../adr/0177-mailbox-receivers.md) address a source
of needless dispatch. With one possible sleeper per mailbox, up to
64 × 19 workers can repeatedly request a wait and yield without any
message. The new operation parks all eligible receivers. Operation 67
and its pressure tests remain unchanged. The prior unrelated trial
that preserved detached rotations across mailbox fallbacks failed with
`Domains: FAILED: sibling stalled` on four observed CPUs. It was removed.

[Two paired trials](../measurements/177-receivers.txt) used identical
kernel binaries within each comparison. The second trial included a
close and acknowledgement check after the peak batch. On 4 and 8
vCPUs the FIFO receiver charge delta was zero in both quiet windows.
Control deltas were 343 and 360 ms at four CPUs and 1356 and 1189 ms
at eight. The samples exclude the supervisor, use sequential reads
and are not measurements of total idle power or of kernel utilization.

In the second eight-CPU run the AP slice count fell from 999669 to
110343, and guest elapsed time also fell.
The count of lock acquisitions after waiting rose from 30048 to 30967.
Observer activity also changed. At eight CPUs the 64-reply batch
changed from 275 to 663 ms in the first comparison and 267 to 152 ms
in the second. Delivery speed remains inconclusive. Neither trial
establishes a hardware advantage or removes the runtime dependency.

The separate legacy pressure test kept all original thresholds and
exited 59 in all four arms. At eight CPUs without the observer, BSP
dispatch still needed 283 yield tickets and 87 timer tickets. One
unconfirmed halt had no late gate. The four-CPU observed pressure
phase took 9.595 s against its 10 s deadline. D01, D04 and D07 stay
open. The next architectural boundary is publishing a wake to its
owning CPU without restoring unrelated execution contexts. It needs
the transfer and cancellation protocol in the handoff review.

Local check, test, profile-lock and test-wait-queue exited 0 with
NOVA_LOCAL_SMP=1. The receiver comparison produced four exits of 59
per trial. The final trial verified all twenty distinct close receipts.
The full suite recorded 462 host passes, one ignored and 121 QEMU
exits including the expected panic exit 35. Final replies were 42 and
118 at CPL=0 HLT=1 IF=0. The dispatch stack screen passed for both
serial-console-probe and lock-profile.

### AP dispatch with remote placement after aa8b34b

[Separate owner service from stealing](../adr/0177-local-dispatch.md#separate-ap-dispatch-from-remote-stealing).
The [measurements](../measurements/177-ap-owners.txt) retain two
rejections. Unconditional bypass failed at four CPUs with observation
after the timed siblings. The guest printed `Domains: FAILED: sibling stalled`
and xtask exited 1 for a missing pressure report. The guest had returned
to the prompt without a successful halt. The single-owner sample passed
profile-lock but failed the new AR3 timer coverage check.

Per-owner samples passed the original four pressure profiles, exit 59
each, including cancellation, teardown and ledger checks. The 9471 remote
yield switches and two remote timer switches passed the trap-to-entry
zero-attempt check. Some yields could previously use the one-turn
relay. These numbers are neither incremental switches nor saved tickets.
Both timer samples came from eight CPUs. Coverage is sparse and there
is no four-CPU timer evidence for this branch.

| CPUs | Observer | AP selection samples before / after | BSP yield + timer tickets before / after | Wait p99 ms before / after |
| --- | --- | --- | --- | --- |
| 4 | off | 22583 / 20688 | 413 / 473 | 1.83 / 1.83 |
| 4 | on | 18201 / 14627 | 664 / 586 | 1.70 / 1.96 |
| 8 | off | 24544 / 23823 | 370 / 435 | 4.69 / 3.41 |
| 8 | on | 22570 / 22547 | 471 / 446 | 3.93 / 3.93 |

Selection samples count settlement/refill transactions. Exact work in
the fixed reply batches is comparable. Polling volume, retries, observer
activity and scheduler work vary. At four CPUs with observation the
maximum wait reached 94.5 ms. One run per cell cannot establish a
throughput or latency improvement. D01 remains open. Shared admission
of work addressed to this CPU, recovery when there is no local peer,
the primary loan bank and BSP restoration still require RUNTIME.

Final local check and test exited 0. Host results were 466 passed
and one ignored. The 121 QEMU exits included panic 35. Final replies
were 42 and 118, CPL=0 HLT=1 IF=0. Both dispatch stack screens passed.
Three demand rounds at 1, 2, 4 and 8 vCPUs exited 59 each. The AR3
reader accepted these records and the new profiles. Benchmark and
task-scale inputs were not refreshed for a full AR3 qualification.

### Direct parked replies after 408770f

[Home AP publication](../adr/0177-local-dispatch.md#publish-a-parked-receiver-to-its-active-home-ap)
removes a shared queue round trip between successful delivery and
dispatch for an ordinary receiver on a busy owner. The [serial
extracts](../measurements/177-home-wake.txt) include a control built
from 408770f with the same user ELF and new host reader. The control
guest completed 128 echoes and restored its baseline. The reader
exited 1 before halt because the old kernel lacks the new wake row.

On two CPUs without observation the new guest completed all 128
requests. 127 dispatches went directly from another AP slice to the
receiver with no RUNTIME request during that switch. One entered
from the AP loop. The two runs recorded 148 then 4 shared AP placements,
771 then 687 runtime tickets and 337 then 168 contended acquisitions.
Wait p99 was 784246 then 589596 ns (724 and 556 samples). These are
whole-program counts, including the peer's varying yield traffic.
One trial per build with compilation overlapping the control cannot
establish a speedup.

The unchanged 1280-worker pressure profiles exercised only two such
publications, both AP loop starts at four CPUs with observation. That
phase took 9.631 s of the 10 s allowance. No direct wake occurred in
the four pressure profiles. Do not attribute differences in their
throughput or lock tails to the new path. D01 remains open for busy
queues outside the selection window, empty owners, shared admission,
BSP withdrawal and sender-side wait graph coordination.

Local check, test-home-wake, profile-lock, test-wait-queue and test
exited 0 with NOVA_LOCAL_SMP=1. The nine focused guests exited 59.
The full suite recorded 468 host passes, one ignored, 121 QEMU exits
including panic 35 and final replies 42 and 118 at CPL=0 HLT=1 IF=0.
Both stack screens passed. The AR3 reader accepted the refreshed
profiles. Other AR3 inputs were not refreshed for this change.

## AP execution ownership

[Decision](../adr/0177-execution-ownership.md) and
[serial extracts](../measurements/177-admission.txt) against dc9ddd5.
The host regression exercises 1,280 slots with withdrawal and reuse.
The six wait schedules include the broken RA prefix where delivery
sees a registered receiver before root departure.

Across four profiles 5,206 arrivals joined an AP with at least 16
local loans. Direct switches started 4,314, the AP loop started 472
and 420 were recovered before entry. In the two-CPU home test all
128 replies arrived and the peer progressed. Program tickets fell
from 687 to 552. The eight-CPU unobserved phase measured 354.59
replies/s against 363.76 previously and 49,989 whole-program tickets
against 50,567. No general speedup established. Its BSP still made
361 shared yield and 110 shared timer decisions.

Local check and test exited 0. Host tests passed 470 with one ignored
admission benchmark. The suite logged 121 QEMU exits including Genesis
panic probe 35 and ended with replies 42 and 118, CPL=0 HLT=1 IF=0.
Home wake, four wait comparisons, twelve demand runs and four lock
profiles exited 59. FIFO receiver CPU charge was zero on four and
eight CPUs. The stack checker passed both builds for the three
rotation symbols only. The AR3 reader passed with fresh profile and
demand logs and older scale and benchmark inputs. Full AR3, hardware
evidence, stopped-peer recovery and independent BSP fallback remain open.

## BSP ownership during AP IPC

[Transfer rules](../adr/0177-execution-ownership.md#retain-bsp-ownership-during-ap-data-transfers)
and [focused results](../measurements/177-bsp-ipc.txt). All four local
profile-lock guests exited 59. The AP slow path retained BSP ownership
for 27 parks and four immediate replies. In unobserved runs shared BSP
yield decisions changed from 289 to 338 on four CPUs and from 361 to
280 on eight. No overall speed claim.

The AR3 reader rejected the matrix. It observed 2,829 remote yield
switches and 1,687 AP timer switches but zero successful remote timer
switches, down from five in the previous matrix. Only a committed
claim under remote pressure increments the joint counter. These
aggregates cannot distinguish missing overlap from failed claims.
Both targeted remote placement host tests passed. Guest coverage
remains open. Preserve the rejection and distinguish overlap, claim
and commit in a focused guest probe before drawing a causal conclusion.

## Remote timer diagnosis

[Decision](../adr/0177-local-dispatch.md#distinguish-remote-timer-opportunities-from-successful-starts)
and [serial extracts](../measurements/177-remote-timer.txt). Preserve
the earlier zero at 685a14e. The diagnostic control observed remote
work in only six of 1,975 eligible placement decisions. Four committed
and two did not select a distinct successor. Neither four-CPU case
saw remote work at those decisions. The original run lacked these
counters, so its exact rejection points cannot be reconstructed.

With the additional mixed phase 209 decisions saw remote work, 38
passed the owner check, all 38 passed the idle check and 37 claimed
and started a successor. Four and eight CPUs without and with the
observer recorded 1, 5, 18 and 13 starts respectively. No admission
policy or acceptance threshold changed. All four guests exited 59
and reclaimed all 1,280 workers. The four-CPU observed ordinary
minimum was only 904,381 ns over the one-second interval. Progress
does not prove fair service. No previous failure was erased.

The AR3 reader accepted fresh profile inputs with other inputs reused.
No full matrix or hardware claim. M177 remains open for shared dispatch
and independent fallback.

## CPU service after preemption

[Decision](../adr/0177-preempted-ready.md) and
[measurements including rejected prototypes](../measurements/177-preempted-ready.txt).
At b202083 the ordinary minimum was 904,381 ns. The four-CPU observed
diagnostic reproduced 798,373 ns. Temporary task samples showed three
ordinary domains where no individual task accrued even 100,000 ns.
Polling peers masked the loss of sustained service.

Sending all deep-queue winners to the primary recovered service but
increased whole-program acquisitions from 164,210 to 380,977 against
the instrumented control. A single front insertion left a 1,465,876 ns
minimum. A shared-return-only primary hint missed at 642,047 ns.
Two queues with a hint carried only by AP returns missed at 333,772 ns.
The last two failed the new one-quantum check. Those runs do not
identify a unique interleaving. Keeping the hint with execution closes
the gap across BSP scheduling and recall.

The final focused four-CPU observed arm reported 77,517,915 ns. The
full four-arm profile repeated that case at 73,318,106 ns. Ordinary
minima at four without observation and eight without and with observation
were 114,423,305, 201,316,775 and 142,490,154 ns. All four reclaimed
1,280 tasks and the remote timer total was 96. Unobserved eight-CPU
tickets rose from 62,340 to 62,967. Single-run measurements do not
establish throughput improvement. AR3 read the new profiles and reused
the unrelated inputs. The CPU isolation checks at one, four and eight
CPUs passed including weight reversal. All seven matrix guests exited
59. Shared fallback and M177 remain open.

## Work under the kernel lock

[Decision](../adr/0177-lock-holder-work.md) and
[measurements](../measurements/177-holder-work.txt). Attribution moved from
acquisition counts to hold time per site and phase and to equal work on 1,
2, 4 and 8 vCPUs. Reports of the lock holder now reach COM1 after release.
Message delivery no longer scans all CPU slots, and APs flush object
translations only after an unmap.

Median exchange time fell in both trials on every CPU count. Independent
exchange still does not speed up with more CPUs, because RUNTIME and TABLE
serialize it. M180 has to solve that. Computation reached about 6x on
eight vCPUs in both arms.

A change that shared the remaining competing quantum between AP yields was
tested on this kernel and rejected. The pressure phase became three to six
times longer and the smallest background CPU share halved. M177 stays open.
