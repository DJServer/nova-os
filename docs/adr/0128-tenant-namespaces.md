# ADR 0128 — Tenant filesystem namespaces

Until this milestone, only the shell and the desktop clients reached the VFS, and each of them saw the whole data volume. A tenant's tasks reached no file. Version 2 of the volume format records an owner in every record ([ADR 0126](0126-volume-format-v2.md)), but every record was owned by the system. This milestone implements roadmap item 12. A tenant's tasks see one directory of the volume, and the volume records the tenant as the owner of every record they create.

## Namespaces

A namespace is a directory of the data volume, named by its identity, together with a volume owner. A domain record holds at most one namespace. The namespace in effect for a domain is its own, or the nearest one above it. The root and the system domain have none.

`TASK_DOMAIN_NAMESPACE` (77) binds the domain in a capability slot to a directory. The call takes a `/data/...` path and an owner, and returns the directory's identity.

- **Rights.** The caller needs the configure right and must be outside the domain, as for the domain's other settings.
- **Where the path points.** The path names a directory in the namespace the domain already has in effect: the whole volume for a tenant, or the namespace a subdomain inherits. A binding therefore never reaches above the namespace it narrows.
- **Refused paths.** `/data` itself is refused. On the whole volume, the package store `/data/system` is refused too.
- **Missing directories.** The kernel creates every missing directory of the path. The last directory is owned by the new owner. Those above it are owned by the namespace in effect, or by the system on the whole volume. An existing last directory must already belong to the owner.
- **Once only.** A domain is bound once, and before any domain below it.
- **Owners.** An owner is a number from 1 to 2^64 − 1; zero is the system's. Below a bound domain, a namespace keeps the owner of the namespace above it. Elsewhere, no other live domain's namespace may use the owner. A tenant therefore cannot record its files under another tenant's owner. That matters for disk quotas, item 13.
- **Format.** A binding needs a version-2 volume, since version 1 records no owners.
- **Report.** The kernel logs `Domain namespace: id=D directory=R owner=O`.

The volume persists the binding's directory and its owner. The domain tree does not persist: each boot's supervisor binds its tenants again. A binding of the same path and owner finds the same directory. Item 15 moves this configuration into a persistent resource manager.

## What a tenant's tasks reach

Tasks of the domain supervisor's program reach the VFS only through their domain's namespace. A task whose domain has none is refused every VFS call.

- **Paths.** A namespace's tasks see `/boot` and `/data`, where `/data` is the namespace's directory. Each path below `/data` resolves from that directory. `..` is refused by the path syntax, and no name above the directory can be formed.
- **Changes.** A task may read any record in its namespace. It may change only records of the namespace's owner: open to write, create in, rename from or into, and remove. It cannot remove or move the namespace's directory itself. Records that the system places in a namespace are therefore read-only to the tenant.
- **New records.** Every record a namespace's task creates is owned by the namespace's owner.
- **A changed directory.** Each call checks that the namespace's identity still names a directory of its owner. A volume recovered to an older generation, or a change on the whole volume, therefore leaves the namespace unreachable. It cannot point it at another owner's record.
- **The shell and the desktop.** These keep the whole volume, with the rights their spawns gave them. Their records are owned by the system.

## Handles in task records

Each task's open handles now live in its task record, beside its other per-task state, as a row of four entries. Before, the handle table had a row per fixed task slot. The paged records of the supervisor's children ([ADR 0103](0103-task-records.md)) had no row, so those tasks could hold no handles. Moving the row into the record also makes a task's handles cost what its record does.

- **Handle identities.** These come from one counter shared by every row, as before, so a closed handle's identity is never reused.
- **Calls.** For each call, the kernel takes the caller's row out of its record, serves the call, and puts the row back.
- **Busy files.** A removal is refused while any task's row holds a handle to the node.
- **Recovery.** If a call finds the volume at an older generation, the caller's data handles close at once, and every other row's close before the call returns.
- **Retirement.** A retiring task's row is cleared.

## Alternatives

- **Handle capabilities passed between tasks.** A directory handle that the supervisor grants to a task would give finer control. But the kernel does not yet transfer handles between tasks, and a domain-wide binding covers every task the tenant starts.
- **Owners from domain identities.** Domain slots and generations change at every boot. A number that the binder chooses can come from the persistent configuration of item 15.
- **A larger fixed handle table.** Rows for all 1024 task slots would take kernel data whether or not tasks use them, and would not be charged to any domain.

## Threat model

- **Reaching above a namespace.** Paths resolve from the namespace's identity, `..` is not a name, and bindings narrow only the namespace in effect.
- **Taking another tenant's records.** A tenant changes only records of its owner. It cannot bind a subdomain to another owner, and it cannot rebind a domain.
- **A stale namespace.** Each call checks the namespace's directory and owner. A namespace whose directory is gone reaches nothing.
- **Unbound tenants.** These have no file access at all.
- **Out of scope.**
  - Disk quotas and their enforcement (item 13).
  - I/O rates (item 14).
  - Persistent tenant configuration (item 15).
  - Bindings, for example of a domain to a directory that its supervisor shares with another, are trusted as the supervisor makes them.

## Acceptance tests

- **Host tests.**
  - `domains::namespaces_narrow_below_their_domain_and_keep_owners_apart`.
  - The VFS row tests.
  - The version-2 and wrapper tests of `lookup_from` and owned creation.
- **`cargo xtask test-namespaces`.**
  - The supervisor binds tenants A and B and A's subdomain A1, and refuses 10 bindings.
  - Each tenant's task lists its namespace, writes there, and is refused 7 ways out of it. A1 sees only its own directory inside A's. A task of A1 cannot remove a file that another task of A1 holds open. Tenant C, without a namespace, is refused every path.
  - The host checks every record's owner. It then adds a file and a directory of the system to A's namespace.
  - A second boot over ATA binds the same directories. A reads its notes back, and the system's records are read-only to it.
  - A version-1 volume refuses the first binding.
- **Mutations.** See the milestone record.
