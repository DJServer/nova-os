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
