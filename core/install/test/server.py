"""A release server that can misbehave. Runs in a container; see run.sh.

/FILE           the file
/cut/FILE       says the whole size and hangs up in the middle
/stall/FILE     sends half and then nothing, without hanging up
/endless/FILE   the file, and then more for ever
/more/FILE      the file and one byte
/moved/FILE     sends on to /FILE
/http/FILE      sends on to the same file without TLS

/updates/stable.feed  what /live/PATH said last, and before that nothing
/live/PATH      from now on that is this
/certificate/NAME  from now on the server shows this one

Port 443 is HTTPS, 80 is the plain one no Pacer may ask, 3128 a proxy that is the only
way to the name hidden.test. Every request's head goes to the log."""

import http.server
import os
import select
import socket
import socketserver
import ssl
import sys
import threading
import time

ROOT = "/site"
LIVE = {"path": "gone"}
CONTEXT = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)


class Files(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        port = self.server.server_address[1]
        agent = self.headers.get("User-Agent")
        names = sorted(name.lower() for name in self.headers)
        print(f"{port} GET {self.path} agent={agent!r} headers={names}", flush=True)
        path = LIVE["path"] if self.path == "/updates/stable.feed" else self.path.lstrip("/")
        how, _, name = path.partition("/")
        if how in ("live", "certificate"):
            if how == "live":
                LIVE["path"] = name
            else:
                CONTEXT.load_cert_chain(f"/keys/{name}.crt", "/keys/server.key")
            self.send_response(204)
            self.end_headers()
            return
        if how not in ("cut", "stall", "endless", "more", "moved", "http"):
            how, name = "", path
        if how in ("moved", "http"):
            self.send_response(302)
            to = "http://updates.test/" if how == "http" else "/"
            self.send_header("Location", to + name)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        path = os.path.join(ROOT, name)
        if not os.path.isfile(path):
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        with open(path, "rb") as file:
            body = file.read()
        self.close_connection = True
        self.send_response(200)
        if how != "endless":
            self.send_header("Content-Length", str(len(body) + (how == "more")))
        self.send_header("Connection", "close")
        self.end_headers()
        if how in ("cut", "stall"):
            self.wfile.write(body[: len(body) // 2])
            self.wfile.flush()
            if how == "stall":
                time.sleep(120)
            return
        self.wfile.write(body)
        if how == "more":
            self.wfile.write(b"x")
        while how == "endless":
            self.wfile.write(b"x" * 65536)

    def log_message(self, *_):
        pass


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True

    def handle_error(self, *_):
        """A client that hangs up is what is being tested."""


class Proxy(socketserver.StreamRequestHandler):
    def handle(self):
        head = b""
        while not head.endswith(b"\r\n\r\n"):
            line = self.rfile.readline()
            if not line:
                return
            head += line
        print("3128", head.split(b"\r\n")[0].decode(), flush=True)
        self.wfile.write(b"HTTP/1.1 200 OK\r\n\r\n")
        with socket.create_connection(("127.0.0.1", 443)) as there:
            ends = {self.connection: there, there: self.connection}
            while True:
                for end in select.select(list(ends), [], [])[0]:
                    data = end.recv(65536)
                    if not data:
                        return
                    ends[end].sendall(data)


class Proxies(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


def main():
    secure = Server(("", 443), Files)
    CONTEXT.load_cert_chain("/keys/server.crt", "/keys/server.key")
    # In the handler's thread, so that one slow hello does not hold up the others.
    secure.socket = CONTEXT.wrap_socket(
        secure.socket, server_side=True, do_handshake_on_connect=False
    )
    for server in (Server(("", 80), Files), Proxies(("", 3128), Proxy)):
        threading.Thread(target=server.serve_forever, daemon=True).start()
    print("ready", flush=True)
    secure.serve_forever()


sys.exit(main())
