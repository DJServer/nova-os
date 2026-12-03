# 0047. Share the command console between COM1 and the framebuffer

**Status.** Accepted.

**Decision.** Configure the QEMU PC's first i8042 port for polled PS/2 keyboard input with set 2 translation. Decode its translated scan codes to US ASCII. Poll the keyboard and COM1 through the existing command readers and preserve their input permissions. Controller waits are bounded so COM1 remains usable when the keyboard cannot be initialized.

The BSP owns one framebuffer text viewport and one keyboard decoder. Boot-console output and bytes from the existing user console gate are mirrored. Scheduler and fault diagnostics continue on COM1. A bounded viewport wraps and scrolls text, using a small in-tree bitmap font. Console access runs with interrupts masked and never nests.

**Consequences.** The QEMU window can drive both boot commands and the user shell. Headless use continues over COM1. The interface uses ASCII and the standard PC keyboard model targeted by QEMU. Other keyboard hardware and input layouts require separate support.

[QEMU monitor keyboard commands](https://www.qemu.org/docs/master/system/monitor.html#commands)
