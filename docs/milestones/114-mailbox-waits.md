# Milestone 114 — Mailbox waits acceptance

Built on `main` at `55d311b`. [ADR 0114](../adr/0114-mailbox-waits.md) lets ordinary tasks wait on an empty tenant mailbox through `TASK_MAILBOX_WAIT` (67), on the BSP and from lent slices on APs. A waiting task is parked off the run queues. A send hands it its value, and the mailbox's end answers it with not found. When every live task waits, the BSP answers the parked waiter with the lowest slot with empty. This is the seventh step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A wait on an empty mailbox takes no CPU time until a value arrives. | Four-vCPU tenant guest: lent slices fell from 11623 in Milestone 113 to 147, and slices that ended at a served yield from 11579 to 64. 68 slices ended at a mailbox wait served on an AP. |
| A send hands its value to the waiter. | The relay and the supervisor wait on both sides of 8 exchanges. The harness requires all 32 send and receive lines in order, and the supervisor checks each reply. The 64 echo tasks answer as before. |
| The mailbox's end answers the wait. | Destroying the relay's request mailbox ends its wait with not found: `Mailbox destroy: handle=6 revoked=1` followed by `Mailbox wait: handle=6 ended`. The relay then exits cleanly. |
| One waiter per mailbox. | The supervisor's second wait on the relay's request mailbox returns busy. |
| No deadlock stops the kernel. | Once the relay waits, the supervisor's wait on a mailbox that no task sends to ends empty: `Mailbox wait: handle=8 empty`. |
| Waits work from lent slices. | The tenant guest reports `68 at a served mailbox wait`. The harness checks that served yields, served waits, restarted calls, faults and preemptions add up to the slices. |

## Reproduce

- `cargo xtask test-domains` and `cargo xtask test-tenants` run the one- and four-vCPU guests. Serial logs are in `target/genesis/`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-09, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 238 host tests and every QEMU scenario passed. Four-vCPU domain guest: `AP loans: 49 slices of ordinary tasks ran on 2 APs; the APs served 36 system calls, 36 slices ended at a served yield and 0 at a served mailbox wait; 6 system calls and 0 faults restart on the BSP, 4 of the calls given back for a recall; 7 slices were preempted; the BSP recalled 10 running and cancelled 0 offered.` Four-vCPU tenant guest: `AP loans: 147 slices of ordinary tasks ran on 2 APs; the APs served 211 system calls, 64 slices ended at a served yield and 68 at a served mailbox wait; 6 system calls and 0 faults restart on the BSP, 2 of the calls given back for a recall; 9 slices were preempted; the BSP recalled 2 running and cancelled 0 offered.` Its observer checked 2985 snapshots, and 5806 of the lock's 19868 acquisitions waited. The 256-vCPU guest reached the prompt in 21.3 s and the 16-vCPU guest in 3.1 s. |
| Mutations | Six of seven mutations were caught:<br>- **No delivery.** With sends leaving the value in the mailbox, the domain and tenant supervisors never completed.<br>- **No end.** With a destroy leaving its waiter parked, the relay never exited, and the domain guest missed its second prompt.<br>- **No deadlock break.** With every task waiting, `take_any` found no task to run, and the domain guest missed its second prompt.<br>- **Two waiters.** With a second wait accepted, the supervisor parked beside the relay, and the domain guest missed its second prompt.<br>- **No cancel.** With a retired waiter left on its mailbox, the domain and tenant guests missed their second prompt.<br>- **Highest slot first.** With the deadlock break answering the relay instead of the supervisor, the domain supervisor did not complete.<br>**Survived: drop a stored answer.** With an answer that arrived while the waiter was still lent dropped on its return, every test passed. A send must reach the lock between an AP's served wait and that AP's return, and no run hit that window. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **Record size.** A second saved context for parked tasks pushed a paged task record past its 4 KiB page, and a compile-time assertion stopped the build. Parked and runnable tasks now share the one saved-context field, and a `parked` flag tells them apart.
- **The BSP pulls work back.** With no idle loop, a BSP whose task waits takes back a lent task to run. In the four-vCPU domain guest, the relay's waits therefore ran on the BSP, and no wait was served on an AP. An idle BSP that leaves lent tasks on their APs remains for item 7.
- **Non-deterministic order.** The supervisor's wait on the idle mailbox may print before or after the relay's last wait. Only its empty answer is ordered after the relay's wait, and the harness checks that order.
- **Uncovered: answers that arrive while lent.** See the surviving mutation.

## Scope

Waits have no timeout, and the legacy IPC gate keeps its own blocking receive. Calls that use the frame window, devices or the RTC still execute on the BSP. Serving them on APs needs per-CPU frame windows, a shootdown for object pages and the drivers kept on the BSP. That work remains for item 7.
