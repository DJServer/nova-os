# 0001. Adopt a capability-oriented microkernel architecture

**Status** Accepted for the project direction.

**Context.** The project aims to isolate drivers and services and to recover from failures within individual protection domains. Privileged code is expensive to audit.

**Decision.** Keep the mechanisms for isolation, execution and controlled communication in the kernel. Place service policy in isolated processes as those mechanisms become available. Genesis implements only the preconditions for observing and testing boot. COM1 is a bounded, early diagnostic facility.

**Consequences.** Future drivers need IPC and capability mediation before they can move outside the kernel. Cross-domain communication cost must be measured. Genesis demonstrates boot and diagnostics; isolation and fault containment remain future acceptance criteria.
