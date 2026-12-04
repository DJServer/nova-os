# 0060 Saved IPv4 configuration and application UDP

The BSP console keeps the most recent DHCP address, prefix and server in RAM across commands and shell invocations. The console operator selects one unicast peer on the same subnet. The state ends at reboot. Before each UDP request, the kernel reacquires and compares the DHCP binding so an expired or reassigned cached address cannot authorize transmission.

The shell's `run-net` command grants its child the task-control UDP exchange operation. The child supplies only bytes and reply capacity, with both lengths limited to 256 bytes. The kernel copies them through the validated user stack and never gives the device access to user memory. The boot console owns the destination, and the task record owns the grant until exit or fault.

The synchronous BSP handler resolves the selected peer through ARP, sends a checksummed IPv4 UDP datagram and awaits one reply. It matches source and destination addresses and ports, validates the packet before copying the payload, and resets the adapter when the call ends. The operation uses bounded polling and a random ephemeral source port per call. It supports one on-link peer at a time. Routing, DNS, TCP and a general socket interface remain future work. [UDP specification](https://www.rfc-editor.org/rfc/rfc768.html)
