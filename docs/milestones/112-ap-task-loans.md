# Milestone 112 — AP task loans acceptance

Built on `main` at `8559853`. [ADR 0112](../adr/0112-ap-task-loans.md) lends ordinary tasks' user slices to idle APs. The BSP offers a runnable paged task to an idle AP at the PIT tick and at yields. The AP runs it in user mode until its slice ends, a system call or a fault. It then returns the task to the BSP, which restarts the call or the fault. The BSP recalls a lent task before it edits the task's address space, runs it or retires it. This is the fifth step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Ordinary tasks run user code on APs. | With four vCPUs, the domain supervisor reports `AP loans: 16 slices of ordinary tasks ran on 2 APs; …` and the 64-tenant guest reports 7411 slices. |
| User state survives a handoff. | Two tenant tasks each fold 8,000,000 xorshift rounds without a system call while timer slices move them between the BSP and the APs. Both match the precomputed checksum, which a host test confirms: `Domains: two tenant tasks computed matching checksums.` |
| A slice that ends in a system call or fault restarts on the BSP. | The AP rewinds RIP over the `int` instruction and returns the task. Every other tenant call in both guests completed on the BSP: 11 and 7409 calls restarted. |
| The BSP can take a task back. | A `busy` tenant task computes forever. While idle APs take its slices, the supervisor grants it a buffer, revokes the buffer and destroys its tenant. `wait` returns `TASK_CANCELLED`. The domain guest reports `the BSP recalled 4 running`. |
| A lent task is never scheduled twice. | `set_runnable` asserts the task is not lent. The runtime observer checks on every snapshot that a lent task is live, not runnable and recorded as its AP's loan. |
| A single CPU lends nothing. | The single-vCPU runs of every scenario must not print `AP loans: `. Programs without paged slots, such as the task demo, lend nothing. |

## Reproduce

- `cargo xtask test-domains` runs the supervisor on one and four vCPUs. `cargo xtask test-tenants` runs the four-vCPU tenant guest. Serial logs are in `target/genesis/`.
- `cargo test -p nova-tests --test domains` checks the compute checksum.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-08, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 223 host tests and every QEMU scenario passed. Four-vCPU domain guest: `AP loans: 16 slices of ordinary tasks ran on 2 APs; 11 system calls and 0 faults restart on the BSP, 5 slices were preempted; the BSP recalled 4 running and cancelled 0 offered.` Its observer checked 2772 snapshots. Four-vCPU tenant guest: 7411 slices, 7409 system calls, 2 preempted. Its observer checked 10034 snapshots of up to 66 live tasks, with 65429 lock acquisitions and 27410 waits. The 256-vCPU guest reached the prompt in 33.8 s and the 16-vCPU guest in 3.8 s. An earlier full run failed on the storage test race described below. |
| Mutations | Four mutations were caught:<br>- **No rewind.** With RIP not rewound, the tenant guest reported `the scale scenario did not complete`.<br>- **Never started.** With the AP never taking an offer, the four-vCPU domain guest did not reach its second prompt.<br>- **Retire before recall.** With retirement before the recall, the four-vCPU domain guest did not reach its second prompt.<br>- **Edit while lent.** With the address-space recall removed, the supervisor failed at `grant the busy task a buffer`.<br>The last two survived until the `busy` step was added. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **Uncovered paths.** In the first scenarios no lent task was ever retired or edited while on an AP, so mutations of both recall points survived. The `busy` step now covers them.
- **Slice length.** At 1,000,000 TSC ticks no slice was preempted under TCG. `SLICE_TICKS` is now 250,000.
- **Storage test race.** On one CPU, a PIT tick between `hello.elf`'s single-byte writes let the shell print `Task wait: id=2 blocked` inside the child's line. Two `hello` checks now drop that line, as the other storage checks already did.
- **Mixed build.** One tenant log showed `ud2` faults. It came from a build that ran while the working tree was being moved onto the new `main`. A run on the final tree was clean.

## Scope

System calls and faults are still served on the BSP, so a task whose slices end in calls gains little. Serving them on the AP needs per-CPU current-task lookup in the trap paths, per-CPU frame windows and the BSP-bound drivers kept on the BSP. That work remains for item 7, as do per-CPU placement and CPU time accounting.
