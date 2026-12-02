# 0019. Return to the console after retiring the demo

**Status.** Accepted.

**Decision.** Give each run exclusive ownership of its task runtime. After the last task retires, mask IRQ0 and transfer the allocator, scratch window and user text template to a fresh bootstrap stack entry. Reset IPC connections at the start of the next run before publishing any task.

**Consequences.** The console can start the demo again after normal completion or a task fault. The trampoline abandons the previous stack frames, and every subsequent run can reuse all 24 private frames from retirement. The ordinary release image retains its terminal halt after the demo.
