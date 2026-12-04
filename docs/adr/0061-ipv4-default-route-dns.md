# 0061 IPv4 default route and DNS

DHCP can supply the first router and DNS server from its respective option lists. The console accepts an on-link unicast router and a reachable unicast DNS server. An on-link destination uses ARP directly. An off-link destination keeps its IPv4 address in the packet and uses the gateway's Ethernet address. The saved binding is reacquired and compared before DNS or application UDP runs. [DHCP options](https://www.rfc-editor.org/rfc/rfc2132.html)

The boot console uses `net lookup <name>` for IPv4 DNS lookups. The resolver sends one UDP query and accepts a matching question and transaction from the configured server. It handles compressed names and bounded CNAME chains in the answer. The implementation limits the response to 512 bytes and rejects truncation. DNS caching, DNSSEC and TCP fallback remain future work. [DNS messages and compression](https://www.rfc-editor.org/rfc/rfc1035.html)

The operator may enter a name in `net peer <host:port>`. Resolution occurs at selection time and the grant continues to identify the resulting numeric endpoint. The existing application ABI still sends and receives one bounded UDP datagram per call. The routed QEMU scenario uses an isolated fixture with distinct gateway, DNS and application addresses.
