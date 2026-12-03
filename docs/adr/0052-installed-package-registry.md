# 0052. Register local packages on disk

**Status.** Accepted.

**Decision.** Publish installed-package metadata in alternating checksummed sectors. An entry references the existing staged package by filename, length and checksum. Validate its manifest before registering it, and pin that binary while registered. A registered launch verifies the manifest and recorded data before reaching the task loader.

**Consequences.** Installation and removal each commit one registry sector. Removing a package leaves the staged input file available and allows replacing it. The registry can recover the previous snapshot without restoring a separate executable copy. Version replacement, package dependencies, network retrieval and signatures are later work.
