# 0041. Store the saved directory in multi-sector snapshots

**Status.** Accepted.

**Decision.** Add two four-sector NOVA-FS3 slots while continuing to read the original fixed and packed single-sector slots. Store files in packed form in memory as well as on disk. Select the newest checksum-valid generation across layouts. Commit to the other wide slot by clearing its header, flushing its payload, then publishing and flushing its header.

**Consequences.** The directory can hold 16 entries and files of up to 1536 bytes within a shared 2027-byte budget. The first write on a legacy disk migrates the data without writing its legacy sectors. Interrupted or corrupted writes can recover the preceding valid snapshot. The Rust cat example keeps its full-sized output buffer on the heap to fit the existing 4 KiB user stack.
