# 0020. Launch a standalone ELF from the console

**Status.** Accepted.

**Decision.** Add `hello.elf` to the console image as a second Limine module. Validate it and prepare its own text frame. Start it in a single task slot when the operator enters `run hello`. Give that workload a byte-oriented console gate and deny the paired service operations to it.

**Consequences.** The loader and retirement path are shared with the task demo. Each invocation gets fresh data and stack contents and relinquishes its private frames on exit. An invalid hello image leaves the task demo and console usable. Program selection is still a fixed list of names supplied in the boot image.
