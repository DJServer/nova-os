# 0005. Enter a private kernel address space

**Status.** Accepted.

**Decision.** Use frames from the bootstrap allocator to build a fresh four-level root. Limit the mapping to the linked image and enforce separate write and execute permissions. Initialize the kernel's GDT and IDT before moving to a kernel-owned stack and reloading CR3. Require hardware NX and supervisor write protection. Require PGE and PCID to be disabled at handoff so the reload discards loader translations.

**Consequences.** The new address space excludes the loader's direct map. Loader-owned frames stay reserved until reclamation has an explicit lifetime and mapping policy. CPU exceptions with a working stack report over COM1 and terminate. Later work covers mapping arbitrary frames, an emergency stack and privilege transitions.
