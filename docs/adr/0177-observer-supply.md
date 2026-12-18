# D17 — Admit against task-serving CPU supply

The diagnostic observer runs on one AP throughout the program. The
domain tree is created before that AP is claimed. Reserve one period
when observation is enabled and an AP exists. Waiting for an observer
identity at creation would wait for a request that has not been sent.

Keep the root limit at installed capacity so topology and workload size
do not change between paired runs. Reduce the root guarantee to supply
available for tasks. SYSTEM consumes its usual share of that guarantee.
The existing ancestor admission check rejects additional reservations.
A boot without the observer reserves nothing extra. This is conservative
if observation starts late. Dynamic observation would require an atomic
capacity change before enabling it.

Test the exact boundary, failed admission and refund with two periods
of installed capacity and one available. In the guest, reject a request
that spends the SYSTEM share of available capacity and report both
values. The host checks them against the requested guest topology.
