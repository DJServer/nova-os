# Milestone 110 — AP IPC acceptance

Built on `main` at `9493481`. [ADR 0110](../adr/0110-ap-ipc.md) serves IPC between AP tasks on the AP that runs the caller. A receive that must wait parks its task off every run queue, and the peer's send or exit queues it again on the waker's CPU. It is the third step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The AP that runs a task serves its IPC calls. | In an IPC batch, the AP that ran the slice serves send, receive and receive-wait on the pair's channel under its lock. The BSP's service queue stays empty, and a forwarded call fails the probe. With 256 vCPUs: `AP IPC: 4 pairs exchanged 128 messages on 15 APs; 90 receives parked and 90 woken, 79 on another CPU; 4 receivers saw the sender's exit; 48 frames reclaimed.` |
| A blocking receive waits off the run queues and is woken exactly once. | The wait states hand a parked task to exactly one CPU, even when the reply arrives before the parking AP released the task. The probe requires as many wakes as parks, and the four-, eight-, 16- and 256-vCPU guests all pass. Host tests deliver to a parked receiver and to one that is still parking. |
| A task's exit revokes its channel and wakes its peer. | Each client's exit closes its sides, and each echo task's waiting receive returns Closed. The probe requires one Closed per pair and checks that every echo task saw all 16 words. A host test checks Closed on both sides after an exit. |
| Concurrent use loses no message and no wakeup. | Host test: 64 pairs exchange 200 rounds each on four threads with per-CPU queues and stealing. Every task ends with the full count. |

## Reproduce

- `cargo xtask test-cpu-scale` and `cargo xtask test-cpu-topology` run the AP probes on 4, 8, 16 and 256 vCPUs. The serial logs are in `target/genesis/`.
- `cargo test -p nova-tests --test smp` runs the channel tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-08, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 213 host tests and every QEMU scenario passed. The four- and eight-vCPU guests reported `AP IPC: 2 pairs exchanged 64 messages on 3 APs; 57 receives parked and 57 woken, 44 on another CPU; 2 receivers saw the sender's exit; 24 frames reclaimed.` and `AP IPC: 4 pairs exchanged 128 messages on 7 APs; 91 receives parked and 91 woken, 79 on another CPU; 4 receivers saw the sender's exit; 48 frames reclaimed.` The 16-vCPU guest reported 89 parks and 89 wakes, 80 of them on another CPU, on 13 APs. The 256-vCPU guest reported the line above and reached the prompt in 20.8 s, and the 16-vCPU guest in 3.1 s. |
| `cargo xtask test-cpu-scale` | Exit 0, QEMU exit status 59 for both guests, before the full run. The 256-vCPU guest reported 84 parks and 84 wakes, 77 on another CPU, on 12 APs. The 16-vCPU guest reported 88 parks and 88 wakes, 79 on another CPU, on 12 APs, and reached the prompt in 3.3 s. |
| Mutations | Four mutations were caught. With a woken peer never queued, with the woken reply not written into the resumed task's context, and with an exit that does not wake the parked peer, `cargo xtask test-cpu-scale` found no successful `AP IPC` line from the 256-vCPU guest; in the last case the guest reported `AP IPC: kept the tasks reserved (tasks did not finish).` With `Channel::parked` ignoring a reply that arrived while parking, host test `a_reply_that_arrives_while_parking_is_queued_by_the_parker` failed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Only the AP probe pairs use AP channels, with fixed handles and no capability table. Ordinary tasks still run on the BSP with their capabilities, mailboxes and revocation. Running them on APs, and placing and balancing them across the per-CPU queues, remain for item 7.
