# 0054. Record and validate local package dependencies

**Status.** Accepted.

**Decision.** Allow up to two named minimum-version requirements per package. Store these requirements with the registered package so the existing atomic registry write covers the entire dependency graph. Keep the existing package and registry formats readable.

**Consequences.** A package transaction rejects unsatisfied dependencies and cycles. The shell can load a larger text segment using the existing extended linker layout. Dependencies are installed from local files before the package that needs them. Automatic retrieval is a later milestone.
