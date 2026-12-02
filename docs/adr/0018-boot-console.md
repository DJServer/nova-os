# 0018. Add an opt-in COM1 boot console

**Status.** Accepted.

**Decision.** Add a diagnostic command loop to the bootstrap kernel behind the serial-console feature. HAL owns UART input and output. The command loop uses a fixed buffer, provides version and memory information and lets the operator choose whether to start the task demo or halt.

**Consequences.** The console polls COM1 on the bootstrap CPU before launching tasks. Demo launch transfers control to the existing scheduler. The ordinary image continues to start the demo automatically. The command loop is separate from a future scheduled terminal service. See [QEMU character devices](https://www.qemu.org/docs/master/system/invocation.html).
