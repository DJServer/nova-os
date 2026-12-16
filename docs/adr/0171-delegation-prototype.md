# ADR 0171 — Prototype scoped IPC charging

The [host experiment](../../tests/tests/domains/delegation.rs) uses
NovaOS domain identities, rights checks, cycle accounting and the
single-word mailbox. Run `cargo test --locked -p nova-tests --test domains`.
On December 17 both delegation cases passed in a 42-test run with the
optional timing benchmark ignored. Clippy passed with warnings denied.

Keep a bounded, non-copyable grant alongside the pending message. The
payload cannot select who pays. The trusted manager checks CONFIGURE
at prototype issuance. The worker receives no such right. Queue failure
returns the unused grant. A cancelled queued request yields its residual
at most once. Revocation blocks further spending. A nested call borrows
the original remaining budget. Validate the live payer generation before
receipt and charge. Restore the worker's previous payer on return or
unwind. Alternating A/B/A spends 20/10 cycles and the root totals 30
with no service charges. Reusing a destroyed slot cannot inherit a request.

This is a host prototype only. The supplied cycle counts are test inputs.
Production needs a dedicated delegation capability, issuance against the
parent reservation, authenticated endpoint binding, deadline and depth
bounds, durable settlement and explicit cleanup by a surviving supervisor.
Host unwinding models a lost worker. Kernel panic aborts cannot rely on
destructors. No wire format, new syscall, PostgreSQL or Nginx integration
is implied. Normal guest charges remain task-owned.
