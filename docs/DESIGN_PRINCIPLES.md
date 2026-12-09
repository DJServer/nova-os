# Design principles

Status: accepted design direction; implementation and release acceptance remain governed by the current roadmap and ADRs. See [Vision](VISION.md) and [Tenant Isolation Preview](ROADMAP-TENANT-ISOLATION.md).

## 1. Explicit authority and minimal trusted computing base
Default deny. Every resource access requires an explicit, scoped capability or documented trusted bootstrap authority. Enforce delegation, lifetime, revocation and cross-domain isolation. Minimize privileged code; isolate drivers and services where feasible, including DMA isolation when hardware supports it. Keep unsafe Rust small, audited and justified. Threat-model trust boundaries and test malicious callers, stale handles, malformed data and exhaustion. Do not describe Rust or a microkernel as a guarantee of security.

## 2. Resource ownership and predictable isolation
Charge memory, CPU, disk capacity and I/O, kernel objects and shared resources to documented domains. Guarantees and limits must have explicit semantics, including contention, admission, reclaim, accounting and failure paths. An adversarial tenant must not consume resources assigned to another domain or the kernel. Measure isolation under simultaneous competing workloads; preserve the current hosting acceptance criteria.

## 3. Fault containment and recovery
Prefer restartable, least-privilege user services. Define ownership of durable state, restart policy, reconnect/rebind semantics and dependency failure behavior. Apply backoff and bounded recovery; do not hide data loss or retry indefinitely. Test service faults and resource reclamation while unrelated domains continue. Kernel failure recovery is a separate requirement.

## 4. Transactional, verifiable state
Use explicit commit boundaries, integrity checks and recovery procedures for critical state. Design signed updates with atomic activation, boot health checks and rollback; protect against unauthorized downgrade and preserve data-schema compatibility. Authenticate package provenance with independently trusted keys, expiry and revocation policies. Pin dependencies, record build inputs and work toward reproducible builds. Test power loss, corruption, interrupted updates and failed boots.

## 5. Optional AI, human control and privacy
Nova Intelligence Engine is a proposed unprivileged service, not a kernel dependency. The OS must boot, operate and recover with AI disabled or disconnected. Provide typed, versioned, capability-checked interfaces for diagnostics and automation; separate read, propose and execute authority. Treat model output and retrieved data as untrusted. Require explicit approval for high-impact or destructive changes, enforce tenant scopes, resource budgets and audit actions without logging unnecessary secrets. Prefer local execution; external inference and data disclosure require opt-in and scoped authorization. No mandatory telemetry. Audit records need access controls, retention limits and tenant confidentiality.

## 6. Measured performance and scalability
Measure rather than infer speed from language or architecture. Record hardware, firmware, build flags, workload, sample counts, distributions and baselines. Track boot, idle resource use, IPC, scheduler latency, memory allocation, I/O throughput, contention and fault recovery. Treat desktop budgets in the vision as aspirational; server guarantees take priority. Avoid optimizations that weaken isolation or correctness.

## 7. Stable contracts and independent ecosystem
Version system calls, capability semantics, disk formats and application ABI; provide explicit compatibility and migration policy. Keep native ELF/NPKG as the baseline. Research WASM, Linux ABI/POSIX and Win32 compatibility as isolated, separately tested layers. Never grant compatibility runtimes authority beyond their policy. Prefer documented, reproducible tooling and isolated developer environments. Keep hardware support behind documented HAL and driver contracts; validate on physical hardware before making support claims.

## 8. Evidence-driven delivery
Prioritize the existing tenant isolation roadmap, then safe storage, kernel scalability, hardware support and product interfaces as required. Desktop, AI and distributed-execution research must not silently expand release scope. Record new architectural decisions in ADRs; specify invariants, alternatives, threat model, migration and acceptance tests. Require regression tests and review for changes to trust boundaries or resource accounting. Report failed or unrun tests explicitly. No feature or performance claim is accepted solely on the basis of documentation or generated code.

## 9. Engineering workflow
Use small reviewable changes and explicit subsystem ownership. Coordinate ABI and shared interfaces before parallel implementation. Keep source, specifications, tests and roadmap aligned. Preserve user and operator control, accessibility and offline operation. Deviations from these principles require a documented ADR with rationale and migration or mitigation plan.
