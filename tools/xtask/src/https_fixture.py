"""Serve one local payload over TLS 1.3 under independent P-256 roots."""

import socket
import ssl
import threading

BODY = bytes(index % 251 for index in range(7000))


def serve(listener, context, trusted):
    while True:
        connection, _ = listener.accept()
        with connection:
            connection.settimeout(8)
            try:
                with context.wrap_socket(connection, server_side=True) as channel:
                    request = b""
                    while b"\r\n\r\n" not in request:
                        chunk = channel.recv(1024)
                        if not chunk:
                            break
                        request += chunk
                    if not request:
                        continue
                    assert trusted
                    assert request.startswith(b"GET /package HTTP/1.1\r\nHost: packages.nova.test\r\n")
                    channel.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 7000\r\nConnection: close\r\n\r\n" + BODY)
                    channel.unwrap()
            except (ssl.SSLError, ConnectionError, TimeoutError):
                continue


ports = []
for name in ("trusted", "rogue"):
    listener = socket.create_server(("127.0.0.1", 0))
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    context.set_ecdh_curve("prime256v1")
    context.load_cert_chain(f"{name}.pem", f"{name}.key")
    worker = threading.Thread(target=serve, args=(listener, context, name == "trusted"), daemon=True)
    worker.start()
    ports.append(str(listener.getsockname()[1]))
print(" ".join(ports), flush=True)
threading.Event().wait()
