# Interprocess communication

Genesis runs a single privileged execution context. The serial report is a direct hardware write. There are no endpoints or user-callable messaging operations.

A first IPC proposal should identify the two isolated participants, the authority to contact a receiver, what happens when either participant stops, and how resource use is bounded. Copying, page transfer, endpoint lifetime, blocking semantics and message layout require a real client and measurements before standardization.
