# Milestone 113 — AP served calls acceptance

Built on `main` at `c67a2a0` and rebased onto `effbf35`, which adds the desktop application launcher. [ADR 0113](../adr/0113-ap-served-calls.md) serves a lent task's mailbox sends, receives and yields on the AP that runs it. The AP serves them under the kernel lock, which it polls and gives up when the BSP recalls the task. After each slice, the AP takes its next task from the run queue. A task whose call or fault restarts on the BSP is not lent again until the BSP ran it. This is the sixth step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| APs serve calls that need only the runtime. | Four-vCPU domain guest: `the APs served 132 system calls`. 64-tenant guest: 14510 served against 36 restarted on the BSP, where Milestone 112 restarted 7409. |
| Served calls keep their semantics. | A relay task answers 8 requests through two tenant mailboxes. The harness requires all 32 send and receive lines in order, and the supervisor checks each reply. The tenant guest's 64 echo tasks answer as before. |
| The AP never deadlocks with a recalling BSP. | `try_lock` takes no ticket when it fails. A recall raises `wanted`, and the polling AP gives the call back: `3 of the calls given back for a recall` in the domain guest and 4 in the tenant guest. Host tests cover `try_lock`. |
| A restarted call reaches the BSP. | Tasks that restart a call are skipped by lending until the BSP ran them. Every supervisor step that spawns, configures, grants or tears down completes on four vCPUs. |
| Lines from different CPUs stay whole and in order. | Mailbox reports print under the kernel lock, and whole console writes hold the COM1 transmit lock. The domain harness's ordered checks pass on four vCPUs. |
| Every slice is counted once. | The harness checks that served yields, restarted calls, faults and preemptions add up to the slices. |

## Reproduce

- `cargo xtask test-domains` and `cargo xtask test-tenants` run the four-vCPU guests. Serial logs are in `target/genesis/`.
- `cargo test -p nova-tests --test smp kernel_lock` runs the lock tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-09, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 236 host tests and every QEMU scenario passed. Four-vCPU domain guest: `AP loans: 121 slices of ordinary tasks ran on 2 APs; the APs served 132 system calls, and 110 slices ended at a served yield; 6 system calls and 0 faults restart on the BSP, 3 of the calls given back for a recall; 5 slices were preempted; the BSP recalled 10 running and cancelled 0 offered.` Four-vCPU tenant guest: 11623 slices, 14510 calls served, 11579 slices ended at a served yield, 36 calls restarted, 4 given back for a recall. Its observer checked 12009 snapshots, and 51949 of the lock's 91919 acquisitions waited. The 256-vCPU guest reached the prompt in 24.6 s and the 16-vCPU guest in 3.2 s. |
| Mutations | Five of six mutations were caught:<br>- **Ignore `wanted`.** With the AP polling past a recall, the tenant guest deadlocked before its second prompt.<br>- **No restart flag.** With restarted tasks lent again, the domain guest hung before its second prompt.<br>- **Wrong caller.** With calls served for the next slot, the relay never got its requests, and the domain guest stopped.<br>- **No reports.** With served calls unreported, the domain harness missed `Mailbox receive: handle=1 value=41`.<br>- **`try_lock` always succeeds.** Host test `a_try_lock_succeeds_only_on_a_free_lock` failed, and the overlap tests hung.<br>**Survived: no root reload.** Without the reload after taking the lock, every test passed. The stale translation is not observable here, because no mailbox record page is unmapped while an AP serves a call on it. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |
| After the rebase | `cargo xtask check`, `cargo xtask test-desktop`, `cargo xtask test-domains` and the `nova-tests` host tests passed on the combined tree. |

## Findings

- **Ping-pong.** In the first version, a task whose call had to restart on the BSP went straight back to an AP that had just returned it. A supervisor child that created domains never reached the BSP, and the domain guest hung. The restart flag fixed it.
- **Grower race.** The tenant scale scenario's grower could be torn down before it printed its report once its heap calls ran beside the supervisor. Waiting for frames to drop was ambiguous on one vCPU, because growth passes through every value. The grower now trades a page for a subdomain, and the supervisor waits for the domain count.
- **Idle announcement.** An AP that offered itself a task must not announce idleness before it starts that task. Otherwise the BSP could offer it a second task, and the free-record assertion would stop the kernel. The serve loop skips the announcement while its offer is pending.
- **Uncovered: the root reload.** Its effect on stale object-page translations is not tested; see the surviving mutation.

## Scope

Calls that use the frame window, devices, the RTC or blocking waits still execute on the BSP. Serving them on APs needs per-CPU frame windows, a shootdown for object pages and the drivers kept on the BSP. That work remains for item 7.
