# 0045. Store file data outside the catalog

**Status.** Accepted.

**Decision.** Give each alternating snapshot a one-sector catalog and its own twelve data sectors. Verify both checksums before exposing a catalog. Flush the new catalog after all its payload sectors. Keep the earlier formats readable and migrate on the first successful file update.

**Consequences.** A saved file can use up to 4096 bytes within a 6144-byte shared budget. Applications can use existing range operations to work beyond the legacy whole-file packet limit. The format copies the committed file set to the alternate slot on each mutation.
