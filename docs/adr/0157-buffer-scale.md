# 0157 — Exercise the buffer table in a dedicated test image

One supervisor has only 64 shared pages. The ordinary child inherits
BUFFERS but cannot enter the CHILDREN dispatcher or act as leader.
Growing its rights in a shipping kernel just to fill a table would
change the isolation policy.

Only the task-scale kernel, built with the serial console smoke probes,
dispatches a tenant scenario child's one buffer creation operation to
the normal buffer controller. It checks BUFFERS, maps into the caller,
and applies the same domain admission, allocator and accounting as for
a leader. The child cannot choose another owner. No grant, revoke,
destroy or child-management operation is added. Cancellation exercises
the ordinary retirement path. This instrumented image must never be
deployed. The server and ordinary tenant probes omit the test feature.

The scenario measures simultaneous occupancy, not parallel allocation
or a production authority contract. Each child fills its window before
the next starts. An empty supervisor window distinguishes exhaustion
of the global quota from a local mapping failure. The regular tenants
scenario separately requires denial of a child's allocation request.
