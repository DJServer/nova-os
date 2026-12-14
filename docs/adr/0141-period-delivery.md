# 0141 — Check completed work at period boundaries

Accepted for emulation. Run `cargo xtask test-periods` as a separate CI gate.
Only the period-probe kernel and user image use private task operation 93.
Only the CPU or I/O supervisor may arm an observation, with a readable
domain capability and absolute nanosecond bounds. Two runtime-owned samples
cover independent sibling writers. Check the domain generation again when
recording service. Reading the result consumes the sample.

Under the runtime lock, just before rolling both ledgers, include every
period wholly contained in the application window, including zero service.
Keep independent minima and maximum elapsed period length. CPU counters
measure releases charged to the subtree. A concurrent release can land on
either side of rollover. Device request and sector charges include failed
attempts. Count successful VFS write bytes only for the observed leaf,
in the same critical section as physical settlement. The tested 512-byte
writes use write-through storage. These observations cannot certify power
loss behavior. No instrumentation operation exists in the release build.

Reject gaps of 200 ms or longer. The 1.5 s CPU window requires at least ten
full periods and the entire nominal 70 or 140 ms in each. Four additional
runnable workers replace the retired checksum workers before this window,
while the original spinners continue. This measures delivered aggregate
service with sufficient parallelism. The original fixed-work checks remain.

Each 800 ms disk window needs at least five full periods. Require the
calibrated victim and both sibling writers to meet request and sector
guarantees and deliver at least 512 bytes per guaranteed request.
Warm-up sibling windows also count. Keep the parent limits at four calls
and 256 sectors and each child reservation at two calls and 64 sectors.

On the M139 host the original 128-entry direct-mapped cache allowed a
sibling minimum of one request, 104 sectors and 512 bytes despite an
aggregate rate of two requests. The 512-entry cache held the working set
in this run. Both siblings reached minima of two requests, 96 sectors
and 1,024 bytes. This costs 192 KiB of additional static sector payload
plus tags. The BSP still owns a single write-through cache. A larger or
conflicting working set can consume more metadata I/O. Admission of sectors
does not guarantee arbitrary transactions will fit.

A subsequent wall-clock run saw the unprotected mixed workload drop to
10 requests after calibration at 29, with the protected victim receiving
5 of 10 promised requests. Another saw only one write in a sibling setup
period. Preserve these as failed wall-clock observations. Allow 400 ms
before each measurement for the writers to open their files. Run the
single-vCPU disk test with QEMU icount shift 2, alignment and sleep off,
to advance guest time with execution rather than host scheduling pauses.
This is a functional service test in virtual time. It cannot establish a
wall-clock throughput floor. CPU isolation tests retain their usual clock.
