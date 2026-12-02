# 0021. Run an interactive increment request

**Status.** Accepted.

**Decision.** Accept a decimal unsigned 64-bit number at the console and start only the increment client and service from the demo ELF. Supply the number in the client's initial context. Use the existing request and reply mailboxes and synchronous dispatch. Grant the byte-write gate to this client so it can display the reply received from the service.

**Consequences.** The increment service keeps its existing arithmetic modulo 2^64. Only the increment connection is active during the request, and both tasks retire before the console prompt returns. The invocation uses the same task templates, addressing, cleanup and capability revocation as the demo.
