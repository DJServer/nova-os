# M176 local gate replay, December 17, 2026

**Blocked.** Source 778445f, Apple M3 Pro arm64 macOS, QEMU 11.1.4
x86_64 TCG. [Probe manifests and serial extracts](../measurements/176-local.txt).
The different instrumented images exercise one source revision. They
cannot certify a single release image. The additional host diagnostic
reports window edges and has no effect on acceptance thresholds.

- `cargo xtask check` and `cargo xtask test` succeeded. 418 host tests
  passed, one admission benchmark ignored. 118 QEMU exits including
  panic status 35. Final acceptance reported four retired tasks, replies
  42 and 118, CPL=0 HLT=1 IF=0.
- [Inventory](../adr/0175-ap-probe.md) passed on 2/3/6/8/12/16/24/32/64/256.
  Boot success does not imply sustained service.
- `test-cpu-demand` failed one of nine runs. On 16 CPUs round two
  delivered at least 144856 us across 13 complete periods. The first
  159302772 ns were outside those periods, exceeding the 125 ms bound.
- `test-delivery` passed 14/15. Round three wall-clock disk recorded a
  130282 us period. Retain the 125000 us ceiling and inspect time spent
  between budget rollovers during synchronous I/O.
- `test-cpu-topologies` passed 8 and 12 CPUs. At 24 and 32 CPUs the
  longest periods were 176187 and 128816 us. Minimum combined service
  was 0 and 16045 us respectively against 140000 us. Both reached
  sampling. Trace runnable time, lock waits and timer delay together
  before assigning a cause. Emulation alone cannot explain the misses.
- `test-wakes` passed five boots. The first missed the broader mixed
  diagnostic (55 AP, 112 PIT, including 96 PIT without any loan).
  Retain both counters when comparing the outstanding-loan criterion.

- `test-task-scale` passed on 1, 4 and 16 CPUs. Each guest cancelled
  1280 workers, restored its frame baseline and exited with status 59.
  This test uses a dedicated image and does not establish unlimited growth.

## Outstanding acceptance work

Repeat the [original gates](../ROADMAP-TENANT-ISOLATION.md#novaos-020-acceptance-criteria)
after the CPU and disk timing failures are fixed. Reconcile domain and
memory teardown under concurrent exhaustion, remove remaining fixed
capacity bounds and verify 64-tenant churn. Repeat driver containment,
service restart and disk recovery with counters on the candidate.
Independent isolation review, physical inventory and SMT/NUMA costs,
matched Linux comparison and a 24-hour reference soak remain open.

## Rollover follow-up on fc24df6 plus ADR 0176

[Serial extracts and image hashes](../measurements/176-rollover.txt)
on the same host. Compare the first observed minimum across complete
periods in a single cold run per topology. Values in microseconds.
The wait is the largest AP dispatch wait observed in that minimum
period. [ADR 0176](../adr/0176-returned-loans.md) explains why it can
exceed the period length and why this is not tenant wait time.

| vCPUs | Original minimum / wait | Collection minimum / wait | Collected | Result with collection |
| --- | --- | --- | --- | --- |
| 8 | 184763 / 514 | 184195 / 782 | 22 | pass |
| 12 | 181612 / 6006 | 177148 / 7299 | 8 | pass |
| 24 | 0 / 280901 | 37872 / 128986 | 32 | failed, only nine periods and a 383 ms leading gap |
| 32 | 0 / 347688 | 89955 / 544724 | 62 | failed, timeout during cancellation, partial evidence only |

Both 32 CPU runs timed out. A successful halt on 24 CPUs returned 59
even though the guest reported errors and the host rejected the samples.
The two high-count runs exceed the 125 ms ceiling and miss 140 ms of
combined service. These samples do not establish a speedup. Instrument
time spent waiting for the next ticket holder separately from lock hold
time before deciding whether a different admission policy is warranted.

The separate three-round demand run passed all nine boots. Lowest
reported service was 78872 us on one CPU, 161262 us on four and
146004 us on sixteen. The full suite passed 420 host tests with one
ignored and 118 guest exits including expected panic 35. The ordinary
image retired four tasks, replies 42 and 118, CPL=0 HLT=1 IF=0.

Delivery passed 14/15, including all six disk cases. The first CPU-16
run recorded 148740 us against the 125000 us deadline even though its
minimum service was 269621 us. This is the separate delivery workload.
The earlier wall-disk failure did not recur here. Keep both gates open.

## Runtime lock follow-up on 126b979

[Raw results](../measurements/176-runtime-lock.txt) for [local yield and
BSP program lookup](../adr/0176-local-yield.md). Apple M3 Pro (5 performance
and 6 efficiency cores), macOS arm64, QEMU 11.1.4 TCG x86_64, 256 MiB
lock profile. NOVA_LOCAL_SMP=1 for every command. The baseline used the
original kernel and the same local topology selection. One cold boot per
cell with 1280 workers. Host tests ran during part of the baseline.
Observer tickets are excluded. Each cell gives baseline then modified.

| CPUs | Observer | Runtime acquisitions | AP call attempts | AP call wait p99 ms | Queued wait p99 ms |
| --- | --- | --- | --- | --- | --- |
| 4 | off | 1165320 / 883755 | 351834 / 206846 | 2.107 / 2.096 | 0.296 / 0.590 |
| 4 | on | 849377 / 582195 | 190132 / 104976 | 8.368 / 9.428 | 1.569 / 1.702 |
| 8 | off | 889671 / 632948 | 250586 / 144342 | 7.337 / 11.517 | 0.524 / 0.785 |
| 8 | on | 784405 / 551077 | 171628 / 102552 | 25.169 / 29.328 | 1.704 / 1.702 |

All eight guests exited 59. Each modified guest passed the AP call
accounting invariant. At 8 CPUs without the observer, 286632 calls
included 142364 local yields, leaving 144268 shared calls and 144342
poll attempts. Retry and yield counts vary with scheduling. The number
of acquisitions fell in all four runs. The remaining calls have a
different operation mix. Three AP p99 values rose. Do not claim faster
service or infer a cause from a single pair. The runtime lock still
serializes placement, IPC and object lifecycle. Separate mailbox polling
from exit waits and measure lock hold by operation before splitting
ownership. Keep recall progress and teardown tests as acceptance gates.

Local check and test passed with 422 host tests, one ignored, 120 QEMU
exits and final acceptance (four tasks retired, replies 42 and 118,
CPL=0 HLT=1 IF=0). Demand passed nine 128 MiB boots. Minimum service
at 1/4/8 CPUs was 79741/161417/187398 us. The highest measured full
period was 111094 us. This local matrix excludes larger machines and
leaves the original release gates open.

## Mailbox transfers and FIFO recall

See [ownership](../adr/0176-mailbox-transfers.md) and
[raw samples](../measurements/176-mailbox.txt). Same local profile as
above, 1280 workers. The baseline is 95e416d. Times are AP call wait
histogram p99 in milliseconds. Each row is one pair of runs.

| vCPU | observer | baseline attempts | FIFO attempts | baseline p99 | FIFO p99 |
|---:|:---|---:|---:|---:|---:|
|4|off|206846|1339|2.096|2.096|
|4|on|104976|1225|9.428|2.358|
|8|off|144342|1816|11.517|2.619|
|8|on|102552|1661|29.328|4.713|

After moving busy replies to TABLE, polling for an empty runtime queue
stalled at 79 spawns on 8 CPUs (600 s timeout). Retaining FIFO position
through recall completed all four profiles. On 8 CPUs without the
observer, 864015 calls completed under TABLE and 864764 yielded.
These are retry-sensitive counts. Total acquisitions rose from 632948
to 1049358 and queued wait p99 rose from 0.785 to 3.143 ms. AP call
attempts alone do not establish a speedup. Settlement still serializes
every returned slice. Next isolate trap validation and local scheduling
from placement, keeping recall and accounting tests mandatory.

Check and test passed (423 host tests, one ignored, 120 guest exits).
The first wake sweep failed domains-wake-2 at 4 CPUs with 137 waits
but only 45 AP and 91 PIT interrupts. PIC and APIC spurious gates also
return without counting. The cause remains unconfirmed. An unchanged
repeat passed all five guests, storage progress passed two and CPU
demand passed nine. Retain the strict wake check.

## BSP trap publication

[Decision](../adr/0176-bsp-trap.md) and [measurements](../measurements/176-bsp-trap.txt)
on the same host. Check, 423 host tests (one ignored), 120 guest exits,
five wake guests, four lock profiles and two storage progress guests
passed. Neither spurious handler recorded an idle event during the
five wake guests. The previous discrepancy remains unexplained.

At eight CPUs without observation there were 931701 acquisitions and
768138 completed AP yields. AP call p99 rose to 3.669 ms. At four
CPUs without observation the maximum hold sample was 457829398271 ns,
an extreme outlier that requires a timing investigation. Do not use
these runs as evidence of a latency improvement. The second eight CPU
demand guest failed at 129503 us against a 140000 us threshold across
13 periods. Keep this gate open.

A repeat gave 182177 us in the same guest but reached a 133244 us
period (limit 125000 us). After checking the period before renewal
and handling idle-queue AP yields locally, all nine demand guests
passed with a longest period of 111122 us. The 8 CPU minimum was
190562 us. Five wake guests recorded 996, 573, 674, 415 and 435
in-slice yields. Check, test (423 host passes, one ignored and 120
guest exits), storage progress and four lock profiles passed.

The unobserved 8 CPU run completed 7277 in-slice yields but still ended
793488 slices with a yield. There were 963537 runtime acquisitions.
AP call wait p99 reached 23.062 ms without observation and 11.533 ms
with observation. The observed variability precludes a speedup claim.
The remaining high-volume dependency is the return of an AP context,
its requeue and selection of a replacement when other work exists.

The additional wake coverage gate passed five guests and the second
nine-guest demand sweep passed unchanged.

## Direct dispatch after a yield

[Decision](../adr/0176-local-dispatch.md) and [serial samples](../measurements/176-dispatch.txt).
Same M3 Pro host, TCG, 256 MiB, 1280 workers. The first experiment
(lanes) required a common domain and achieved 78419 switches in
918803 slices on eight CPUs without observation. Allowing independent
domains with timer handoff failed weighted service with local-only
selection (paired) and with peer comparison (ranked). The retained
variant (yieldpair) stages after a returned yield and hands off only
after another yield. Demand gates were unchanged.

| vCPU | observer | direct switches | AP slices | runtime acquisitions excluding observer | AP call p99 ms |
|---:|:---|---:|---:|---:|---:|
|4|off|249463|524681|480552|2.356|
|4|on|146364|298757|304137|2.356|
|8|off|626626|1294347|815067|4.190|
|8|on|543801|1119928|720997|5.238|

All four profiles exited 59. At eight CPUs without observation the
previous run at 88b1e62 took 963537 tickets for 794207 AP slices.
Tickets include other activity and the worker retry count varies.
These are individual samples. No throughput claim follows. In the
nine demand guests (128 MiB) the 8 CPU minimum was 191336 us and
the maximum period across all guests was 112499 us. These compute
guests recorded zero direct switches, so this checks the fallback.
Mixed weighted compute and yielding tasks still need dedicated coverage.

Check and the full local test passed (424 host tests, one ignored,
120 guest exits, final replies 42 and 118). Five wake guests, two
storage progress guests, three namespace guests and a second nine
guest demand sweep also passed. Two previous suite runs exposed
timing dependencies. A wait trace split a UDP reply across its three
console calls. The client now formats the line through Console, and
the unchanged gateway assertion passed. The single CPU namespace
scenario failed releasing the ready marker. A reader can hold that
marker across a tick. Retry only Busy on the marker up to eight times,
preserving the separate open-file protection assertion. The original
failure did not include the precise VFS error.

## Resident queues

[Decision](../adr/0176-resident-queues.md) and [serial samples](../measurements/176-resident.txt).
Apple M3 Pro, macOS arm64, x86_64 QEMU 11.1.4 TCG, 256 MiB, 1280
workers. Both static storage experiments stalled before kernel serial
output on a 128 MiB guest and were stopped (143). Provisioning queue
pages per reported AP restored boot. The first ring experiment
registered 142 HLT returns against 141 interrupts in domains-smp.
The diagnostic revision adds per-wait observation, a sibling weight
comparison and separate AP collection timing. All four final lock
profiles exited 59.

|vCPU|observer|slices|direct|reused|timer switches|non-observer tickets|collection p99 ms|AP wait p99 ms|
|---:|:---|---:|---:|---:|---:|---:|---:|---:|
|4|off|742078|643538|1640|1|253758|0.458|2.879|
|4|on|704357|612796|2194|1|212805|0.459|2.358|
|8|off|3540495|3084873|2241|0|577352|0.983|6.814|
|8|on|3264791|2844603|2687|0|544795|0.983|6.814|

At eight CPUs without observation, 87.1% of AP slices started directly.
Only 2241 switches reused a resident context. Most switches still use
freshly prepared offers. AP call wait p99 rose from 4.190 ms on b5e0f03.
The time for 64 peak replies was 539 ms without observation and 2150 ms
with observation, previously 836 ms and 952 ms respectively. One sample
per mode cannot establish an overall speedup. In particular, refill
under RUNTIME remains a high-volume bottleneck. Timer rotation was
observed only at four CPUs. The nine demand guests passed with an
8 CPU minimum of 190956 us and longest period across guests of
111250 us. Five wake and two storage progress guests passed. One
storage guest reported one unconfirmed HLT despite aggregate coverage.

The final local check and test passed with 424 host passes, one ignored
and 120 guest exits. Final acceptance reported four retired tasks,
replies 42 and 118, CPL=0 HLT=1 IF=0.

## Per-task execution records on AP queues

[Decision](../adr/0176-task-queues.md) and [samples](../measurements/176-task-queues.txt).
Same Apple M3 Pro host, macOS arm64, QEMU 11.1.4 x86_64 TCG, 256 MiB,
1280 workers. Run with NOVA_LOCAL_SMP=1. All four pool4 profiles
exited 59. Each includes a live weight change and restore for the first
tenant, followed by all 64 mailbox replies and teardown. Each reported
19 local policy recalls across both changes.

|vCPU|observer|AP slices|local queue starts|timer switches|non-observer tickets|collection p99 ms|AP call wait p99 ms|64 replies ms|
|---:|:---|---:|---:|---:|---:|---:|---:|---:|
|4|off|920623|915322|86|98423|0.090|2.621|205.5|
|4|on|1099402|1093980|23|99421|0.100|2.665|225.0|
|8|off|927741|914700|465|107308|0.123|7.338|222.5|
|8|on|1414283|1397661|380|111086|0.114|6.784|236.3|

The first version (pool2) lacked the live weight test. In pool3
a local winner repeatedly sent an eligible competitor back to shared
placement. At 8 CPUs without observation that took 1715322 tickets.
In pool4 a competing ordinary task can join the same local queue.
At 8 CPUs without observation 98.59% of AP slices began there.
A local start can resume the same task. Runtime ticket counts include
other BSP and AP operations. At 4956c31 the corresponding counts were
577352 tickets and 3540495 AP slices without live policy changes.
Counts of polling retries differ. No end-to-end speedup is established.
AP call wait p99 did not consistently improve.

The 128 MiB demand series passed nine guests, with a minimum 189880 us
at 8 CPUs and longest complete period 111005 us across the series.
Five wake and two storage progress guests passed. The final profile
reported 19, 18, 53 and 53 unconfirmed HLT returns respectively.
Aggregate interrupt coverage passed. Individual returns remain open.
A suite attempt failed when the repository guest reported an unavailable
UTC clock before checking the package digest. No repository assertion
or date validation was relaxed.

### Replay after bounded IRQ polling and whole-line writes

Same host and guest configurations. The local check and test passed
(424 host tests passed, one ignored, 120 QEMU exits). Five wake,
nine demand, two storage progress and four profile guests passed.
The longest complete demand period was 112416 us. The lowest 8 CPU
sample was 184250 us. All profiles exited 59 with 19 policy recalls.

|vCPU|observer|AP slices|local queue starts|timer switches|non-observer tickets|collection p99 ms|AP call wait p99 ms|64 replies ms|
|---:|:---|---:|---:|---:|---:|---:|---:|---:|
|4|off|921984|916519|46|98831|0.090|37.746|173.1|
|4|on|1166482|1161046|38|99788|0.131|3.143|224.1|
|8|off|850085|836839|461|107838|0.115|41.935|170.1|
|8|on|1386617|1369857|322|111256|0.106|5.242|213.8|

Unconfirmed halts were 32, 19, 39 and 28 in table order.
The unobserved 8 CPU run started 98.44% of AP slices locally.
The long AP call wait tail recurred on both sizes. AP_WAIT covers the
runtime ticket attempt in call_guard, including attempts cut short
by recall. It excludes subsequent BSP service. Determining which
holder delayed a particular attempt needs separate tracing. Neither this replay nor the
earlier pool4 run establishes a latency improvement.

### BSP single handoff transaction, December 18

Same configuration. Check and test passed again (424 host tests,
one ignored and 120 QEMU exits). All five wake, nine CPU demand,
two storage progress and four lock profile guests passed. Each
profile recorded 19 policy recalls and exited 59.

|vCPU|observer|AP slices|local queue starts|timer switches|non-observer tickets|collection p99 ms|AP call wait p99 ms|64 replies ms|
|---:|:---|---:|---:|---:|---:|---:|---:|---:|
|4|off|955492|950079|81|97791|0.098|2.621|190.7|
|4|on|1090270|1084898|26|97811|0.098|2.883|221.8|
|8|off|867823|855051|526|106010|0.115|3.666|215.8|
|8|on|1384053|1367183|309|109945|0.106|46.120|204.2|

The 8 CPU observer run still has a long tail. Unconfirmed HLT
returns in table order were 36, 14, 62 and 46. Compare repeated
runs before drawing conclusions about latency. The removal of a
second acquisition for BSP handoff is a code path property.
The number of acquisitions in a full run also depends on how often
tasks poll and how many calls need shared state. M176 remains open.

### BSP clock and AP exit refill, December 18

[Decision](../adr/0176-bsp-clock.md) and [serial data](../measurements/176-task-queues.txt).
Apple M3 Pro, macOS arm64, QEMU 11.1.4 x86_64 TCG, 256 MiB,
1280 workers. NOVA_LOCAL_SMP=1. All four guests exited 59 and
reported 19 policy recalls.

|vCPU|observer|BSP local ticks|AP slices|local AP starts|non-observer tickets|AP call wait p99 ms|64 replies ms|
|---:|:---|---:|---:|---:|---:|---:|---:|
|4|off|775|860056|855063|96409|2.097|210.4|
|4|on|1244|1040800|1035517|96327|2.097|224.6|
|8|off|912|850535|838162|104151|5.766|197.8|
|8|on|1286|1356410|1339727|108020|3.931|208.8|

Unconfirmed halts were 47, 20, 41 and 34. The maximum AP ticket
wait reached 52.307 ms. The 8 CPU unobserved p99 rose from 3.666 ms
in the preceding run. The observer case improved in this sample.
This does not establish a repeatable latency gain. The BSP count
excludes shared ticks. No denominator for all PIT ticks was collected.

Check and test passed (424 host tests, one ignored and 120 QEMU
exits). The five wake, nine CPU demand and two storage progress
guests passed. The main suite's 8 CPU isolation test observed 13 starts
on the exclusive set and zero foreign starts. Shared work remains
on the runtime as described in the decision.

### Single BSP frame-window transaction, December 18

[Decision](../adr/0176-frame-window.md). Same local setup, 1280 workers,
all four exits 59 and 19 policy recalls per guest. Check, test (424
passed on host, one ignored, 120 QEMU exits), five wake, nine demand
and two storage progress guests passed.

|vCPU|observer|window calls|local ticks|local AP starts / slices|non-observer tickets|AP call wait p99 ms|64 replies ms|
|---:|:---|---:|---:|:---|---:|---:|---:|
|4|off|12519|761|856187 / 860721|43771|2.097|181.1|
|4|on|12518|1001|1020837 / 1025515|44106|2.883|224.9|
|8|off|12519|900|841515 / 853311|51363|5.242|162.0|
|8|on|12518|1186|1223374 / 1238105|54101|4.194|208.5|

8 CPUs without observation saw 50.7% fewer tickets than the preceding
replay. Counts include teardown and the number of polling retries
varies. The AP call wait maximum was 47.955 ms in that guest.
Unconfirmed HLT returns were 36, 11, 41 and 29. No latency bound
or general throughput gain is established.

### Empty queue admission, December 18

Same setup. Check, test (120 QEMU exits), five wake, nine demand
and two storage progress guests passed. All four lock profiles
exited 59 with 19 policy recalls each.

|vCPU|observer|empty queue admissions|local AP starts / slices|non-observer tickets|AP call wait p99 ms|64 replies ms|
|---:|:---|---:|:---|---:|---:|---:|
|4|off|26|848639 / 853133|43683|2.359|149.4|
|4|on|23|1052236 / 1056752|43759|2.359|256.8|
|8|off|77|827100 / 838435|50754|46.133|174.1|
|8|on|74|1238909 / 1253691|54099|4.195|202.7|

The first placement path ran on every guest. The 8 CPU unobserved
AP call wait tail recurred. That guest saw 1516 runtime call attempts
and 252 wait stops. Unconfirmed halts were 20, 14, 41 and 24.

### Supervisor reply delivery, December 18

Same setup. Check, test (120 QEMU exits), five wake, nine demand and
two storage progress guests passed. All profiles exited 59 and
reported 19 policy recalls.

|vCPU|observer|drained replies|AP call attempts|local AP starts / slices|non-observer tickets|AP call wait p99 ms|64 replies ms|
|---:|:---|---:|---:|:---|---:|---:|---:|
|4|off|991|269|725666 / 729106|41201|38.769|159.7|
|4|on|931|248|746400 / 749789|41066|3.145|222.2|
|8|off|826|451|859446 / 866057|43935|48.681|159.3|
|8|on|838|478|967146 / 976710|46559|47.597|209.8|

The call histogram now covers a smaller and different subset of AP
calls. In the unobserved 8 CPU case the count fell from 1516 to 451.
The remaining attempts still experience long delays. Unconfirmed
halts were 42, 15, 31 and 38.

### Retirement and serial contention, December 18

[Hold investigation](../adr/0176-runtime-diagnostics.md) and
[intermediate samples](../measurements/176-contention.txt). Same host,
QEMU and local limit. The first run with a reserved transmit successor
and the repeat below used the same source. Check, test (425 passed on
host, one ignored, 120 QEMU exits), five wake, nine demand and two
storage progress guests passed. All four repeat profiles exited 59.

|vCPU|observer|local AP starts / slices|non-observer tickets|AP call attempts|AP wait p99 ms first / repeat|64 replies ms repeat|
|---:|:---|:---|---:|---:|:---|---:|
|4|off|661312 / 664680|41081|246|11.533 / 6.291|159.0|
|4|on|752173 / 755523|41032|231|5.759 / 4.717|244.6|
|8|off|813065 / 819679|43669|438|23.071 / 11.532|157.4|
|8|on|909764 / 919375|46540|456|7.339 / 12.584|203.5|

Unconfirmed halts were 28, 17, 43 and 32 on repeat. The longest
sampled hold with an AP caller waiting at release was 5.932 ms on
the unobserved 8 CPU repeat. HOLD includes sections without any
AP caller waiting. Its maximum was 272.999 ms on that guest.
No hard limit or elimination of contention has been established.

### Per-CPU runtime watch and deferred mailbox output, December 18

[Interval definitions and exclusions](../adr/0176-local-runtime-watch.md).
Apple M3 Pro, macOS arm64, QEMU 11.1.4 TCG x86_64, 256 MiB,
1280 workers, NOVA_LOCAL_SMP=1. Check, test (426 host tests passed,
one ignored, 120 QEMU exits), five wake, nine demand and two storage
progress guests passed. Panic exited 35. The main acceptance marker
was four retired tasks, replies 42 and 118, CPL=0 HLT=1 IF=0.
The largest reported kernel stack peak in the main suite was
186600 of 262144 bytes. The extra bulk report array is bounded, but
that observation alone cannot rule out deeper untested call chains.

|vCPU|observer|direct AP starts / slices|AP table-only transfers|local BSP ticks|non-observer tickets|AP attempts|AP wait p99 ms|maximum HOLD ms|
|---:|:---|:---|---:|---:|---:|---:|---:|---:|
|4|off|666896 / 670386|674696|740|41217|245|6.815|33.750|
|4|on|735677 / 739132|741231|1004|41207|221|7.339|51.725|
|8|off|764066 / 770565|804582|874|43659|400|20.970|15.828|
|8|on|931851 / 941376|963488|1139|46247|413|11.530|15.338|

The per-CPU assertions found no runtime attempts in the checked
local intervals. Every guest reported 19 policy recalls and exited
59. Unconfirmed HLT returns were 13, 10, 38 and 42. Aggregate wake
coverage passed. Direct starts include redispatch of the same task.
The AP call wait and HOLD histograms measure different populations.
Waiting can span multiple holds. The observed reduction in maximum
hold time is consistent with moving bulk serial output outside the
guard. The instrumented runs do not establish a production speedup.

#### Repeat on the same source

|vCPU|observer|direct AP starts / slices|AP table-only transfers|local BSP ticks|non-observer tickets|AP attempts|AP wait p99 ms|maximum HOLD ms|
|---:|:---|:---|---:|---:|---:|---:|---:|---:|
|4|off|665847 / 669382|677086|731|41161|224|6.815|16.588|
|4|on|733969 / 737425|739606|997|41187|249|5.242|32.763|
|8|off|772273 / 778665|807771|865|43525|413|18.878|15.995|
|8|on|909632 / 918981|947213|1111|46079|388|12.583|15.860|

All four exited 59 with no local runtime assertion failure.
Unconfirmed halts were 19, 24, 39 and 45. Policy recalls were
18, 19, 19 and 19. In the 8 CPU unobserved run 99.18% of AP
slices started directly. Total runtime tickets fell from 106010
at 8d03c34 to 43525 on this replay. Loads have different numbers
of retries. The earlier unobserved AP wait p99 of 3.666 ms was
lower, and the previous observer p99 of 46.120 ms was higher.
No improvement across all latency measures is claimed.

Shared transitions still include cross-CPU placement and stealing,
BSP selection with competitors, quota and guarantee settlement,
period and I/O retries, waiter registration, object lifecycle and
policy changes. A local pass does not close the physical release
gates or prove bounded latency for those transactions.
