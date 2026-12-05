# 0062 Bounded TCP client

The shell grants TCP exchange to one child through `run-tcp`. The child uses an in/out stack buffer with a 512-byte limit per direction. UDP remains a separate grant. The boot console selects the peer, and the kernel revalidates the DHCP binding and resolves the next hop before connecting.

The client validates the IPv4 and TCP headers, checksum and endpoint tuple. It performs an active three-way handshake, sends a single request of up to the peer's MSS and advertised window, and half-closes with FIN. It drops segments larger than its advertised MSS without acknowledging them. It accepts in-order reply segments up to the caller's limit and acknowledges them through the peer's FIN. It uses bounded polling and retries the opening SYN or outstanding request bytes. It reports resets from the peer and attempts to reset the connection on local failure. [TCP specification](https://www.rfc-editor.org/rfc/rfc9293.html)

Sequence numbers use RDRAND when available and a timestamp-based fallback on other CPUs. This first implementation targets bounded request/reply traffic. It has no general socket API, receive reassembly, timer-based retransmission, congestion control or TIME-WAIT state across calls. Streaming TCP and TLS remain future work.
