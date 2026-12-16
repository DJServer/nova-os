# M168 — Dispatch and wake accounting

December 16–17, 2026. Same [M165 host](165-cpu-contract.md).
Run the commands in [ADR 0168](../adr/0168-local-dispatch.md). The
guest timing values below describe individual QEMU TCG boots only.
One cold boot per topology and variant, 128 MiB, two threads per
core. Each pair is minimum CPU service / longest period in µs.
Target at least 140000 / at most 125000. Keep boot timeouts and
zero-service periods as failures.

| Variant | 8 | 12 | 24 | 32 |
| --- | --- | --- | --- | --- |
| [M166](../measurements/166-topologies.txt) | 184632 / 106363 | 163897 / 105951 | timeout | timeout |
| [A, poll on every settlement](../measurements/168a-local.txt) | 164815 / 104294 | 167312 / 104939 | 0 / 125791 | 0 / 321922 |
| [B, local continuation](../measurements/168b-local.txt) | 189964 / 103694 | 118170 / 103148 | 96550 / 102089 | 0 / 141514 |
| [C, preserve idle wake](../measurements/168c-local.txt) | 191915 / 104447 | 182108 / 102049 | 0 / 284821 | 55281 / 177032 |
| [D, long queues only](../measurements/168d-local.txt) | 187551 / 104152 | 180921 / 103344 | 0 / 180971 | timeout after 0 / 133691 |

A failed the guest's minimum of ten complete periods at 32 CPUs.
B and C finished the guest scenario but missed host requirements.
B also failed the legacy wake ratio at 44 AP to 88 PIT on the first
full suite. B's five wake boots included a nine-period run and a
12914 µs calibration sample. C still had nine periods once and
another mixed ratio miss at 47 AP to 97 PIT. The last number includes
throttle-only sleeps. The final version separates these as in ADR 0168.

## Regression evidence

The second full suite passed 410 host tests with one ignored admission
benchmark and 118 QEMU exits including intentional panic 35. The last
guest reported four tasks retired, replies 42 and 118, CPL=0 HLT=1 IF=0.
The queued harness used the previous mixed wake check. The guest emitted
54 AP and 77 PIT, including 2 AP and 64 PIT without a loan. Exercise the
updated verifier separately with test-wakes. The additional matrices are
outside the default suite. Physical validation remains outstanding.

Final D passed cargo xtask check, 44 SMP and 20 xtask host tests.
All five new test-wakes boots passed with exit 59. The extended matrix
failed at 24 and 32. At 32 the serial log advanced beyond the initial
spawn stage and contained one deficient period report before timeout.
Keep these cases open. A local continuation only avoids redispatch for
an uncontested slice. Queue transfers still require lifecycle locking.

The final four profile boots exited 59 on 256 MiB. At 16 vCPUs without
the observer, p99 upper bounds for wait/hold were 3.145/0.655 ms versus
[M159](../measurements/159-local.txt) 3.661/0.784 ms and
[M160](../measurements/160-local.txt) 2.619/0.524 ms. B had 18.869/0.655
ms. The final threshold avoids polling on short queues. The single
measurements do not establish an improvement over M160.
