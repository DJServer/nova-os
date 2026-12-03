# 0031. Build user page tables from ELF segment addresses

**Status.** Accepted.

**Decision.** Validate one to eight page-aligned PT_LOAD segments independently within the lower 4 GiB. Reserve the existing stack and guard, reject overlap, and apply one 64-page load budget including zero-fill. Allow read-only, executable and writable permissions, with writable pages always NX. Share immutable pages across launches. Allocate the private data, stack and all required page-table frames as a batch. Emit NOVA-RF2 with 32-bit file lengths and retain the NOVA-RF1 reader.

**Consequences.** Legacy ELF images keep their addresses and task ABI. Sparse segments can use separate leaf tables and directories without allocating intervening pages. The kernel reclaims the exact private frame set on termination. The loader retains fixed-address static linking and a bounded per-image resource budget.
