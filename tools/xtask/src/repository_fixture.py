"""Serve a test repository over TLS on a private loopback port."""

import functools
import http.server
from pathlib import Path
import ssl
import sys


class Handler(http.server.SimpleHTTPRequestHandler):
    def log_request(self, code="-", size="-"):
        with Path(sys.argv[4]).open("a", encoding="ascii") as log:
            log.write(self.path + "\n")


directory, cert, key = sys.argv[1:4]
handler = functools.partial(Handler, directory=directory)
with http.server.HTTPServer(("127.0.0.1", 0), handler) as server:
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    server.socket = tls.wrap_socket(server.socket, server_side=True)
    print(server.server_port, flush=True)
    server.serve_forever()
