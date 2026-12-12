# Milestone 131 — Resource manager and tenant lifecycle acceptance

Built on `main` at `40f8113`. [ADR 0131](../adr/0131-resource-manager.md) implements roadmap item 15:

- The resource manager keeps tenants in `/data/manager/tenants.conf` on the data volume.
- At each start it recreates their domains, settings and namespaces, and starts their workloads, which are installed packages.
- At its console prompt it creates, changes, destroys and reports tenants, and saves each change through a replacement file.
- `TASK_DOMAIN_SPAWN_PACKAGE` and `TASK_CONSOLE_POLL` serve only the manager's first task, which alone holds the `MANAGER` authority.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The manager creates tenants from commands and keeps them in a persistent configuration. | In the first boot, `web` and `db` were created with memory, CPU, disk space and disk I/O settings, and the configuration held both with their owners, settings and the capacity. |
| It changes and destroys tenants. | `set web cpu=10000:20000` changed the running domain and the configuration. `destroy db` cancelled its workload and removed its 3 records, and the configuration no longer named it. |
| It starts each tenant's workload from the package store. | Each workload is the installed package `workload`, started in its tenant's domain with the tenant's name. Each workload counted its starts in its namespace. |
| It reports usage. | `usage` reported each tenant's tasks, frames, CPU time, blocks, records, requests and sectors. In the second boot `web` still held the 5 blocks and 3 records it wrote in the first, while its CPU time and I/O counted from that boot. |
| A full lifecycle survives reboot. | The second boot restored both tenants with the changed setting, and both workloads counted their second start. The third boot started only `web`, from the replacement file that an interrupted save leaves, and `web` counted its third start. A new tenant then got owner 1002, never used before. |
| Invalid requests change nothing. | The manager refused 8 commands. No record of a refused tenant remained. |
| Tenants stay confined. | Each workload was refused a package spawn, a console poll and the configuration's path. The domain supervisor was refused a package spawn and a console poll. The manager checked at start that it was refused a package in the root and an ordinary package spawn. |

## Reproduce

- Host test: `cargo test --locked --test authority`.
- `cargo xtask test-manager`. The serial logs of the three boots are in `target/genesis/serial-console-domains-probe.manager-1.serial`, `-2` and `-3`.
- `cargo xtask test-namespaces`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-12, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guest used x86_64 UEFI on Q35 with TCG, one CPU and 128 MiB, and an 8 MiB version-2 volume over Virtio-blk.

`usage` in one run of `cargo xtask test-manager`:

| Boot | Tenant | Tasks | Frames | CPU time | Blocks | Records | Requests | Sectors |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | web | 1 | 23 | 132 ms | 5 | 3 | 8 | 480 |
| 1 | db | 1 | 23 | 87 ms | 5 | 3 | 11 | 504 |
| 2 | web | 1 | 23 | 33 ms | 5 | 3 | 4 | 72 |
| 2 | db | 1 | 23 | 28 ms | 5 | 3 | 4 | 88 |

The first boot's requests include creating the work file; later starts only rewrite the start count. CPU time is TCG time of the spinning workloads up to the command, and is not a measure of speed.

| Check | Result |
| --- | --- |
| `cargo test --locked --test authority` | 5 tests passed. |
| `cargo xtask test-manager` | Passed in 5 runs, the last 3 on the final code, 11 to 12 s each after the build. |
| `cargo xtask test-namespaces` | Passed. |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0: 341 host tests in 41 suites, and every guest. Its `test-manager` run, a sixth, passed. |
| `cargo xtask image` | Exit 0. |

Mutations, each run against `cargo xtask test-manager` unless named:

| Mutation | Result |
| --- | --- |
| A package may start in the root domain. | Caught: the manager stopped at its start check. |
| The kernel starts the manager's package without a target domain. | Caught: the manager stopped at its start check. |
| Any task may poll the console. | Caught: the workloads failed their confinement check. |
| A package spawn without `MANAGER`. | Survived `test-namespaces`: the kernel's spawn rules still refuse the supervisor a package, so the supervisor's refusal holds. The two checks are independent layers. |
| `MANAGER` is inherited. | Caught by the `authority` host test. |
| A refused tenant's directory stays. | Caught: the host found `/tenants/big` of owner 1002. |
| The replacement file is not read. | Caught: the third boot started no tenant. |
| The old configuration is not removed before the rename. | Caught: the first save failed. |
| A destroyed tenant's records stay. | Caught: the host found `/tenants/db` of owner 1001. |
| The next owner is not kept. | Caught: the new tenant got owner 1001. |
| A change is not saved. | Caught: the configuration kept the old CPU limit. |

## Findings

- **The workload's stack.** The first workload faulted just below its single stack page, because it wrote its 4 KiB block from the stack. It now declares a 32 KiB stack.
- **Directories open for traversal.** Removing a tenant first failed: a directory opened with the read right returns `IsDirectory`. The removal now opens directories with the traverse right only.
- **Whole lines.** Formatted output reached the console in pieces, between which kernel reports and other tasks' output could fall. The manager and the workload now write each line in one call.
- **A refused tenant's directory.** Binding the namespace creates the tenant's directory, owned by the owner offered to it. A tenant refused after the binding would have left that directory, and the next tenant, offered the same owner, would have been charged for it. A refusal now removes the directory, and the test checks that none remains.
- **Logged yields.** Each yield of the manager's polling loop was logged, as for programs outside the domain supervisors. The manager's yields are now quiet like theirs.

## Scope

- **Started by the operator.** The manager starts with `run manager`, and the tenants run while it runs. Starting it at boot needs a boot option or a console service supervisor.
- **No restarts.** A workload that ends stays ended until its tenant is destroyed or the manager starts again.
- **The domains image only.** The manager ships there, because the ordinary image's RAM catalog is full.
- **The reference server** is item 16.
