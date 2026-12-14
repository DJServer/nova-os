# 138 — Manager scale and maintainability

[ADR 0138](../adr/0138-manager-scale.md) describes the limits and configuration. The lifecycle implementation is `66ff484`. [Instructions](../TESTING.md#manager-release-scale) reproduce the two-boot scenario. The final combined verification is tracked in [139](139-release-acceptance.md).

## Operator lifecycle

- On one 128 MiB QEMU guest create 64 named tenants with frame and block policies through the console. The first tenant has a configured child, two I/O limits set to u64::MAX, CPU settings and a record limit. Its serialized record exceeded the former 160-byte line buffer. The manager rejected a 65th tenant.
- Check the complete list and all 64 usage reports. The 4,925-byte configuration exceeds the former 4 KiB maximum. The first reopened disk had 2,240 blocks reserved including metadata. On a second boot the manager printed `Manager: 64 of 64 tenants started from /data/manager/tenants.conf.` The child was present under the first tenant and all settings matched.
- While removing the other 63, t00 remained runnable. Its CPU counter rose from 971,528 to 6,960,947 us. After the last teardown the reopened volume had a 27-byte configuration, zero reserved blocks, default quotas for all 64 owners and none of their directories. The V2 consistency check passed. Both guests exited 59. Peak kernel stack use reported on the second boot was 162,832 of 262,144 bytes.
- The manager uses a separate 256 KiB user stack. Compile-time checks bound each manager table to 24 KiB and its serialization buffer to 33 KiB. A live table, candidate and text together fit in 81 KiB. This arithmetic excludes call frames and compiler temporaries. There is no measurement of user stack high water. The configured child is a placement option, without independent disk ownership or an arbitrary-depth configuration language.

## Extractions and compatibility

The full pre-extraction run passed 385 host tests and 116 expected guest exits. The extracted source passed 36 domain, 41 SMP and 23 V2 tests and test-disk-io with exit 59. The separate timing test is opt-in. Tests cover the related extractions together. The two image interfaces in abi/src/user.rs and abi/src/args.rs and the ELF definitions are unchanged from 136. Existing manager and migration scenarios exercise older formats. A manager predating 138 cannot load records with the optional placement key.

- BSP task gate dispatch and scheduling decisions moved to tasks/dispatch.rs and tasks/scheduling.rs. Ownership and lock boundaries stay with Runtime.
- Page-table object mappings and invalidation generation moved to paging/object_pages.rs. Read-only domain accounting moved to tasks/domains/accounting.rs. V2 name hashing and directory entry encoding moved to storage/v2/entries.rs.
- The scale scenario keeps serial sequencing in test, with live assertions in verify_running and independent disk assertions in verify_disk. [ABI source map](../specifications/ABI.md#source-boundaries-after-138) distinguishes implementation helpers from contracts.
- Deferred splits include desktop application orchestration, mutable quota propagation and V2 transaction ownership. The desktop is frozen during tenant stabilization. The latter two share rollback state and need a dedicated invariant review before moving mutation boundaries. No claim of complete module decomposition or universal binary compatibility.
