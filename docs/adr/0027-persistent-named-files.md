# 0027. Store a bounded directory on the data disk

**Status.** Accepted.

**Decision.** Use sectors 3 and 4 for alternating snapshots of a flat directory of up to four short text files. Keep the existing disk version and the note records in sectors 1 and 2. Update the directory through the shell's existing register-only storage gate. Validate names, payloads and checksum before accepting a snapshot.

**Consequences.** A disk from Milestone 025 opens with its saved note and an empty file directory. File creation, replacement and removal commit one snapshot while retaining the preceding version in the other sector. The shell exposes the directory separately from the boot RAM filesystem.
