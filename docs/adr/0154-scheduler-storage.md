# 0154 — Back queue links and CPU accounts with bootstrap frames

Removing the fixed index alone leaves two links per task and six CPU
fields per domain provisioned for a build-time maximum. Allocate these
from the same layout as the object tables. The page-table builder
allocates writable, non-executable supervisor frames for an array of
domain accounts followed by the ordinary and guaranteed link arrays.
Round the combined length up once. The BSP initializes the private
mapping before starting APs and publishes it with release ordering.
Consumers acquire that publication. Allocation failure aborts creation
of the private root before any task can run.

The bootstrap allocator pays before root quotas are established. This
cost belongs to the machine for its lifetime. A tenant cannot grow these
arrays by creating high-numbered slots. Keeping them resident allows APs
to finish atomic ancestry updates outside the runtime lock. A domain's
record and task's payload still have independent charged lifetimes under
ADR 0153. Account fields and queue links keep their existing atomic and
locking rules. Unused slots gain no authority through this storage.

The kernel uses separate nonoverlapping slices for its two queue bands.
The same FIFO implementation can also operate on inline arrays in AP
probes and host tests. The slot encoding reserves u16::MAX as the empty
link. CPU and interrupt stacks are outside this allocation.

The first full frame probe on df05f33 expected the scratch pair 14 frames
too early. The probe's bootstrap skip omitted the new permanent storage.
The kernel now reports this cost and includes it in the physical walk.
The host computes the same count independently using two six-byte links
per task and one 40-byte account per domain. Compile-time assertions
guard these sizes. The two probe boots verified 14 and 28 frames and
reissued all 30,384 and 62,945 remaining frames respectively.
