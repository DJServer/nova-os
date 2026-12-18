# D16 — One accounting boundary per BSP replacement

At ab02b67 the BSP started billing the selected task when claiming
execution. It stopped billing the previous task after switching roots
and publishing the new trap identity. Both clocks included the same
interval. Domain totals reconciled because both charges propagated.

Use the same TSC sample immediately before the replacement claim as
the end of the outgoing interval and start of the incoming interval.
Apply this to shared selection, private selection and mixed rotation.
The incoming task pays switch overhead once. Retain both execution
claims until the root change and keep the outgoing pin through the
flush. Publishing the old space early to shorten its bill would permit
premature reuse. Same-task continuation does not reset the clock.
Independent AP starts and stops still sample separate boundaries.

A failed claim or pin remains a fatal scheduler invariant violation.
The accounting change introduces no additional waits. Use the AR3
extractor to enforce both elapsed bounds alongside conservation. Reject
the old faulty samples, even when domain totals agree. This check is
per program and cannot establish exact attribution at every switch.
