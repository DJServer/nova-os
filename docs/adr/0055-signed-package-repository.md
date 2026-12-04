# 0055. Verify a signed repository before staging packages

**Status.** Accepted.

**Decision.** Sign a deterministic index of package names, versions, byte lengths and SHA-256 hashes. Use Ed25519 and an explicitly trusted publisher key. Verify the index before parsing it, and check the exact package bytes and manifest before staging.

**Consequences.** NovaOS tools can stage authenticated packages from a local directory. The guest's installation ABI and disk format keep their existing semantics. Repository transport, trusted-key provisioning for the guest, and index freshness remain separate work.
