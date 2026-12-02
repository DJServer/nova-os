# 0011. Run the first service as a separate user task

**Status.** Accepted.

**Decision.** Use the two isolated task roots for a client and a service that increments one 64-bit word. Grant capabilities for one request slot and one reply slot. Let only the client dispatch the service once. Save the client's interrupt frame in supervisor memory and restore it under the original CR3 after the service exits or faults.

**Consequences.** The request and reply paths are bounded. Service exit allows the client to drain its reply, and a service fault before replying yields closed. The cooperative transition covers one dispatch from the client. General scheduling and memory reclamation remain separate work.
