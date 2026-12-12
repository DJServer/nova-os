# Milestone 133 — Transactional resource manager

Local acceptance on 13 December 2026, based on `b48fd32`. This implements [ADR 0133](../adr/0133-manager-publication.md) for [audit findings P0-04, P1-01, P1-02 and P1-06](../audits/2026-12-12-tenant-isolation.md). It builds on the accounting checks of [Milestone 132](132-resource-accounting.md).

## Changes

- The manager validates every field before any change becomes visible. It rejects CPU weights outside 1..=10000 on create, set and restore with "CPU weight must be in 1..=10000.". A weight of zero is no longer written, so a stored setting cannot be mistaken for the kernel's query.
- The manager stages the complete configuration in tenants.tmp. A manager-only task operation then holds the runtime lock through admission and one v2 transaction. That transaction publishes the configuration, block and record limits, and for creation the tenant's namespace. Scheduler settings change only after the transaction commits. On refusal the kernel restores the saved domain records.
- A created workload is loaded as a pending child. It cannot run or create records before publication. Failure destroys its domain, collects the child and removes the empty pending directory.
- Startup promotes a lone tenants.new with a single rename, ignores tenants.tmp and removes an abandoned empty pending directory. A nonempty pending directory stops recovery for inspection.

## Acceptance mapping

| Criterion | Evidence |
| --- | --- |
| A rejected frame/CPU change preserves 48:256 in every view, across a reboot | The first boot refuses `set web frames=64:192` together with each invalid CPU, block, record, request and sector value. After every refusal, the kernel readback and the manager's record both show 48:256. The host then compares the persisted configuration bytes. The second boot reads 48:256 back from the kernel again. `capacity 500 9` covers the second capacity unit. |
| Weight diagnostics and endpoints | Create and set with weights 0 and 10001 are refused with the diagnostic. Restoring a configuration with both invalid lines prints the diagnostic twice and starts the two valid tenants. Weights 1 and 10000 are saved and read back from the kernel. |
| Failures at each save boundary | The host tests `manager_publication_rolls_back_every_account`, `manager_short_writes_and_failures`, `manager_publication_survives_repeated_interruptions` and `manager_full_media_preserves_configuration` interrupt the v2 transaction at every block write. They inject write errors, short writes, zero progress and full media, and include consecutive failures that start from a lone replacement. Each reopened volume holds one complete generation, with a matching directory and owner limits. |
| No unmanaged workload after a failed create | The first boot refuses a workload with an impossible disk reservation repeatedly. Each attempt loads and charges the package, then destroys its domain without starting it. No quota or records remain for owner 1002, and the configuration bytes are unchanged. |
| Idempotent recovery after a second interruption | A copy holding only tenants.new, with a blocked staging path and a leftover pending namespace, boots twice. The host kills the first guest and stops the second normally. Both runs refuse create, set and capacity, preserve the configuration bytes and leave no extra records. |

## Integration run

Measured on macOS arm64 with Rust 1.100.1 and QEMU 11.1.4, on x86_64 Q35/TCG with UEFI. Every guest exited with the expected status.

- `cargo xtask check` returned zero.
- The four manager host tests passed in release mode with `cargo test -p nova-tests --release manager_`.
- `cargo xtask test` returned zero. It passed 375 host tests and logged 115 QEMU exit statuses.
- `cargo xtask image` built target/genesis/novaos.img.

Codex's first full run on the same tree failed in the 4-vCPU domain scenario. There, a 10 ms PIT window measured 4,733 µs, outside the 9,000–11,000 µs bound. The change does not touch that path. The separate `test-tenants` run and two full reruns passed. That timing check remains sensitive under TCG load.

```text
manager> set web frames=64:192 cpu=90000000:90000000
Refused: the kernel refused the setting.
manager> list
Live web frames=48:256 weight=100
Tenant web package=workload owner=1000 frames=48:256 cpu=10000:20000 blocks=16:64 io=4:0 records=8 running task 2
Interrupted QEMU after recovery: signal: 9 (SIGKILL)
Manager: web started 3 times with its records, db was destroyed with its records, and cache took owner 1002; first boot web used 23 frames, 412990 us of CPU, 5 blocks and 8 requests.
```

## Limits

- The commit holds the runtime lock during synchronous storage work. No latency bound is claimed; see [Milestones 136–137](132-139-stabilization.md#m136).
- The host tests use an in-memory ordered block store. They make no claim about volatile drive caches.
- Nested managers are not supported, and the manager still has eight slots ([Milestone 138](132-139-stabilization.md#m138)).
- Destroyed tenants still keep their disk reservations (P0-03). Interrupted cleanup and reconciliation of orphaned reservations are [Milestone 134](132-139-stabilization.md#m134).
