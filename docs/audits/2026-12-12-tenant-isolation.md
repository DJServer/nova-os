# NovaOS engineering audit, 12 December 2026

**Baseline** `699a0928b29290540f435d25a6526ee0d6675772`. All findings below are open at this baseline. [Remediation plan for milestones 132–139](../milestones/132-139-stabilization.md) · [Release gates](../ROADMAP-TENANT-ISOLATION.md#novaos-020-acceptance-criteria)

The main release risk is that an operator can receive a successful quota assignment with insufficient backing, or a refusal after an earlier field has already changed. A successful teardown can also retain disk reservations across boots. Treat P0 findings as release blockers. P1 findings require a fix or an explicit disposition against the applicable gate. Performance observations below identify measurement targets.

## Scope and evidence

The review focused on domain accounting, manager persistence and teardown, volume v2, VFS access, SMP synchronization and the test harness. It sampled the wider workspace. The review did not cover every unsafe operation, all 73 guest scenarios, physical hardware or production throughput. The original reviewer rated engineering quality 7/10 and hosting readiness 3/10. These are subjective assessments. Release acceptance depends on the gates above.

The unmodified workspace passed `cargo xtask check`, all 366 tests in `cargo test --locked` and `cargo xtask test-manager`. The manager test booted three times with one persistent 8 MiB v2 volume, 128 MiB guest RAM and one vCPU on QEMU/TCG under UEFI. Each guest exited with the expected status 59. The host checked record ownership and the surviving tenant's quota. It did not assert that the deleted owner's reservation was zero.

The [diagnostic patch](2026-12-12-probes.patch) preserves the additional probes used in a separate checkout. To reproduce, run these commands at the root of a disposable checkout of the baseline containing a copy of the patch at the indicated path. The patch changes only test sources and the host manager scenario.

```sh
git apply --check docs/audits/2026-12-12-probes.patch
git apply docs/audits/2026-12-12-probes.patch
cargo test --locked --release -p nova-tests --no-fail-fast --test data_vfs --test domains --test volume_v2 review_
cargo xtask test-manager
```

Run the guest command even after the expected host failures. Four additional assertions failed in release mode (exit 101). One of them tests a proposed stronger isolation rule, detailed under P1-03. The instrumented manager scenario exited successfully and printed the observations below. Its extra prints are diagnostic, so a zero exit cannot close those findings.

## P0 findings

### P0-01 — I/O guarantees can overflow the parent budget

**Reproduced, host release build.** With a capacity of 100 requests and 40 committed to one child, a second request for a guarantee and limit of `u64::MAX` returned `Ok(())`. The sibling sum wraps before comparison and the same arithmetic updates the parent. A caller with configuration authority can commit an unbacked guarantee. Review the analogous CPU and frame paths independently. [Domain accounting](../../abi/src/domains.rs#L737) · [Milestone 132](../milestones/132-139-stabilization.md#m132)

### P0-02 — Volume reservations can wrap

**Reproduced, host release build.** A fresh 2,048-block volume accepted owner 1000's guarantee of `u64::MAX` with limit zero. The stored guarantee was maximal while the reservation was 31 blocks. Adding the 32-block tree reserve overflowed. The aggregate and free-space checks also need checked arithmetic. [Reservation](../../abi/src/storage/v2/mod.rs#L226) · [Admission](../../abi/src/storage/v2/mod.rs#L1525) · [Milestone 132](../milestones/132-139-stabilization.md#m132)

### P0-03 — Destroyed tenants retain disk reservations

**Reproduced, QEMU and host volume inspection.** After the second boot destroyed db, the third boot left its owner 1001 with zero records and data blocks but a guarantee of 8 and a limit of 32. With the tree reserve, 40 blocks (160 KiB) remained unavailable to other owners. Repeated churn can accumulate reservations. [Manager teardown](../../user/src/manager.rs#L551) · [Quota record lifetime](../../abi/src/storage/v2/mod.rs#L1480) · [Milestone 134](../milestones/132-139-stabilization.md#m134)

```text
REVIEW removed db: Quota { guarantee: 8, limit: 32, used: 0, records: 0, record_limit: 0 } reserved=40
```

### P0-04 — A rejected multi-field update changes live policy

**Reproduced, QEMU.** The original frame policy was 48:256. The kernel accepted the frame change before rejecting the CPU setting. The manager retained the previous record and issued no compensating call. The following excerpt omits unrelated serial lines. [Manager update](../../user/src/manager.rs#L514) · [Field application order](../../user/src/manager.rs#L683) · [Milestone 133](../milestones/132-139-stabilization.md#m133)

```text
set web frames=64:192 cpu=90000000:90000000
Domain configure: id=2 frames guarantee=64 limit=192
Domain configure refused: cpu guarantee=90000000 limit=90000000 status=40
Refused: the kernel refused the setting.
Tenant web package=workload owner=1000 frames=48:256 cpu=10000:30000 blocks=16:64 io=4:0 records=8 running task 2
```

## P1 findings

| ID | Evidence and impact | Follow-up |
| --- | --- | --- |
| P1-01 | **Code review.** After recovery from tenants.new alone, the next save removes that sole copy before a complete successor exists. A second interruption can lose the configuration. The existing recovery test covers one interruption. [Load and save](../../user/src/manager.rs#L219) | [133](../milestones/132-139-stabilization.md#m133) |
| P1-02 | **Code review.** Create starts a workload before save. Set and capacity also update live state before durable success. Disk failure can leave an unrecorded workload or policy drift. [Create](../../user/src/manager.rs#L486) · [Capacity](../../user/src/manager.rs#L585) | [133](../milestones/132-139-stabilization.md#m133) |
| P1-03 | **Policy gap, host release probe.** Two children each have 50 of their parent's 100 requests. After one uses 50 and the other uses 1, the first receives Entitled via the parent. The probe expects Reserved to protect the remaining 49. [ADR 0130](../adr/0130-disk-io.md) describes current behavior. The probe demonstrates admission, with actual sibling starvation still unmeasured. [Admission](../../abi/src/domains.rs#L792) | [135](../milestones/132-139-stabilization.md#m135), [137](../milestones/132-139-stabilization.md#m137) |
| P1-04 | **Reproduced, host storage test.** After saving an empty history and reopening the volume, a raw file read still returned the previous marker. Ordinary VFS read authorization needs a separate guest test. No cross-tenant disclosure was demonstrated. [History](../../abi/src/terminal_history.rs#L59) · [VFS](../../kernel/src/tasks/vfs.rs#L592) | [135](../milestones/132-139-stabilization.md#m135) |
| P1-05 | **Code review.** The manager forgets the tenant before recursive removal. Removal stops at a nonempty directory at depth eight, while the volume accepts deeper short paths. Cleanup may stall without a retry record. [Removal](../../user/src/manager.rs#L829) · [Path budget](../../abi/src/vfs.rs#L4) | [134](../milestones/132-139-stabilization.md#m134) |
| P1-06 | **Reproduced, QEMU.** The manager accepted and listed weight=0 as saved. The kernel interprets zero as a query. The persisted setting can disagree with scheduling policy. [Parser](../../user/src/manager.rs#L789) · [Kernel](../../kernel/src/tasks/domains.rs#L1588) | [133](../milestones/132-139-stabilization.md#m133) |

## Concurrency, performance and maintainability

| ID | Observation and risk | Follow-up |
| --- | --- | --- |
| C1 | A timed-out COM1 writer can write without ownership and clear another CPU's transmit flag. The panic fallback explains the bounded wait. Normal exclusion still needs an ownership check. [Serial](../../hal/src/lib.rs#L92) | [135](../milestones/132-139-stabilization.md#m135) |
| C2 | VFS holds the shared runtime lock during synchronous BSP storage operations. Opening the volume and draining multiple orphan transactions can delay unrelated work. [Runtime](../../kernel/src/tasks.rs#L720) · [VFS](../../kernel/src/tasks/vfs.rs#L327) · [Storage](../../kernel/src/storage.rs#L220) · [Reaping](../../abi/src/storage/v2/mod.rs#L1803) | [136](../milestones/132-139-stabilization.md#m136), [137](../milestones/132-139-stabilization.md#m137) |
| C3 | Shared I/O admission walks root children for each unit. Its cost grows linearly with active siblings. Charging sectors after service allows one call to exceed a period bound. This is documented in ADR 0130. [Tree](../../abi/src/domains.rs#L810) · [Charging](../../kernel/src/tasks/diskio.rs#L102) | [136](../milestones/132-139-stabilization.md#m136), [137](../milestones/132-139-stabilization.md#m137) |
| C4 | The manager holds eight tenants and uses fixed serialization and line buffers. The release requires 64 tenants and a configured subdomain. Separate supervisor scenarios do not establish manager capacity. [Limits](../../user/src/manager.rs#L52) | [138](../milestones/132-139-stabilization.md#m138) |
| C5 | Large task, paging, volume, desktop, domain and xtask modules combine responsibilities. Serial text matching missed a live quota leak. The abi crate mixes binary contracts with implementation libraries. [Workspace](../../Cargo.toml) | [135](../milestones/132-139-stabilization.md#m135), [138](../milestones/132-139-stabilization.md#m138) |
| C6 | Privileged storage and drivers broaden the fault boundary. Reference-controller support, recovery and the hardware release gates need evidence. [Target profile](../adr/0098-target-server-profile.md) | [137](../milestones/132-139-stabilization.md#m137), [139](../milestones/132-139-stabilization.md#m139) |

The lock, traversal and device findings describe code paths and complexity. This review established no latency distribution or throughput ceiling.
