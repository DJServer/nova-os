# 0022. Spawn and wait from user mode

**Status.** Accepted.

**Decision.** Give one launcher task permission to start the validated hello image from the current boot. The launcher requests a child through vector 0x84 and receives an ID distinct from previous children in its session. The child has a private address space and the hello program's console permission. Reuse the existing run queue, trap context and frame retirement path.

**Consequences.** The launcher can have one child outstanding. Wait returns completion once, with a separate result for exit or fault. Completed children release their frames before the parent receives the result. The console remains the initial entry point and the boot image supplies the executable catalog. General executable loading and an independent service supervisor are later milestones.
