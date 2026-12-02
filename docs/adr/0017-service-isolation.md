# 0017. Isolate two client-service pairs

**Status.** Accepted.

**Decision.** Run four task slots on the bootstrap CPU. Give each pair separate mailboxes, capability handles, a generation and a service lifecycle. Cycle through ready slots on PIT ticks. A blocking receive still hands execution to its own sender. A service replacement selects the frames recorded for that service by physical address.

**Consequences.** Both pairs share an RX image but have private data, stack and paging frames. Retiring a task closes and revokes only its pair's endpoints. The other pair can complete an in-flight request while the first service faults and restarts. The demo uses statically assigned roles and one client per service.
