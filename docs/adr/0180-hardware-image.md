# Hardware image: fixed work on physical machines

Status: accepted. Checked in QEMU only. No physical machine has run it yet.

## Problem

Every fixed-work figure so far comes from QEMU TCG. The `fixed-work` image
cannot run elsewhere. It waits for a command on COM1 or PS/2, reports on
COM1 and ends by writing to QEMU's exit port. Its kernel also takes three
things from QEMU that physical machines often lack: a UART, a running PIT
and a 1 GHz APIC clock.

## Decision

`cargo xtask fixed-work-image` builds `fixed-work-hardware.img` from the
kernel feature `hardware` and the user feature `fixed-work`. Other images
keep their behavior. The feature changes the following.

- **Start.** The loader menu passes `fixed-work` and `cpus=N`. The console
  starts the program without input, prints the results and halts.
- **CPU count.** The boot adapter keeps the bootstrap CPU and N-1 others,
  one thread per core first (`choose_cpus`). The rest halt with interrupts
  masked. In the loader they would spin and take power and core resources
  from the measured CPUs.
- **Output.** The screen shows the boot log, then the results. COM1 is used
  only if its scratch register answers and its transmitter drains. A panic
  or kernel fault draws a red banner through its own mapping of the screen,
  without a lock or the console's state.
- **Clock.** The TSC is calibrated against the PIT. If the PIT does not
  finish, or differs from CPUID leaves 0x15 and 0x16 by more than 2%, CPUID
  gives the frequency. Without either the image reports the failure.
- **Tick.** The BSP takes its 100 Hz tick from its local APIC on the PIT's
  vector. Firmware can stop the PIT or give IRQ0 to the HPET.
- **Slices.** The APIC timer is measured against the TSC before any AP
  starts. The kernel's constants assume 1 GHz divided by 16, so a 100 MHz
  clock would have made 4 ms slices last 40 ms.
- **Devices.** The image does not probe disks, network or the PS/2
  controller. It reads and writes no storage after the loader.
- **Paging.** CR4.PGE and CR4.PCIDE are cleared if firmware left them set.

The disk is one FAT32 EFI system partition in an MBR.

## Ownership

The BSP owns the screen. Before any other CPU runs it records the layout
and publishes the base. The boot log reaches the console through a copy of
COM1's output under the transmit lock, and stops before the first task. The
banner is the only exception: any failing CPU may draw it, and a race can
only garble the picture. The tick selection and the APIC rate are written
once by the BSP before it releases an AP. There is no new lock edge.

## Limits

- UEFI on x86-64 only, with Secure Boot off.
- The figures of this image are not comparable to `test-fixed-work`. It has
  no probe features, and its tick comes from another timer.
- On hybrid processors, CPUs are chosen by APIC ID without regard to core
  type. Record the model with the result.
- The kernel does not set a power policy. Turbo and thermal limits change
  the clock with the number of busy cores, which limits compute scaling.
- A CPU list that differs between the loader and ACPI leaves one CPU in
  use. The screen shows `CPUs: 1 of N in use`.
- CPUID frequency selection and the CR4 change were not exercised by real
  firmware. The first has a host test and an injected failure.
