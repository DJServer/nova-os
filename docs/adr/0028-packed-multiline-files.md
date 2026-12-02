# 0028. Store multiline text in packed directory snapshots

**Status.** Accepted.

**Decision.** Keep the two directory sectors and encode new snapshots with length-prefixed names and text. Use the existing write path to append LF and one printable line. Validate the prospective packed size before replacing a file. Read the legacy fixed-size snapshot alongside the new format and select the latest valid generation.

**Consequences.** Files can grow across shell commands within one sector's shared capacity. Opening a Milestone 026 disk keeps its files readable. The next mutation writes a version 2 snapshot while the other sector retains its previous version. Damage to the new snapshot can therefore recover the older legacy contents.
