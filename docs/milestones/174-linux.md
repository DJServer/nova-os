# M174 — Linux calibration, comparison pending

From the workspace root run `sh tools/comparison/linux.sh > linux.csv`.
The script requires Docker and a local Node 22 image. Set NOVA_NODE_IMAGE
to an installed image digest on another machine. Record the image ID
and host details. No network or host mounts are needed. For NovaOS run
`cargo xtask benchmark` per [M172](../adr/0172-domain-timing.md).

December 17. [Linux trial data](../measurements/174-linux.csv) on the
same M3 Pro as M165, Docker LinuxKit 6.12.72 ARM64, 11 logical CPUs,
cgroups v2, Node 22.23.1, 256 MiB container. Pipeline exit 0. Three
trials after 32 warmups, 1024 checked increment replies per trial.
One outstanding eight-byte request. A separate spinning process joins
the group for CPU load. Measure parent elapsed time, group CPU and
throttled periods. Trial medians of nearest-rank p99.9 in ns follow.

| Group | Idle | CPU neighbor |
| --- | ---: | ---: |
| Default | 1246209 | 203916 |
| 100000 µs per 100000 µs | 2872709 | 48994000 |
| All processes pinned to logical CPU 0 | 3402834 | 3829292 |

The quota run recorded 3, 2 and 2 throttled periods with the CPU
neighbor. Pinning does not provide exclusive use. Do not compare these
values directly to NovaOS. Linux uses process pipes, runtime allocation,
JIT and event loop scheduling. NovaOS uses native Rust mailbox calls
on x86 TCG. CPU grouping and virtualization differ. The idle inversion
in the default case warrants longer warmup and randomized trials.

M174 remains open. Match native payload and workload code, neighbor
isolation, physical topology, dedicated cores, storage and CPU pressure,
scale and duration on an identical reference host. Repeat both orders,
publish uncertainty and preserve failures. These three short configurations
cannot establish a comparative performance claim.
