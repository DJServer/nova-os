# 0053. Update packages by switching the registry entry

**Status.** Accepted.

**Decision.** An update validates a separately staged package and replaces the installed entry only when its manifest name matches and its numerical version is strictly greater. Commit one alternate registry sector after validating the package and its persisted data.

**Consequences.** The current source and the previous source of a still-installed package remain protected while their snapshots are recoverable. A later registry write can reclaim the previous snapshot and release its source name for reuse. The update uses a separate binary slot, so it needs staging capacity before it can commit.
