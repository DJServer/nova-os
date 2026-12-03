# 0029. Return child completion details through a separate wait operation

**Status.** Accepted.

**Decision.** Keep operation 1 and its register contract for existing applications. Add shell operation 7 with the same outcome in RDX and the exit status or exception vector in RSI. Use the same completion record for a waiting parent and for a child whose result is collected later.

**Consequences.** The shell can report the full status supplied by a child and distinguish CPU faults from program failures. The kernel still clears private frames before waking the parent or retaining the result. A completion is consumed once by either wait operation. The launcher and supervisor continue to use their existing demo exit markers.
