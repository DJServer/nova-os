# Milestone 132 — Resource accounting hardening

Local acceptance on 12 December 2026, based on `101f331`. This implements [ADR 0132](../adr/0132-resource-accounting.md) for [audit findings P0-01 and P0-02](../audits/2026-12-12-tenant-isolation.md). The baseline audit and its diagnostic patch describe the original revision.

## Regression evidence

Before the fix, the request-share and block-reservation tests panicked on addition in test builds. In release builds both returned success for an impossible guarantee. Both test commands exited 101. With the fix, the same requests return Overcommit. The kernel translates this to TASK_OVERCOMMIT. The admission rules use the parent's remaining budget and the volume's actual data area.

| Test | Acceptance evidence |
| --- | --- |
| accounting_rejects_wrapped_sibling_guarantees | Reject maximal sibling shares in both I/O units, CPU and frames. Preserve child and parent I/O records. Refuse an extra maximal frame demand when one frame is in use. |
| accounting_sibling_updates_match_wide_model | 4,096 deterministic updates across four siblings at capacities 100 and u64::MAX match a u128 model for CPU, sector and frame guarantees. |
| accounting_refusal_preserves_disk_state | Reopen the volume after rejecting extreme replacement values. Compare generation, free blocks, reserved blocks and the old quota. |
| accounting_disk_updates_match_wide_model | 256 deterministic replacements on a single leaf exercise exact fit, one beyond capacity, zero, near-maximum and random guarantees. Compare each result and total with a u128 model. |
| accounting_refuses_sealed_wrapped_quota_without_rewriting_it | Recreate an old writer's wrapped record with correct CRCs. Lookup, full check and both setters reject it without changing either slot. A sealed total beyond free space fails at open without rollback. |

Run the [host commands](../TESTING.md) in both profiles. CI also runs the accounting filter in release mode. Existing revision-zero volumes remain read-only until migration. Open checks the aggregate, quota lookup checks individual records, and the full volume check reconciles all owners. A damaged record may remain undetected until accessed or checked.

## Guest evidence

The focused runs used Rust 1.100.1, macOS arm64, QEMU 11.1.4, x86_64 Q35/TCG with UEFI, one vCPU and 128 MiB RAM. Each guest exited with the expected status 59. These are observations of one run per scenario.

- `cargo xtask test-disk-quotas` rejected a maximal guarantee after the victim's reservation. The capped tenant reached 64 blocks and 4 records. After shutdown the host reopened the 2 MiB v2 volume, verified the tree and quota records, and found 95 blocks free and 32 reserved for the victim's tree. The rejected owner retained no guarantee.
- `cargo xtask test-disk-io` rejected maximal request and sector guarantees for the adversary after the victim's guarantees were installed. The victim reached both guarantees. The limited tenant peaked at 112 sectors against 107 configured. Charging after service permits overshoot under [ADR 0130](../adr/0130-disk-io.md). Strict dispatch limits and sibling scheduling remain [Milestone 137](132-139-stabilization.md#m137).

Selected serial lines follow.

```text
Disk quotas: the capped tenant held 64 blocks and 4 records, the filler took 280 blocks, and the victim then wrote 64; 9 settings refused.
Disk I/O result: capacity 17 858; starved 0 37; guarantee 8 429; kept 18 877; held 10 472; limit 2 107; peak 2 112; refused 7.
```

The scope is one resource update at a time. Partial multi-field changes and teardown reservations remain open under milestones 133 and 134. Reference hardware and remote CI are outside this local evidence.

## Integration run

The final `cargo xtask check` and `cargo xtask test` both returned zero. The full run passed 371 host tests, logged 114 QEMU exit statuses and verified the ordinary image separately. The five accounting tests also passed in release mode. The first suite attempt stopped when the sandbox denied the local Python fixture a loopback socket. A complete rerun with permission to bind the fixture passed. QEMU twice warned that the selected AMD model did not support the requested two-way SMT topology. Physical SMT coverage remains open.

This run again rejected nine disk settings and seven I/O settings. With a different measured device capacity the I/O peak stayed within the configured sector limit. The earlier overshoot remains relevant to Milestone 137.

```text
Disk I/O result: capacity 21 1074; starved 0 37; guarantee 10 537; kept 17 841; held 11 544; limit 2 134; peak 2 104; refused 7.
Acceptance: four tasks retired, replies 42 and 118, CPL=0 HLT=1 IF=0
```
