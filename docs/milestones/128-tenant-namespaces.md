# Milestone 128 — Tenant filesystem namespaces acceptance

Built on `main` at `2d59cf6`. [ADR 0128](../adr/0128-tenant-namespaces.md) completes roadmap item 12:

- `TASK_DOMAIN_NAMESPACE` binds a domain to a directory of a version-2 data volume and a volume owner.
- Tasks of the domain supervisor's program reach files only through their domain's namespace. They change only records of its owner, and create records with it.
- Each task's VFS handles live in its task record.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A tenant reaches its own subtree and no path above it. | Each of tenants A, B and A1 listed only its own directory as `/data`. Each was refused 7 ways out of it: four paths above or beside the namespace, `..`, and removing or moving the namespace's directory. A1, inside A's namespace, did not see A's notes, and B did not see A's note. Tenant C, without a namespace, was refused `/`, `/data`, `/boot` and a create. |
| Bindings narrow and keep owners apart. | The supervisor's bindings refused: the root; the system's owner; the package store; `/data`; `/boot`; a second binding; B with A's owner; B on A's directory; and A1 with B's owner or a new owner. That is 10 refusals. The host tests cover binding order, inheritance and owner reuse after a tenant's destruction. |
| Every record's owner is recorded. | The host found `/tenants` owned by the system, and every record below `/tenants/a` and `/tenants/b` owned by 101 and 102. These include the records that A1's task created inside A's namespace. The full check of the volume passed after each boot. |
| Records of another owner are read-only to a tenant. | The host added a file and a directory of the system to A's namespace. On the second boot, A read the file but was refused opening it to write, removing it, moving it, and creating in the directory. |
| Bindings persist through the volume. | The second boot, over ATA, bound the same paths to the same directories, 5, 7 and 6. A read back the note it had written and renamed on the first boot. |
| Handles of paged tasks. | Tenant tasks in paged slots held handles. One task of A1 could not remove a file that another held open, which was refused as busy. The shell, desktop and package guests of `cargo xtask test` used the moved rows. |
| Version 1 refuses namespaces. | On a version-1 volume, the first binding failed, and no namespace was logged. |

## Reproduce

- Host tests: `cargo test --locked --test domains --test vfs --test data_vfs`.
- `cargo xtask test-namespaces`. Serial logs are in `target/genesis/serial-console-domains-probe.namespaces*.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-10, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB.

| Check | Result |
| --- | --- |
| `cargo xtask test-namespaces` | Passed in 25 s: three guests, each exiting 59. |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0: 291 host tests in 36 suites, and every guest. The test that was then added to `data_vfs` makes 292. |
| `cargo xtask image` | Exit 0. |

Mutations, each run against `test-namespaces` unless named:

| Mutation | Result |
| --- | --- |
| A tenant may change records of any owner. | Caught. |
| A tenant's records are created with the system's owner. | Caught. |
| Directories above a namespace take the tenant's owner. | Caught by the host's owner check. |
| A binding accepts a directory of another owner. | Caught. |
| A tenant's paths resolve from the volume's root. | Caught. |
| A tenant may remove or move its namespace's directory. | Caught. |
| A domain without a namespace sees the volume. | Caught. |
| A subdomain may take an owner other than its tenant's. | Caught, after the scenario added a refusal with an unused owner. With B's owner, the uniqueness rule refused it too. |
| A tenant may take another tenant's owner. | Caught. |
| A binding may name the package store. | Caught. |
| A removal checks only the caller's handles. | Caught by the open-file tasks of A1, after they were added. `test-vfs-data` let it survive. |
| A binding skips the version-2 check. | Survived. It is equivalent: version 1 refuses a record of any owner but the system's, so the binding fails anyway. |
| Recovery to an older generation closes only the caller's data handles. | Survived `test-vfs-data`. No guest holds handles in two tasks across a recovery. The row operation is host-tested. |

## Findings

- **Lock re-entry.** Moving the access check into the runtime closure re-entered the kernel lock: `check_file_access` takes the runtime itself. Every shell VFS call panicked in `test-vfs-data`, while `test-namespaces` passed. The check now runs before the closure.
- **A wrong test file name.** The first version of the scenario gave B's note the same name as A's, so the second boot's check found B's own file. The note was renamed. The kernel behaved correctly.
- **The stale-namespace check.** Each call checks that a namespace still names a directory of its owner. This check is not exercised by a guest. Identities are reused only after recovery to an older generation.
- **An unexplained host failure.** One `cargo test --locked` run after the image build reported a failure in 35 suites. Its output was not kept, and eight later runs, the full `cargo xtask test` included, passed. The failing test is unknown.

## Scope

- Quotas on the owners' records are item 13.
- Bindings are made again at each boot by the supervisor, until the persistent configuration of item 15.
- Handle transfer between tasks is not provided.
