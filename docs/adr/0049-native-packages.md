# 0049. Define a native package and use it at boot

**Status.** Accepted.

**Decision.** Start with a bounded binary container containing a canonical name, a numeric version, an ABI identifier and one executable. Reuse the user ELF validator in the package reader. Let the host console builder extract a validated executable into the existing boot filesystem using the package name.

**Consequences.** Packages can be built reproducibly, inspected and tried in QEMU now. Adding persistent installation will require binary storage, launching from disk and an installed-package registry. Repository authentication, updates and dependency handling are later steps.
