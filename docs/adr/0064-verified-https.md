# 0064 Verified HTTPS in a user task

The opt-in HTTPS executable opens a task-owned TCP stream. It uses Embedded TLS for TLS 1.3, RustCrypto for AES-128-GCM and P-256, and rustls-webpki for the certificate path, DNS name, server-auth usage and validity period. The client also requires the server to prove possession of the validated certificate key against the handshake transcript. The build incorporates one operator-provided DER root. There is no bundled trust store. [Embedded TLS](https://crates.io/crates/embedded-tls/0.19.0) [WebPKI](https://docs.rs/rustls-webpki)

The kernel supplies RDRAND entropy and UTC from the PC RTC. An unavailable source fails the request. The x86-64 freestanding build selects software crypto implementations because tasks currently run without SIMD state. The executable uses its own aligned stack in a writable ELF segment and leaves TCP transfer buffers on the ABI stack.

The HTTP client requires status 200, one Content-Length and an unencoded body of at most 320 KiB. It prints the byte count and SHA-256 after reading the declared body. Certificate revocation checks, other signing algorithms, redirects, transfer codings and package staging are outside this stage. HTTPS authentication will complement the signed repository format when the guest package client is connected.
