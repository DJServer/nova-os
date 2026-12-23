# M180 — Independent IPC

**In progress.** Started before M178 and M179 on the evidence of
[equal work](../measurements/177-holder-work.txt): exchange between
unrelated pairs of tasks did not gain from more CPUs.

## Endpoints and local waits

[Decision](../adr/0180-ipc-endpoints.md) and
[measurements](../measurements/180-ipc-endpoints.txt). A worker can wait on a
mailbox and be answered without RUNTIME, and each mailbox has its own lock
among 64. The fixed-work guest now also destroys half of its pairs during
an exchange and requires the other pairs to finish in order.

### Failed runs

- The first version stopped a four-vCPU guest in the second exchange round.
  An AP slept beside queued work. The host model of the wake protocol finds
  the same trace without the owner's recheck.
- Parked loans first counted as load of their AP. The BSP then took no
  part in the computation on two vCPUs (237 ms instead of 170 ms).
- Destroying pairs during an exchange panicked the guest in
  `WaitQueue::unlink`. The BSP broke a wait that had just been answered.
- One `test-periods` run and one desktop run of an older revision failed
  while five guests shared the host. The first missed 15 writes in a
  window, the second a resize report. Both passed on the final kernel,
  `test-periods` without other guests. The cause was not isolated.
- One of the before/after trials failed on one vCPU in the new race phase.
  A worker whose peer was destroyed first had already exited with an error,
  and the guest expected to cancel it. The guest now accepts either end.
- `profile-lock` rejected 59 runtime attempts for 237 calls. Its formula
  did not know the 191 waits served without RUNTIME. It now subtracts them.
  The kernel did not change for these two.

### Checks

Apple M3 Pro, QEMU 11.1.4 TCG, NOVA_LOCAL_SMP=1. `xtask check` and all
parts of `xtask test` passed. The parts ran as three processes and booted
121 guests. The last four tasks retired with replies 42 and 118, CPL=0
HLT=1 IF=0. `test-tenants`, `test-cpu-isolation`, `test-server`,
`test-periods`, `test-home-wake` and `test-wait-queue` passed as well.
After the two test corrections, `check` and `profile-lock` passed again and
`test-fixed-work` passed six times in a row, 24 guests with the race phase.
In three of them a worker lost its peer first and exited with an error.

## Small machines

The loss on one and two vCPUs is
[removed](../adr/0180-ipc-endpoints.md#small-machines). See the
[measurements](../measurements/180-small-machines.txt).
Median exchange fell from 94 to 77 ms on one vCPU and from 112 to 86 ms on
two, below the 88 and 104 ms of the shared table. Four and eight vCPUs took
42 and 38 ms.

`xtask check`, all parts of `xtask test` (121 guests), `test-tenants`,
`test-cpu-isolation`, `test-server`, `test-periods`, `test-home-wake`,
`test-wait-queue`, `profile-lock` and `test-fixed-work` passed.

## Task ranking

Weight comparisons made most lookups of task records. A pick now
[reads each candidate once](../adr/0124-cpu-weights.md#ranking-by-one-reading),
and placement looks a record up once. Kernel instructions of the fixed-work
guest fell by 22% on one and two vCPUs. Median exchange fell from 77 to
72 ms on one vCPU and from 85 to 78 ms on two. The changes on four and eight
are within the spread of the trials. See the
[measurements](../measurements/180-task-ranking.txt). The same checks as
for small machines passed, and `test-fixed-work` guests ran 16 times.

### Open

- Waiter groups, reserved or limited payers and tasks on the BSP still use
  RUNTIME. D07 stays open for them and for close under contention.
- D19 was not measured.

## Hardware image

[An image](../adr/0180-hardware-image.md) runs the fixed-work program on
physical x86-64 machines. QEMU guests without COM1 and PS/2 booted it from a
USB stick, one with two threads per core and 2 of 8 CPUs in use, one with
12 GiB of memory. With the PIT disabled, the CPUID frequency injected and
the APIC timer slowed 8 times, the program completed. Without any clock, and
with an injected panic, the screen named the failure.

The first version drew its failure banner for ordinary user exits, because
they share the kernel's exception entry. Screenshots showed it, the serial
log did not. The banner now follows the check for user mode.

### Not done

- The image has not run on a physical machine.

`xtask check`, all parts of `xtask test`, `test-tenants`,
`test-cpu-isolation`, `test-server`, `test-periods`, `test-home-wake`,
`test-wait-queue`, `profile-lock`, `test-fixed-work` and
`test-fixed-work-image` passed on the kernel of this change, in QEMU 11.1.4
TCG on an Apple M3 Pro with NOVA_LOCAL_SMP=1.
