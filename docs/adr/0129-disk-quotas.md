# ADR 0129 — Disk space guarantees and quotas

Since [ADR 0126](0126-volume-format-v2.md), every record of a version-2 volume names its owner, and each owner's quota record counts the data blocks charged to its files. Since [ADR 0128](0128-tenant-namespaces.md), every record a tenant's tasks create is owned by the tenant's namespace owner. The quota records stored a guarantee and a limit, but nothing enforced them: one tenant could fill the volume, and every other tenant's writes then failed. This milestone implements roadmap item 13. The volume enforces each owner's limits and keeps each owner's guaranteed blocks free for it alone.

## Quota records

A quota record (owner, 4, 0) now holds 48 bytes:

| Bytes | Field |
| --- | --- |
| 0–7 | Guaranteed data blocks. |
| 8–15 | Limit of data blocks, zero for none. |
| 16–23 | Data blocks charged to the owner's files. |
| 24–31 | Records (files and directories) owned. |
| 32–39 | Limit of records, zero for none. |
| 40–47 | Zero. |

The volume keeps the used blocks and records in step with the inodes. `Volume::check` verifies that the record counts equal the inodes of each owner, as it already did for blocks. The root directory is the system's record.

## Revision 1

Byte 25 of the superblock is now the volume's revision. Volumes formatted since this milestone have revision 1. Those of Milestones 126 to 128 read as revision 0, with 32-byte quota records and no record counts. The superblock also stores the sum of all owners' reservations at byte 336, after the 32 bitmap indexes. A superblock of revision 0 must have this field zero, and a revision above 1 is refused.

- **Revision 0.** Such a volume still opens and reads, but every change is refused as `OldRevision`, which the kernel reports as an invalid disk.
- **Migration.** `cargo xtask vfs-migrate` now accepts a version-2 source as well as a version-1 one. It copies every path, contents and owner into a new volume of the current revision, then sets the quotas of every owner that holds records, and compares paths, contents and owners before publishing the image.

## Limits

- **Blocks.** A write that would charge an owner beyond its block limit fails with `OverQuota`, and its transaction is aborted. An overwrite of charged blocks changes no charge.
- **Records.** A create that would take an owner beyond its record limit fails with `OverQuota`.
- **Tree blocks.** Tree nodes are not charged to owners. A tenant's tree blocks are bounded by its record limit and by its data blocks, which bound its chunks.

## Guarantees

An owner's reservation is what it may still claim of its guarantee, plus a margin for the tree nodes its writes need:

    reservation = guarantee > 0 ? max(guarantee − used, 0) + 32 : 0

The volume keeps the sum of all reservations in its superblock and updates it with every charge, in the same transaction.

- **The floor.** An allocation for an owner must leave free the 64 blocks reserved for removal and every other owner's reservation. An owner may therefore spend its own reservation, and nobody else may. A write by the system, with no owner context, leaves every reservation. Removal remains privileged and may use the reserve.
- **Admission.** Raising a reservation requires that the free blocks cover the removal reserve, every other reservation and the new one. Otherwise the change fails with `Overcommit`. A guarantee above a nonzero limit is invalid, and a limit below what the owner already holds is `Overcommit`.

## Kernel operations

- **`TASK_DOMAIN_DISK` (78).** This sets a tenant's quota. RDI holds the capability slot in bits 7–0 and the resource in bits 15–8.
  - `DISK_BLOCKS` (0) takes a guarantee in RSI and a limit in RDX.
  - `DISK_RECORDS` (1) takes a limit in RDX, and RSI must be zero.
  - The caller needs the configure right and must be outside the domain.
  - The domain must hold its own namespace, with no namespace above it. The quota belongs to the namespace's owner, which a nested namespace shares, so only the tenant's top domain names it.
  - The kernel logs `Domain disk: id=D owner=O blocks|records guarantee=G limit=L`.
- **`TASK_DOMAIN_DISK_USAGE` (79).** This returns the used blocks or records, and their limit, of the namespace owner of the domain in the capability slot. It needs the read right.

A tenant's write that passes its limit fails with `TASK_OVER_LIMIT`, which the user library reports as `OverQuota`. A setting that does not fit fails with `TASK_OVERCOMMIT`. Quotas persist in the volume. The domain tree does not, so the supervisor sets them again at each boot, until item 15.

## Alternatives

- **Quotas in the domain tree.** Domain records already hold memory and CPU settings. But disk usage persists across boots and tenants' domains do not. The usage must therefore be kept with the files, and the setting next to it.
- **Reserving whole guarantees up front.** Allocating a tenant's guaranteed blocks at admission would make them invisible to other tenants without a floor. It would cost the space even while the tenant uses none of it, and the blocks could not be returned without moving data.
- **Charging tree nodes.** Charging nodes to owners would make a tenant's usage depend on other tenants' records in the same leaves. A record limit bounds the same growth more predictably.
- **Upgrading revision 0 in place.** Revision 0 records lack record counts, which would need a full walk to compute in the kernel. A host migration does this once, with a verified copy.

## Threat model

- **Filling the volume.** A tenant without a limit may take free blocks, but never another tenant's reservation or the removal reserve. A tenant with a limit stops at it.
- **Exhausting records.** A record limit bounds a tenant's files and directories, and with them its tree nodes.
- **Taking another tenant's quota.** Owners are bound by the supervisor and kept apart by the rules of ADR 0128. A subdomain cannot set its tenant's quota: it is inside the domain, and its nested namespace is not the top one.
- **Failed writes.** A write that fails at any device write, before or after its charge, aborts its transaction. The reservations then return to the committed sum.
- **Out of scope.**
  - I/O rates (item 14).
  - Persistent tenant configuration (item 15).
  - A forged but consistent volume, which is trusted about owners and quotas as in ADR 0126.
  - The system's own writes, which no quota limits.

## Acceptance tests

- **Host tests.**
  - `volume_v2::quotas_limit_blocks_and_records`: the block limit, the record limit, refused settings and removal.
  - `volume_v2::a_guarantee_survives_an_owner_that_fills_the_volume`: admission, a filling owner, failures at every device write of a 64 KiB write, and the victim's whole guarantee.
  - `xtask::vfs_disk::tests::migrates_a_version_two_volume_with_owners_and_quotas`.
- **`cargo xtask test-disk-quotas`.**
  - On a 2 MiB version-2 volume, the supervisor binds three tenants. It refuses 8 settings, guarantees the victim 64 blocks, and limits another tenant to 64 blocks and 4 records.
  - The capped tenant stops at both limits. The filler then fills the volume.
  - The victim's subdomain writes 64 blocks. The host checks the volume and each owner's quota record.
- **Mutations.** See the milestone record.
