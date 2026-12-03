# 0050. Store binaries in independent disk extents

**Status.** Accepted.

**Decision.** Reserve four named slots beyond the existing text area. Each slot has two fixed payload banks, with a sector-sized header and a checksum per copy. Publish an alternate header only after writing and flushing its data. The kernel can verify a binary using one sector of payload scratch space.

**Consequences.** The existing 1 MiB disk can be extended to 4 MiB without rewriting its earlier records. Host tools can put package files into the binary area and the boot console can verify them. Fixed extents keep the initial recovery model bounded and place a four-file limit on this format. A later milestone can load executables from these extents.
