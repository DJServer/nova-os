# ADR 0170 — Compare least slack in the reference model

Run `cargo test --locked -p nova-tests --test cpu_reference -- --nocapture`.
December 17, 2026. Six tests passed. Clippy passed with warnings denied.

The common deadline lets the model order guarantees by descending
ceil(remaining service / min(ready workers, CPUs)). Equal scores keep
domain order. Both policies distribute spare capacity by weight.
A two-CPU pool over ten steps serves one serial reservation, one
two-worker reservation and a best-effort tenant with two workers.
Sweep all positive feasible integer pairs in both domain orders.
Reservations have limits equal to their guarantees in this sweep.

| Model policy | Cases | Misses | Total unmet CPU units | Worst ordinary wait |
| --- | --- | --- | --- | --- |
| Guaranteed first, domain order | 290 | 45 | 95 | 10 |
| Least slack | 290 | 0 | 0 | 10 |

For example, running an eight-unit parallel reservation first consumes
four steps, leaving six for a serial tenant needing nine. A fully
reserved pool can starve ordinary work for the entire period with either
policy. Include explicit reservations for progress-critical services.

Replay the M164 and M165 period lengths of 144355, 162402 and 148603 µs
plus nominal 100000 on 16 modeled CPUs with two uncapped victim workers
and 64 ordinary workers. Both policies deliver two CPU units per step
to the victim. Neither reproduces measured stalls. The model omits
scheduler overhead, nested domains, vCPU suspension and locality.
Domain order approximates a possible tie order and is not the kernel's
actual run queue trace.

Keep urgency experimental. It improves this serial/parallel grid but
does not explain lost service in QEMU. Before changing production
ordering, measure runnable parallelism and dispatch delays per domain,
include ancestor placement and bound the cost under the runtime lock.
