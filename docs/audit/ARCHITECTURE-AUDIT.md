# Architecture review before resuming M177

**Decision: pause M177 at ab02b676b3f19bf2bcc93608e23aaf8e0c793783.** Keep
0.2.0 blocked. Preserve the existing local paths as a reference. The
[roadmap](../ROADMAP-RESOURCES.md) defines the conditions for resumption.

The highest priority is preserving a tenant's progress when another tenant
creates work, exhausts a budget or is stopped. The current design handles
some frequent switches locally but still couples unrelated work at admission,
accounting, IPC and retirement. A replacement that requires one synchronous
coordinator for every decision would preserve that dependency.

## Scope and method

This is a source and evidence review of the hosting architecture. It follows
representative paths across Rust modules, recorded ADRs, tests, CI and
historical serial logs. It covers the boot and authority boundary, execution,
accounting, memory, IPC, storage, drivers, recovery and planned service and
guest integration. It does not certify every unsafe operation, firmware,
third-party component, desktop application or hardware configuration.
No independent security assessment, formal proof, fresh guest measurement
or physical qualification was performed. No kernel changes were made.

Use the [debt register](TECHNICAL-DEBT.md) for priority, evidence status,
owners and closure. [Concurrency](CONCURRENCY-AUDIT.md) traces dependencies.
[Scale](SCALABILITY-AUDIT.md) separates ceilings from measurements.
The engineering contracts cover [ownership](../architecture/OWNERSHIP.md),
[locking](../architecture/LOCKING.md) and [invariants](../architecture/INVARIANTS.md).

## Findings by boundary

| Boundary | Current evidence | Architectural consequence |
| --- | --- | --- |
| Boot and ABI | [ABI](../specifications/ABI.md) describes the Limine handoff and experimental task convention. [user.rs](../../abi/src/user.rs) assigns numeric operations. The release workflow rebuilds artifacts. | A reproducible build alone cannot establish that an old client, boot image and persisted volume interoperate. Preserve a versioned compatibility matrix before freezing interfaces (D12). |
| Scheduling and policy | [Runtime](../../kernel/src/tasks.rs) groups Programs, task slots, children, domains, VFS handles, storage and services. [bsp::select](../../kernel/src/tasks/bsp.rs) chooses private ownership only for restricted cases. | Success in fixed programs cannot be extrapolated to shared hosting. Split by ownership and lifetime, with an explicit recall protocol (D01–D04). |
| Memory and object lifetime | [Object pages](../../kernel/src/tasks/objects.rs) are mapped on demand. Scheduler rows remain mapped across reuse. The BSP frame window changes roots under scheduler ownership. | A live mapping does not identify the current occupant. Carry generation and pin evidence through migration, cleanup and rebind (D05–D06). |
| Authority and IPC | [Initial roles](../../kernel/src/tasks/authority.rs) select program authority. Domain operations check capabilities. [Grants](../../kernel/src/tasks/grants.rs) have inline and sparse storage. [Service connections](../../kernel/src/ipc.rs) and [tenant mailboxes](../../kernel/src/tasks/mailboxes.rs) have different state. | A cached role cannot replace a live object check. Treat endpoint identity, permissions, waiter identity and payer as distinct. Test each IPC family independently (D07–D08). |
| Storage and recovery | [VFS](../../kernel/src/tasks/vfs.rs) distinguishes whole-volume and tenant views. Handle restoration can revoke other rows on rollback. [Storage](../../kernel/src/storage.rs) owns controller, DMA, cache and scratch storage. | Per-tenant paths and quotas coexist with shared device state. Preserve recovery ordering when splitting admission, device work and publication (D09). |
| Drivers and network | [Task control](../../kernel/src/tasks/dispatch.rs) enters kernel network and stream operations in [children](../../kernel/src/tasks/children.rs). [Storage](../../kernel/src/storage.rs) also contains privileged device state. | The [vision](../VISION.md) of separately restartable services is incomplete. A task restart does not establish controller reset or DMA containment. Keep hardware qualification separate (D10). |
| Shared services | [ADR 0171](../adr/0171-delegation-prototype.md) exercises a host prototype. | A PostgreSQL role or HTTP header alone cannot authorize a charge. Test concurrent database provisioning, pooled requests, WAL, caches, deferred I/O and revoked payers before claiming shared enforcement (D11). |
| Virtualization | [Vision](../VISION.md) and the resource roadmap describe future vCPUs and device models. | Keep execution separate from protection and payer. A guest must not escape its parent budget through host device work. Guest support and direct assignment remain unqualified (D11). |

## Earlier reports and evidence quality

Keep the [M139 review](../audits/2026-12-14-release-readiness.md) as history.
[M140–144](../milestones/140-144-local.md) added edge checks, accounting,
storage, lifecycle, input and artifact coverage. Reuse these tests. Do not
reopen the original accounting defect solely because later timing gates
failed. [M176](../milestones/176-local.md) still records timing and release
gaps. [M177](../milestones/177-local.md) records partial dispatch progress.
The earlier percentage estimates and iteration forecast have no calibrated
denominator. Use closed obligations and reproducible evidence instead.

## Fresh host checks

Darwin arm64, Rust 1.100.1, pinned lockfile, workspace root. Exit 0.
155 passed, zero failed, one ignored in domains. These are host tests.
They do not execute kernel trap handlers or validate SMP timing.

```sh
cargo test --locked -p nova-tests --test smp --test time --test objects \
  --test domains --test cpu_reference --test ipc --test buffers --test memory \
  --test authority --test volume_v2 --test virtio_block
```

| Suite | Passed |
| --- | ---: |
| smp | 45 |
| time | 6 |
| objects | 3 |
| domains | 42 |
| cpu_reference | 7 |
| ipc | 3 |
| buffers | 4 |
| memory | 11 |
| authority | 6 |
| volume_v2 | 23 |
| virtio_block | 5 |

## Boundary checks that must survive decomposition

**Boot.** [Kernel entry](../../kernel/src/main.rs) initializes the BSP,
checks paging and obtains the map through [boot_info](../../boot/src/lib.rs).
Its unsafe contract requires loader-owned response objects to be mapped
and readable. The revision and pointer checks operate within that trust
boundary. Preserve capture of options and processor descriptors before
changing roots. Track the loader, firmware, command line, user modules and
kernel in the candidate manifest. Record rejection of incompatible input
and verify recovery with a previous image. These checks do not authenticate
the boot chain.

**Device progress.** [ADR 0137](../adr/0137-storage-dispatch.md) already
detaches ordinary VFS packets from the runtime guard. The BSP remains the
sole issuer. [Disk::submit](../../hal/src/virtio_blk.rs) polls up to a
fixed iteration budget. The stop path marks failure and changes controller
state. A bounded loop gives no fixed wall-time guarantee under emulation.
The storage-progress scenario counts AP activity and checks recovery on
another boot. It cannot establish concurrent BSP progress, in-place driver
restart or containment of arbitrary DMA. Test those separately. Preserve
the distinction between a reserved allowance, a physical attempt and a
durable commit on retry.

**Build evidence.** The [workflow](../../.github/workflows/genesis.yml)
includes check, build, image, test, storage progress, scale and release
rebuilds. The [profile harness](../../tools/xtask/src/console/tenants.rs)
has additional requirements for unobserved switching and observed
inspection. Make phase-specific coverage explicit in automation. Keep
release-image validation separate from feature-gated diagnostics.
