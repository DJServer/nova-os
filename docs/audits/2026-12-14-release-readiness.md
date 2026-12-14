# NovaOS release readiness review — 14 December 2026

Baseline 3ada203. Focused source and evidence review of console idle behavior,
M139 scheduling, storage, scale and packaging. This is not an independent
security sign-off. See the [M139 record](../milestones/139-local-verification.md)
for prior results. Only the manual sessions and focused tests below were
repeated for this review.

## Reproduce the manual check

From the workspace root on the M139 Apple Silicon host with QEMU 11.1.4,
run `cargo xtask console`. Use the serial terminal. No disk or network
attachment is required. Enter one command per prompt.

```text
nova> version
Version: NovaOS 0.1.0 x86_64
nova> run shell
nova$ ls
nova$ run hello.elf
Hello from a RAM filesystem program!
nova$ exit
nova> halt
Halting NovaOS.
```

Press Ctrl-A, release, then X to close QEMU. Both manual sessions exited 0.
The first reported CPL 3 and status 0 for the child and reclaimed six frames.
The second sent no input for five host seconds between starting the shell
and requesting exit. Three tests passed with
`cargo test --locked -p xtask console::`. The M139 full suite was not rerun.

## Findings ordered by release impact

### R1 — Incomplete time coverage can pass the period check (high, source review)

[Sampling](../../kernel/src/tasks/domains/periods.rs) drops periods crossing
either edge. [Verification](../../tools/xtask/src/console/periods.rs) accepts
ten CPU or five disk periods if the longest included one is below 200 ms.
An extended boundary interval can disappear, and 140 ms served over a
190 ms period meets the nominal CPU check despite a much lower time rate.
This is an evidence gap. No such stall was measured in this review.

Record scheduled and actual edges, period IDs, skipped time, total coverage
and service debt. Test delayed starts, delayed final rolls, and a missing
middle period. Publish nominal budget and elapsed-time rate separately.
Also compare total service with a utilization baseline. The [weight
predicate](../../tools/xtask/src/console/cpu.rs) accepts 1 and 3 microseconds
over two seconds, despite negligible progress by both groups.

### R2 — CPU snapshot and reset need a conservation test (high, hypothesis)

[CPU charges](../../kernel/src/cputime.rs) use per-ancestor atomic additions.
The probe reads the counter before a separate zeroing pass. A concurrent
release between read and clear could miss both snapshots if that path is
not serialized. Inspect both [charge sites](../../kernel/src/paging.rs)
and prove their ordering before changing synchronization. No lost cycles
were demonstrated. Compare cumulative releases, rolled periods and live
remainder at quiescence under forced boundary interleavings on 1/4/16 CPUs.
Verify parent and child attribution separately.

### R3 — Disk service depends on the clock and workload (high, prior failure)

The [disk runner](../../tools/xtask/src/console/io.rs) always enables icount.
The earlier wall-clock miss remains in the [log](../measurements/139-local.txt).
The test now measures virtual-time service on one CPU. Its 512-byte writers
do not cover cold metadata, flush tails, multi-CPU rollover during I/O or
a working set larger than the 512-sector cache. [Settlement](../../kernel/src/tasks/diskio.rs)
counts completed bytes only when sectors moved. That matches this write-through
scenario. Any future deferred writes need separate acceptance and persistence
counters. Keep the deterministic check and restore an explicit wall-clock
lane with separate results, per-request latency and reboot readback.

### R4 — Live population and scheduling scale differ (high, confirmed scope)

The [scale runner](../../tools/xtask/src/console/tenants.rs) boots one vCPU.
The [worker](../../user/src/domains/task_scale.rs) acknowledges once and
then waits or yields. The supervisor assumes sequential IDs beginning at 2.
[Object ranges](../../abi/src/objects.rs) still cap task slots at 1,280,
mailboxes and buffers at 512 each. The 1,024-child result proves simultaneous
lifetime and cleanup. Repeat with sparse IDs, churn and periodic progress by
each tenant on 4 and 16 CPUs. Track fairness, allocation failure and teardown
latency separately. Preserve bounded, charged allocation as tables grow.

### R5 — Idle shell consumes its charged CPU (medium, reproduced)

The second run charged 4,974,907 of 4,980,218 guest microseconds (99.89%)
and reported one period rolled. This is guest accounting, not host CPU
utilization. [Shell input](../../kernel/src/tasks/children.rs#L696) requires
the caller to be alone. [Console input](../../kernel/src/console.rs) polls
keyboard and serial in a spin loop. No neighbor starvation is inferred.
Introduce an interrupt-backed wait with an atomic ready check, bounded
fallback for polling-only devices and a wakeup test for both input sources.
Compare 30-second quiet sessions, input latency and missed characters.

### R6 — Release artifact and probe evidence differ (high, confirmed scope)

The ordinary archive validates the prototype demo. The additional tests
use separate images and some use private operation 93. Reproducibility
alone cannot demonstrate the shipped tenant path. Record per-image feature
sets and hashes. Boot the intended server artifact through the public
manager interface, replay the lifecycle without probe calls and independently
verify persisted state. Keep the [existing release gates](../ROADMAP-TENANT-ISOLATION.md)
open until evidence and independent review are available.
