# Vision

NovaOS is a server operating system for hosting. Its purpose is to run the workloads of many hosting clients, tenants, on one machine. The provider controls the resources each tenant receives, and tenants are isolated from each other as strictly as the hardware allows. Each tenant runs in its own resource domain with guarantees, limits or both on CPU time, memory, disk space and disk I/O. A guarantee holds whatever the other tenants do, a limit is never exceeded, and capacity that guarantees leave unused is shared rather than wasted. [ADR 0093](adr/0093-tenant-resource-model.md) defines the model, [ADR 0098](adr/0098-target-server-profile.md) the server class it is built for, and the [Tenant Isolation Preview roadmap](ROADMAP-TENANT-ISOLATION.md) plans its delivery.

The means is a capability-oriented microkernel. Privileged code is confined to the mechanisms that require it: address spaces, execution contexts, IPC, capability enforcement and resource accounting. Drivers, system services and the resource policy run in separate protection domains, with authority conveyed explicitly. Every resource is charged to exactly one domain, so a tenant that exhausts its own share cannot exhaust the kernel or another tenant. A service failure should be recoverable without resetting unrelated domains.

Genesis established the first observable boundary. Firmware and a separate loader transfer control to an independent Rust ELF. Isolation, resource guarantees and availability under faults require evidence: each is accepted only with a reproducible scenario in which an adversarial tenant fails to affect a victim.


## Product philosophy

**Secure by design. Intelligent by nature.**

NovaOS aims to combine explicit authority, fault containment, resource efficiency, privacy and optional intelligence in an independent, open-source Rust operating system. Hosting and tenant isolation remain the primary product and release priority. Desktop and developer environments are longer-term applications of the same foundations, not a replacement for the current server roadmap.

- Security first: deny by default, least authority, explicit delegation and revocation.
- Self-healing: isolate services and drivers where practical; recover failures without resetting unrelated tenants.
- Performance first: measure latency, throughput, memory, idle CPU and isolation overhead on disclosed hardware.
- Privacy first: no mandatory telemetry or cloud dependency.
- Transactional system: authenticated, recoverable updates and explicit rollback semantics.
- AI native: optional, unprivileged intelligence through typed, capability-checked APIs, never an unrestricted administrator.
- Developer first: reproducible tooling, isolated workspaces and documented native application interfaces.
- Independence and human control: an independent kernel, open source, explicit user and operator authority.

## Long-term research directions

| Direction | Intended outcome |
| --- | --- |
| Nova Intelligence Engine | Opt-in local or explicitly authorized remote AI for diagnostics, automation and resource recommendations; auditable actions and approval for high-impact changes. |
| Nova TimeMachine | Consistent snapshots and rollback of selected application and configuration state. |
| Nova Mesh | Authenticated, policy-controlled distributed execution with accounting and isolation across machines. |
| Nova Privacy | Inspectable resource-access audit with retention limits and tenant confidentiality. |
| Nova Cognitive | Opt-in semantic indexing and search within explicitly authorized data scopes. |
| Nova Trust | Verified boot and package provenance, reproducible builds and recoverable signed updates. |
| Nova Workspaces | Isolated developer and application environments built on resource domains. |

Native ELF and NPKG remain the native application model. WebAssembly, Linux ABI/POSIX and Win32 compatibility are separate research tracks, not release promises. Desktop work must not displace tenant-isolation acceptance criteria.

## Evidence and target budgets

The following are aspirational desktop budgets, not measurements or server release gates: 128–256 MiB idle RAM, 2–5 seconds from OS boot entry to usable desktop on SSD (report firmware time separately), at most 1 GiB base installation, at most 1% normalized idle CPU, and a 512 MiB minimum-RAM stretch goal. Exclude optional AI models and workloads, disclose hardware and methodology, and publish reproducible results. Zero mandatory telemetry is a design requirement. Server performance and isolation are evaluated independently against the target server profile and tenant roadmap.

No claim of superiority over existing operating systems is justified without reproducible benchmarks, adversarial isolation tests and independent security review. See [Design principles](DESIGN_PRINCIPLES.md) for engineering requirements.
