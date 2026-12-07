# Milestone 090 — Desktop restart after a server fault acceptance

Built on `main` at `dc90a063f392026de95675afcaf7e44700343074`. [ADR 0090](../adr/0090-desktop-restart.md) defines the supervisor, the restart rule, the test trigger and the test.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A faulting server restarts. | After `User FAULT: task=1 vector=6` the console printed `Desktop faulted; restarting (1 of 2).`, and the restarted server attached the display, created two surfaces, started two clients and reported both clients' first frames. |
| The restart budget is bounded. | The second fault printed `restarting (2 of 2)`. The third printed `Desktop faulted and could not restart.` and returned to the prompt. |
| Nothing survives a faulted run. | Across the three runs the guest printed three display releases, six buffer destructions and six client cancellations before each restart or the final prompt. |
| Only server faults restart. | The client fault of the Milestone 086 phase still ends with `Desktop closed.` after Escape. Recording any task's fault as the server's turned that run into a restart, and the guest failed. |
| Each `run desktop` has its own budget. | A later `run desktop` restarted once more after a fault, and the restarted server closed normally on Escape with `Desktop closed.`. |
| The trigger exists only in the test image. | The grave-accent fault is compiled only with the user feature `desktop-fault-probe`, which only the desktop probe image enables. |
| Preserve earlier behavior. | Every desktop phase of Milestones 085 to 088 and every other console, storage, network and SMP scenario pass. |

## Reproduce

- `cargo xtask test-desktop` runs all desktop phases, including the restarts. The serial log is in `target/genesis/serial-console-desktop-probe.desktop.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test-desktop`, twice alone and once within `cargo xtask test` on the final code | Exit 0 each time, and QEMU exited 59 after `halt`. |
| `cargo xtask test` | Exit 0 on the second run. All 157 host tests and 82 QEMU scenarios passed, the desktop guest among them. The first run stopped at `repository index has expired` in the network repository fixture: the host slept during the run, which took three hours instead of about twelve minutes, and the fixture's ten-minute validity window ran out. |
| Mutations | With no restarts allowed, the guest never printed `restarting (1 of 2)`. Without counting restarts, it printed `restarting (1 of 2)` again and never `restarting (2 of 2)`. Without resetting the budget for a new command, the fourth run gave up instead of restarting. Recording any task's fault as the server's broke the client phase. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The boot console supervises the desktop instead of `init`. The budget counts faults per `run desktop`, without a time window or backoff, and only server faults restart: a server that exits with an error status ends the desktop. Clients are not restarted on their own. The reference PC has not run the desktop.
