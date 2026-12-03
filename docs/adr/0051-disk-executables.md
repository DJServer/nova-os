# 0051. Launch validated executables from the data disk

**Status.** Accepted.

**Decision.** Add a shell-only disk spawn operation. Validate the byte packet on the caller's stack and the binary snapshot on disk. The BSP borrows one bounded kernel scratch buffer while parsing the ELF or package. The existing page-table builder installs the ELF's segments and copies the argument block into the child stack.

Disk executables own their code and read-only frames, as well as writable pages and page tables. Reserve the existing heap range separately in the task's ownership array. Drop the temporary template after transferring its frames. Retire and scrub all child frames on exit or fault.

**Consequences.** The command `run-disk` starts programs from an attached data disk with the usual task permissions. The boot RAM filesystem stays independent. Package installation and registration are separate operations planned for the next stage.
