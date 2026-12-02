# 0014. Load the demonstration executable from a Limine module

**Status.** Accepted.

**Decision.** Build and package the demonstration program as a separate user ELF. Copy the bounded Limine module before switching roots. Validate a static ELF64 format with one RX text page, one RW data page and an entry inside file-backed text. Create the mappings through the bootstrap scratch window. Share the text frame for the lifetime of the demo and populate data from the file separately in each task.

**Consequences.** Both tasks and the replacement service enter the address supplied in the ELF header. Writable data and the stack belong to each task and are scrubbed on retirement. BSS begins zeroed on every launch. A malformed file is rejected before any task is created. Both demo roles still come from the same executable, and the accepted layout uses fixed virtual addresses.
