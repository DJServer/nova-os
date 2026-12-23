# ADR 0177 — Shorten what the kernel lock holder does

## Evidence

Earlier M177 slices reduced how often dispatch takes RUNTIME. Hold time
per site shows a different cost. All numbers are QEMU TCG on one arm64
host and are in the [measurements](../measurements/177-holder-work.txt).

- About 60% of the four-CPU hold time in the lock profile was COM1 output,
  12,400 lines per run, mostly mailbox control and cancellation.
- With equal work, independent computation reaches about 6x on eight CPUs.
  Independent message exchange does not scale at all. RUNTIME was held 83%
  of the exchange time, almost all of it in served mailbox calls.
- Delivering one message built the mask of all serving APs by visiting
  every loan record of all 256 architectural CPU slots.
- Each served call reloaded CR3 under the lock, whether or not any object
  page had been unmapped, and then refilled the TLB while holding it.
- Most of the time to start 1280 workers is the supervisor waiting for
  replies behind workers that poll with yields. The latency grows with the
  number of pollers. The [FIFO receivers](0177-mailbox-receivers.md) cut
  that wait about tenfold. The exclusive profile keeps polling on purpose.

## Deferred serial output

A CPU that takes RUNTIME through `guard::Reporting` queues its formatted
lines in one 32 KiB ring in the HAL. The holder is the only producer,
because the kernel lock serializes holders. The CPU that owns the COM1
transmitter is the only consumer. Neither waits for the other.

- **Identity.** The ring accepts lines only from the CPU whose descriptor
  table address the guard published. Every CPU loads its own table. Other
  CPUs that print at that moment write directly.
- **Commit.** A line is published whole or not at all. If it does not fit,
  the holder writes directly, which first sends the ring. No line is lost.
- **Order.** Every direct write first sends what is queued, so a CPU's
  lines keep their order, and a queued line precedes later direct ones.
- **Progress.** The BSP sends the ring after it releases the lock. An AP
  sends at most 256 bytes, and only if COM1 is free, because a new holder
  may recall its task. A later release or any direct write sends the rest.
- **Failure.** A dead device drops the ring, as it dropped direct lines.
  A panic sends the ring first, within the existing transmit budget.

Lines printed under TABLE alone are still sent directly. Images without
the `smoke` feature no longer print sends, receives and waits. One such
line takes about 4 ms at 115200 baud. Lifecycle lines remain.

## Constant work per delivered message

Placement asks whether the task's home AP serves loans before it collects
the set of all serving APs. Scans of loan records stop after the last CPU
that has a bank. Startup publishes that bound before the AP can run a task.
The chosen CPU is the same as before.

## Lazy object flush on APs

[ADR 0119](0119-ap-object-calls.md) let the BSP skip a flush while the
count of unmapped object pages is unchanged. APs now follow the same rule
with one recorded count each. The AP reads the count under the lock that
covers its next reads, flushes if it moved and records the value it read
before the flush. The unmapping CPU clears the entry before it raises the
count. An unmap under another lock during the flush therefore forces the
next one. An equal count proves that everything cached since the last
flush is still mapped, which is the guarantee the unconditional reload gave.

## Limits

RUNTIME and TABLE still serialize unrelated mailboxes. Exchange is faster
but does not scale, so D07 stays open and M180 has a direct measurement.
Page scrubbing and teardown remain under the lock. No hardware was tested.
