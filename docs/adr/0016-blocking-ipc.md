# 0016. Block on mailbox delivery and revoke endpoints at retirement

**Status.** Accepted.

**Decision.** Keep the existing nonblocking mailbox operations and add a blocking receive that yields to a runnable sender. Save the receiver's frame in the task runtime. On successful send or sender closure, complete the matching wait in the saved frame and make the receiver runnable. Revoke both bindings of a terminating task before memory reclamation and drop any saved wait owned by it.

**Consequences.** An idle receiver consumes no CPU. The sole bootstrap CPU serializes mailbox transitions and scheduler state with interrupts masked. A wait returns Would block when the sender has no runnable frame. In the fixed demo, client termination also cancels the service. A replacement gets fresh mailbox state and handles for the new generation.
