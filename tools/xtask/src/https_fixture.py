"""Serve repository fixtures and a local payload over TLS 1.3 under independent P-256 roots."""

from pathlib import Path
import re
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
                    first, host, *_ = request.split(b"\r\n")
                    assert host == b"Host: packages.nova.test"
                    method, path, protocol = first.split(b" ")
                    assert method == b"GET" and protocol == b"HTTP/1.1"
                    if path == b"/package":
                        body = BODY
                    elif path == b"/index.nri" or re.fullmatch(rb"/[a-z0-9-]+-[0-9]+\.[0-9]+\.[0-9]+\.npkg", path):
                        body = (Path("published") / path[1:].decode("ascii")).read_bytes()
                    else:
                        raise AssertionError(path)
                    header = f"HTTP/1.1 200 OK\r\nContent-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode("ascii")
                    channel.sendall(header + body)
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
