# 0015. Preempt the two user tasks on PIT interrupts

**Status.** Accepted.

**Decision.** Use IRQ0 from the q35 PIT and legacy PIC as a periodic source on the bootstrap CPU. Deliver IRQ0 through a ring-zero interrupt gate, with IF enabled only in user frames. An asynchronous service start places its initial user frame in a ready slot. Each tick saves the running frame and switches to the other task when its slot holds a runnable frame. Keep the existing blocking service operation and share task retirement across both modes.

**Consequences.** The two tasks alternate with distinct CR3 values, and one runnable task continues across ticks. A task's saved frame cannot be rescheduled after its address space is retired. User floating-point and SIMD register access traps until the kernel supports saving that state. The scheduler is limited to one CPU and two task slots. See the [Intel architecture manuals](https://www.intel.com/content/www/us/en/developer/articles/technical/intel-sdm.html).
