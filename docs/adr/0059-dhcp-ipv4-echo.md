# 0059 DHCP and IPv4 echo

The boot console opens a Virtio polling session for `net ipv4`. It broadcasts DHCPDISCOVER and DHCPREQUEST and selects the first valid offer. It accepts the corresponding acknowledgement from the selected server and checks the offered address, contiguous subnet mask and nonzero lease. The bounded client supports a directly attached DHCP server and does not follow relays. Packet decoding checks the client transaction ID, hardware address, option bounds and the source of the acknowledgement. [DHCP](https://www.rfc-editor.org/rfc/rfc2131.html) [DHCP options](https://www.rfc-editor.org/rfc/rfc2132.html)

The command resolves the server on the acquired subnet using ARP. It then exchanges one IPv4 ICMP echo and validates the addresses, identifier, sequence, payload and checksum in the reply. IPv4 parsing validates the header checksum, total length and fragment flags. UDP parsing accepts a zero checksum for IPv4 and validates nonzero checksums. [ICMP](https://www.rfc-editor.org/rfc/rfc792.html)

The address is scoped to this console session. The kernel resets the adapter before reporting the result. Persistent interface state, lease renewal, routes, DNS and application sockets remain future work. The QEMU test repeats the command on a nondefault subnet with a custom DHCP pool.
