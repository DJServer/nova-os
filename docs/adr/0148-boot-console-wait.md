# 0148 — Wait for input at the boot prompt

After IDT installation, arm the same 100 Hz BSP PIT used for task
execution before reading commands. The polling loop releases access to
the keyboard and serial devices before STI, HLT and CLI. The ring-zero
timer gate acknowledges IRQ0 without consulting a task context. A byte
arriving just before HLT may wait until the next timer tick. Mask the
timer before starting the program. Desktop autostart skips the prompt.

The serial probe counts returns from the wait instruction in the current
command loop. The counter is local to the BSP stack. It includes other
wake interrupts, so it measures neither pure PIT frequency nor energy.
The production console has no diagnostic command.
