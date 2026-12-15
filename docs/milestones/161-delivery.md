# M161 — Repeated delivery, December 15, 2026

Use [the matrix](../TESTING.md#m161--repeat-cpu-and-storage-delivery)
on the [M159 host](159-160-local.md), with 128 MiB per boot.
[Selected records](../measurements/161-local.txt) include the period
image hash, failures and the raw periods. The kernel was dc19a4e.

The initial matrix returned 1 with 14 successes and one failure. All
three instruction-clock disks passed. In ordinary QEMU time the third
disk run delivered 8 requests, 384 sectors and 4096 bytes at minimum
in the guaranteed phase against 10 requests and 492 sectors. Its
average of 15 and 715 hid the short period. Preserve this failure.

All nine CPU runs passed the existing checks. The full-period phase
runs four churning workers. On 16 vCPUs the minima were 150862,
205497 and 214438 CPU µs against 140000. The separate fixed-work
phase runs two victim workers and includes startup and exit. It
averaged below 1.4 CPUs on all three 16-vCPU runs. These workloads
answer different questions. Neither cancels the other result.
