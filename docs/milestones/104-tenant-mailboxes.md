# Milestone 104 — Tenant mailboxes acceptance

Built on `main` at `fd3f538`. [ADR 0104](../adr/0104-tenant-mailboxes.md) adds mailboxes that the domain supervisor's tasks create in a tenant's domain, kept in kernel object memory and charged to that domain. With them, every kernel object kind of roadmap item 6 is in kernel object memory.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A tenant's mailboxes are charged to it and bounded by its quota. | The domain guest limits a tenant to two mailboxes and reports `Mailbox create: handle=1 domain=2` and `handle=2`. A third create is refused with over limit (39). The tenant is charged 2 Mailboxes entries and 2 frames before it runs a task. Its teardown reports `frames=14`: its task's 10, the task's table and record, and the two mailbox records. |
| Grants carry rights and are charged to the grantee. | The supervisor grants the echo task receive on mailbox 1 and send on mailbox 2. The tenant is charged 2 grants, and a second grant to the same task is refused with busy (3). The echo task is denied a send on its receive grant. |
| Values travel through the mailboxes. | `Mailbox send: handle=1 value=41`, `Mailbox receive: handle=1 value=41`, `Mailbox send: handle=2 value=42` and `Mailbox receive: handle=2 value=42` appear in order. A second send to a full mailbox is refused with busy (3). |
| Teardown removes mailboxes with their domain. | Destroying the tenant reports `Mailbox release` for both grants as the echo task retires, then `Mailbox destroy` for both mailboxes before `Domain destroy`. Sends to both handles then return not found (2). The root holds its starting 11 frames again at the end. |
| Guaranteed mailboxes stay protected. | In a pool limited to three mailboxes with the victim guaranteed one, the adversary creates 2 and is refused the third with busy (3), and the victim then creates its mailbox. |
| Preserve earlier behavior. | Every console, desktop, domain, storage, network and SMP scenario passes. |

## Reproduce

- `cargo xtask test-domains` runs the domain supervisor twice in one boot. The serial log is in `target/genesis/serial-console-domains-probe.domains.serial`.
- `cargo test -p nova-tests --test objects` checks the 4096-page object layout.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM unless stated.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 194 host tests and every QEMU scenario passed. |
| `cargo xtask test-domains` | Exit 0, QEMU exit status 59 after two runs. |
| Mutations | Four mutations were caught by `cargo xtask test-domains`. Without the record frame charged, the kernel's check that domain charges match the frames held panicked. Without the removed domains' mailboxes destroyed, freeing the removed domain panicked with `a destroyed domain kept a charge`. Without the send right checked, the echo task reported `a receive grant allowed a send`. With a retired grantee keeping its grants, freeing the removed domain panicked with `a destroyed domain kept a charge`. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Send and receive do not block, and a mailbox holds one value. The fixed service mailboxes and init's child channels are unchanged. The 64-tenant scale scenario of roadmap item 6 remains.
