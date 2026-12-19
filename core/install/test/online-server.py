"""The servers that Pacer asks for limits and prices, as far as it can tell. Runs in a
container; see online.sh. Knows the logins that the scripts for the machine made up, and the real
server's rule: a token that asks twice within five minutes is sent away.

Every request goes to the log: when, which server, which login, and what was said. In
/how, a file `limits` or `prices` with a number has the next requests answered by that."""

import http.server
import json
import pathlib
import ssl
import sys
import time

HOW = pathlib.Path("/how")
TOKENS = {
    "sk-ant-oat01-MARKER-acme": ("acme", 39.0),
    "sk-ant-oat01-MARKER-globex": ("globex", 71.0),
    "sk-ant-oat01-MARKER-initech": ("initech", 5.0),
}
LAST = {}
HEADERS = {
    "anthropic-beta": "oauth-2025-04-20",
    "accept": "application/json",
    "user-agent": "pacer/1.0 (+https://github.com/ericandrechek/pacer)",
}


def iso(seconds):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(seconds))


def usage(percent):
    """The limits in the list that has a kind for each. That the older fields stand beside
    it is tested in crates/source-claude, where their names belong."""
    now = time.time()
    return {
        "extra_usage": {"is_enabled": False},
        "limits": [
            {"kind": "session", "percent": percent, "resets_at": iso(now + 7200)},
            {"kind": "weekly_all", "percent": percent // 2, "resets_at": iso(now + 200000)},
            {"kind": "weekly_scoped", "percent": 88, "resets_at": iso(now + 200000),
             "scope": {"model": {"id": None, "display_name": "Saga"}}, "is_active": True},
        ],
    }


def prices():
    """The published list a day later, with every price doubled."""
    listed = json.loads(pathlib.Path("/site/price-history.json").read_text())
    listed["asOf"] = time.strftime("%Y-%m-%d", time.gmtime())
    listed["catalog"]["checkedAt"] = iso(time.time())
    for record in listed["records"] + listed["catalog"]["records"]:
        for name, rate in record["perMTok"].items():
            record["perMTok"][name] = rate * 2
    return listed


class Answers(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        host = self.headers.get("host", "").split(":")[0]
        status, body, more, who = self.answer(host)
        about = f"{time.time():.1f} {host} {self.path} {who} {status}"
        print(about, sorted(name.lower() for name in self.headers), flush=True)
        text = json.dumps(body).encode()
        self.send_response(status)
        for name, value in more.items():
            self.send_header(name, value)
        self.send_header("content-length", str(len(text)))
        self.end_headers()
        self.wfile.write(text)

    def answer(self, host):
        what = "limits" if host == "api.anthropic.com" else "prices"
        how = HOW / what
        told = int(how.read_text()) if how.exists() else 0
        if what == "prices":
            if self.headers.get("authorization"):
                return 500, {}, {}, "A LOGIN WENT TO THE WRONG SERVER"
            return (told, {}, {}, "-") if told else (200, prices(), {}, "-")
        token = self.headers.get("authorization", "").removeprefix("Bearer ")
        known = TOKENS.get(token)
        if known is None or self.path != "/api/oauth/usage":
            return 401, {"error": token}, {}, "UNKNOWN"
        for name, value in HEADERS.items():
            if self.headers.get(name) != value:
                return 400, {}, {}, f"WRONG {name}"
        name, percent = known
        last, LAST[token] = LAST.get(token, 0), time.time()
        # As they count it: from one request to the next, refused or not.
        if time.time() - last < 299:
            return 429, {}, {"retry-after": "300"}, f"{name} TOO SOON"
        if told:
            return told, {"error": {"message": f"not {token}"}}, {"retry-after": "0"}, name
        return 200, usage(percent), {"anthropic-organization-id": name}, name

    def log_message(self, *_):
        pass


server = http.server.ThreadingHTTPServer(("", 443), Answers)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain("/keys/online.crt", "/keys/online.key")
server.socket = context.wrap_socket(server.socket, server_side=True, do_handshake_on_connect=False)
print("ready", flush=True)
sys.exit(server.serve_forever())
