"""In the place of the two servers that Pacer tells of crashes and how it is used. Runs in a
container; see reports.sh.

/how/connections gets a line for everybody who connects, whether or not they say anything,
and /how/bytes everything they say. A number in /how/answer is what they are answered, and
`hold` there lets them wait without an answer."""

import http.server
import pathlib
import ssl
import time

HOW = pathlib.Path("/how")


def add(name, text):
    with open(HOW / name, "a", encoding="utf-8") as file:
        file.write(text)


class Answers(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length", 0)))
        head = f"{self.requestline}\n{self.headers}"
        add("bytes", f"{head}{body.decode('utf-8', 'backslashreplace')}\n\n")
        try:
            answer = (HOW / "answer").read_text().strip()
        except OSError:
            answer = "200"
        if answer == "hold":
            time.sleep(600)
        self.send_response(int(answer))
        self.send_header("content-length", "0")
        self.end_headers()

    def log_message(self, *_):
        pass


class Server(http.server.ThreadingHTTPServer):
    def get_request(self):
        line, address = self.socket.accept()
        add("connections", f"{time.time():.1f}\n")
        # The greeting is made where the request is read, or one who is slow at it would
        # keep all others waiting.
        return CONTEXT.wrap_socket(line, server_side=True, do_handshake_on_connect=False), address

    def handle_error(self, *_):
        pass


CONTEXT = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
CONTEXT.load_cert_chain("/keys/online.crt", "/keys/online.key")
server = Server(("0.0.0.0", 8443), Answers)
add("ready", "ready\n")
server.serve_forever()
