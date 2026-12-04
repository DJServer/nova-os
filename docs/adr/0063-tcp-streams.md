# 0063 Task-owned TCP streams

A child launched through `run-tcp` can open one connection to the peer selected in the boot console. The kernel revalidates DHCP and resolves the next hop at open time. The task's stream handle remains valid until explicit close, a fatal network error or task retirement. Reads and writes copy at most 512 bytes per syscall through the caller's validated stack. Total transfer length can exceed 512 bytes using repeated calls. Writes return the acknowledged prefix, reads return zero at peer EOF, and finish half-closes the write direction.

The kernel owns the TCP sequence state, bounded receive buffer and Virtio queues throughout the connection. IRQs are suppressed at the adapter, and the BSP polls the queues in synchronous traps. The receive window shrinks as bytes are buffered and reopens as the task reads. The kernel disables bus mastering and resets the adapter during teardown. An incomplete connection sends a best-effort RST on explicit close or task exit, cancellation or fault.

This driver handles one active stream with an in-order receiver and bounded polling retries. Lease renewal during a stream, window probes, congestion control, multi-socket scheduling and TLS remain future work. The one-shot exchange stays available with its original limits and task-control operation. [TCP specification](https://www.rfc-editor.org/rfc/rfc9293.html)
