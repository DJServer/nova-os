# 0046. Map the boot framebuffer in the kernel root

**Status.** Accepted.

**Decision.** Copy the first supported Limine framebuffer descriptor before changing CR3. Accept packed 32-bit RGB with distinct eight-bit channels and a validated row pitch and extent. Bound the span to 32 MiB. Translate the address using the handoff HHDM offset and verify that the bytes belong to a framebuffer memory-map region.

Map only the covering pages in a dedicated supervisor-only, writable, NX and uncacheable window. The BSP draws the start screen through volatile writes after switching to the kernel root. The validated layout uses the firmware's channel order and pitch. COM1 remains available on every boot, including firmware without a supported framebuffer.

**Consequences.** QEMU can show and capture the start screen during an ordinary boot. The kernel does not retain Limine's pointer or take the device memory from its physical frame allocator. Keyboard input and console rendering will use later stages.

[Limine framebuffer and paging handoff](https://github.com/limine-bootloader/limine-protocol/blob/trunk/PROTOCOL.md#framebuffer-feature)
