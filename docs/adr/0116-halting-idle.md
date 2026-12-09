# ADR 0116 — A halting idle BSP woken by APs

[ADR 0115](0115-bsp-idle.md) let the BSP idle beside lent tasks, but it spun with interrupts masked. A spinning BSP burns its CPU and delays its PIT tick until it runs a task again. CPU time accounting (item 8) also needs idle time to be a state with its own ticks, not a stretch hidden inside a system call. This milestone makes the idle BSP halt. The PIT and the APs wake it.

## Halting

When the idle loop of ADR 0115 finds that tasks are lent and nothing is queued, it proceeds in four steps:

1. It marks the BSP idle and issues a sequentially consistent fence.
2. It looks at the run queue once more.
3. If the queue is empty, it runs `STI; HLT; CLI`. The one-instruction shadow of STI delays a pending interrupt until HLT, so an interrupt that arrived before the halt still ends it.
4. It clears the mark and checks the runtime under the kernel lock again.

Every wake leads to that check under the lock. The check also notices that the last lent task parked instead of queuing.

The BSP still idles inside the gate of the call that stopped its task, on the bootstrap root.

## What wakes the BSP

**The PIT.** IRQ0 now also arrives in ring zero. The timer stub tests the saved CS. A ring-zero tick goes to a separate handler, which acknowledges the PIC and counts the tick, and the stub returns with the saved registers only. A ring-three tick takes the user path as before. Only IRQ0 is unmasked on the PIC.

**The APs.** After an AP releases the kernel lock having returned a task (`settle_loan`) or served a call, it issues a fence and reads the idle mark. If the mark is set, the AP sends the BSP a fixed IPI at the AP wake vector (0xf0).

The two fences close the race between the BSP's last look and an AP that queues a task. Either the BSP sees the queued task, or the AP sees the mark and sends the wake. A wake that arrives before the halt stays pending and ends the halt.

A parked task leaves the queue unchanged, so this argument does not cover it. When an AP parks the last lent task just before the BSP sets its mark, the BSP may sleep until the next PIT tick, 10 ms at most.

## The BSP's local APIC

The BSP's local APIC used to be software-enabled only while it sent IPIs. Now `loans::enable` sets it up to receive them when lending starts:

- It records the BSP's APIC ID for the APs.
- It enables the APIC with the spurious vector and sets the task priority to 0.
- It masks the APIC timer.
- It sets LINT0 to ExtINT, unmasked.

LINT0 keeps the legacy PIC reaching the BSP in virtual-wire mode. With the APIC enabled, a masked LINT0 would stop the PIT.

The BSP's IDT grows to 256 gates. Two new gates handle the APIC vectors:

- **Wake (0xf0).** The gate acknowledges the APIC and counts the wake. A wake can also arrive in ring three, after the BSP woke for another reason and went on to run a task. The gate only acknowledges, so the task goes on.
- **Spurious (0xff).** The gate returns at once.

## Counting

The loan report adds `woken W times by APs and T times by the PIT`. The four-vCPU domain harness requires that the BSP idled, that APs served mailbox waits, and that APs woke the BSP more often than the PIT did while it idled.

## Results

QEMU TCG on a macOS arm64 host, four vCPUs. In the domain guest of the full test run, the BSP idled 9 times. APs woke it 10 times and the PIT twice. The tenant guest never idled.

## Consequences

- The idle BSP no longer burns its CPU, and its idle ticks are counted separately from task time, ready for item 8.
- APs read one shared flag after each return or served call, and send an IPI only while the BSP idles.
- The BSP still idles inside a system-call gate on the stopped task's kernel stack. A separate idle context remains, as do per-CPU queues and the calls that still execute on the BSP.
