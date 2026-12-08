# Desktop acceptance — Pointer hover

Built on `main` at `4a64e2873e6dc13ddcdac17b62063f7464fa8a3a`, which integrates Milestone 111 and the resizable-window change. [Desktop hover decision](../adr/gui-pointer-hover.md)

| Criterion | Evidence |
| --- | --- |
| Route hover to the visible client, without taking focus. | Host geometry tests move over the rear window, an occluding title bar, and the front surface. The rear window can receive hover while keyboard focus stays in front. |
| Keep drag and hover separate. | The host test verifies that hover stops while a primary-button grab is active and resumes on release. The desktop guest repeats the existing clipped surface drag and window resize cases. |
| Bound the hover queue and validate the protocol. | Host tests exercise event encoding, refuse older surface versions, queue hover only on an empty ring, and keep ordinary key input available alongside a hover update. |
| Show hover and departure on screen. | The pointer visits both notes rows without a button press and moves to the title bar. QEMU captures check each highlighted row, the other row's background and the cleared highlight. |

## Reproduce

- `cargo test --locked -p nova-tests --test surface --test pointer --test display` checks the routing model, compositor and event protocol.
- `cargo xtask test-desktop` drives the pointer in QEMU and writes `desktop-hover-first.ppm`, `desktop-hover-second.ppm` and `desktop-hover-left.ppm` next to the probe image under `target/genesis`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-08, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The desktop guest used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| Focused host tests | Exit 0. All 32 display, pointer and surface tests passed. |
| `cargo xtask test-desktop` | Exit 0. QEMU exited 59 after `halt`. The first and second row captures showed the expected highlight and the departure capture showed both rows restored. |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding check matrix passed. |
| `cargo xtask test` | Exit 0 with the default host test runner. All 222 host tests and 88 QEMU scenarios passed, including two domain runs, the 64-tenant scenario on four vCPUs, AP probes on up to 256 vCPUs, the signed repository dependency guest and ordinary boot. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Integration retries

The first full run stopped after 79 completed guests when the signed repository guest reported `guest UTC clock unavailable`. The same failure class is recorded in [Milestone 076](076-shared-tlb.md). The next run stopped at the host work-stealing test's minimum count. With the host test harness set to run serially, all host tests passed, then the domain guest exposed a grant-order race after 34 completed guests.

A separate test change lets every worker attempt its initial steal before CPU 0 can drain the intake and grants the echo task permission to reply before granting permission to consume the queued request. All 33 host SMP tests passed and the focused domain guest completed both supervisor runs and exited 59.

## Scope

Hover is a best-effort current-position hint. Clients keep their existing fixed-size surfaces. Keyboard focus and grab ownership use the existing compositor policy. Validation was in QEMU.
