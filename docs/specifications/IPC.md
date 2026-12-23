# Interprocess communication

Each client-service pair has one request mailbox and one reply mailbox holding at most one 64-bit word each. The kernel identifies the caller by its active CR3. In the increment pair's generation 1, the client owns handle 0x10 to send requests and 0x40 to receive replies. The service owns handle 0x20 to receive requests and 0x30 to send replies. The doubling pair adds 0x1000 to its handles. A wrong handle, direction or pair returns Denied before changing a mailbox or registering a wait.

A send to a full mailbox returns full and preserves the pending word. A nonblocking receive with a live sender and no pending word returns empty. A blocking receive first checks for pending data or closure. When the mailbox is empty and open, the kernel saves the receiver's context and switches to the runnable sender. If the sender has not started or is waiting, the receive returns Would block. The sender's next successful send consumes the pending word into the saved receive result and makes the receiver runnable. Each mailbox has one receiver.

Task exit or fault revokes that task's endpoint rights before reclaiming its memory. Sender exit lets the receiver drain a pending word and wakes a blocked receiver with Closed if no word is pending. Receiver exit discards a pending word. Reads after draining and sends to a closed mailbox return Closed. When a demo client exits, the kernel cancels its unfinished service and drops its saved wait.

The typical client sends an unsigned 64-bit integer, starts its service asynchronously and waits for the reply. The services increment or double the integer modulo 2^64 and then exit. The synchronous dispatch operation remains available.

The interactive increment command starts only the increment pair, with a fresh connection. Its client sends one word, dispatches the service synchronously and prints the reply it reads from the mailbox. The doubling connection remains inactive for that invocation.

After a service stops, its client can request one replacement. This resets that pair's mailboxes, advances its generation from 1 to 2 and establishes the replacement's rights. Generation 2 adds 0x100 to that pair's original handles. Old handles are denied even when the replacement uses the same physical paging root. The other pair keeps its mailboxes and generation.

The interface passes values in registers and uses fixed kernel storage on the bootstrap CPU. See [the register protocol](ABI.md) and [ADR 0010](../adr/0010-capability-mailbox.md).

## Application-processor channels

The AP probe tasks of an IPC batch use the same operations, handles and statuses without the BSP ([ADR 0110](../adr/0110-ap-ipc.md)). Each client and echo task pair shares one channel of two one-word mailboxes. The client sends on 0x10 and receives on 0x40, and the echo task receives on 0x20 and sends on 0x30. The AP that runs the caller serves each call under the channel's lock. A receive-wait on an empty open mailbox parks the task off every run queue. The peer's next successful send consumes the word into the parked receive's result, and the peer's exit completes it with Closed. The CPU that served that send or exit queues the receiver on its own run queue, unless the receiver's own CPU is still releasing it, in which case that CPU queues it. A task's exit closes its send side and its receive side.

## Supervised worker grants

`init` grants a pending worker a request and reply mailbox. Only `init` may send a request or read a reply. Only the selected worker may read the request or send the reply. The kernel checks both caller identity and endpoint direction. A third task and a caller with an expired handle receive Denied before a mailbox changes. Each mailbox holds at most one word. Managed receive-wait consumes a queued word or reports closure immediately, and returns Would block on an empty open mailbox.

The first successful request makes the worker runnable. `init` can then wait for the child to exit and read its final reply. Clean exit closes the worker's rights and preserves one reply for `init` to drain. A successful drain or a read of an empty closed reply revokes the grant. Fault revokes both sides immediately and discards queued words. If the parent exits or replaces the worker without draining the result, the kernel discards the old grant. Replacement allocates empty mailboxes and a new handle range even when it reuses the same task slot and frames.

## Shared buffer grants

The `buffers` supervisor owns up to two shared buffers and grants each to its children read-only or read-write. A grant maps the owner's frames into the child. Revocation, destruction, and the exit or fault of either side remove the mapping. A later access faults only the task that made it. Mailboxes carry no buffer references. A grantee learns its addresses from the query operation. See [ADR 0083](../adr/0083-revocable-shared-buffers.md).

Tenant mailboxes follow [ADR 0104](../adr/0104-tenant-mailboxes.md). The domain supervisor's tasks create them in a tenant's domain through the task-control gate, not the IPC gate, and name them by never-reused handles. Each also holds at most one 64-bit word. Send to a full mailbox returns busy and receive from an empty one returns empty; neither blocks. Since [ADR 0114](../adr/0114-mailbox-waits.md), a task with the receive right may instead wait on an empty mailbox: the next send hands its value to the waiter, a second waiter gets busy, the mailbox's end answers the wait with not found, and a wait that no task can answer, because every live task waits, ends with empty. The creator holds send and receive and grants either right to other tasks. A mailbox goes when its creator destroys it or retires, or when its domain is destroyed. A grantee's rights go when it retires.

## Grant storage and charging

[ADR 0145](../adr/0145-grant-pages.md) supersedes the 16-grant limit.
One grant per live task per object is permitted subject to authority,
quotas and mapping space. A grant beyond inline storage can require one
frame from the object's domain. The grant itself counts against the
recipient's domain. Duplicate grants still return TASK_BUSY.

Tenant mailbox word transfers, including waits that can consume a word
immediately, use the [mailbox table lock](../adr/0176-mailbox-transfers.md).
An AP sending to a waiting fixed supervisor commits the word under
the table lock and wakes the BSP. The BSP consumes the committed reply
before selection. Later destruction cannot undo completed delivery.
Other sends that wake a task and waits that must park revalidate under
the runtime and table locks in that order. Creation, grant changes,
revocation and removal use the same order. The AP loan contains the
task's role permission only. A table hit never substitutes for checking
the current grant.

Domain teardown commits mailbox removal before printing the batch
of destruction and wait-end diagnostics. See the
[bulk cleanup decision](../adr/0176-local-runtime-watch.md).

### Tenant receiver groups

[ADR 0177](../adr/0177-mailbox-receivers.md) adds opt-in FIFO receive.
A send satisfies one registered receiver in registration order. A
nonblocking receive cannot take a value committed to another task.
An exclusive wait cannot join any occupied queue. A queued wait cannot
join an exclusive waiter. Both return TASK_BUSY on conflict. Receiver
cancellation removes only that receiver. Destruction answers remaining
waiters with TASK_NOT_FOUND. Existing all-blocked recovery can still
answer an individual wait with TASK_EMPTY.

[Direct home dispatch](../adr/0177-local-dispatch.md#publish-a-parked-receiver-to-its-active-home-ap)
can change the destination queue after successful parked delivery.
Receive rights, registration order, reply contents and the point at
which the sender consumes the waiter are unchanged. The [AP wait transaction](../adr/0177-execution-ownership.md)
parks the saved frame and consumes the loan before a competing lifecycle
operation can answer or cancel the registration.
