#!/usr/bin/env python3
"""A daemon of its own with an invented history, to draw the app's views against.

    bin/dev-invented.py FOLDER [--days N] [--busy] [--unpriced]

Writes into FOLDER a home with transcripts and limits of three invented accounts that end now,
starts Vendor/pacerd/pacerd (`make vendor`) on it, and prints the socket to give to the app as
PACER_SOCKET, and the widgets' file for PACER_WIDGET_FILE. Then "ready" once all of it can be
drawn: the widgets' file is empty for its first quarter of a minute. Ctrl-C ends it. What is in
FOLDER already is used again as it is, so that two renders show the same history; delete FOLDER
for another one.

    bin/dev-invented.py /tmp/acme
    PACER_SOCKET=/tmp/acme/data/pacer.sock PACER_ISOLATED_DEFAULTS=1 \\
        make render-live PAGES=menu APP=Build/Products/Debug/Pacer.app

With --busy a session goes on working, for measuring: an answer every two seconds, and every
twenty a reading of its limits.

With --unpriced some of the work is done with a model that nobody has a price for, which every sum
that it is in says with a small hourglass.

Nothing is read or written outside FOLDER, and no server is asked: there is no login, and the
proxy is a port where nobody answers. FOLDER's path has to be short (a socket's may have 103
characters). Every name in here is made up, and has to stay so: the repository is public.
"""

from __future__ import annotations

import argparse
import http.client
import json
import os
import random
import signal
import socket as stdlib_socket
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import quote

PACERD = Path(__file__).resolve().parent.parent / "Vendor/pacerd/pacerd"
MINUTE, HOUR, DAY = 60.0, 3600.0, 86400.0

# The name, how much of the work is done with it, and what uses up its five hours and its week
# (dollars, about).
ACCOUNTS = {
    "0000ac3e-0000-4000-8000-00000000ac3e": ("Acme", 0.62, 60, 900),
    "0000610b-0000-4000-8000-00000000610b": ("Globex", 0.30, 45, 600),
    "00001217-0000-4000-8000-000000001217": ("Initech", 0.08, 25, 250),
}
# The folders that agents run in, and how often. `storefront.checkout` is a worktree of `storefront`,
# `docs-next` began as a copy of `docs-site`, `data-jobs` is no repository, and `old-shop` is gone.
FOLDERS = {"storefront": 4, "storefront/web": 3, "storefront/server": 1, "storefront.checkout": 1, "billing-api": 5,
           "mobile-app": 4, "infra": 2, "docs-site": 2, "docs-next": 1, "data-jobs": 1, "old-shop": 1}
# Dollars for a million tokens, only to let the limits rise about as they would.
MODELS = {"claude-opus-4-8": (6, 5, 25), "claude-sonnet-5": (3, 3, 15), "claude-fable-5": (2, 10, 50),
          "claude-haiku-4-5-20251001": (2, 1, 5)}


class Windows:
    """What an account has used of its limits."""

    def __init__(self, hours: float, week: float, now: float, nth: int) -> None:
        self.caps = (hours, week, week / 4)
        self.hours_end = 0.0
        # Each account's week ends at another time, as they do.
        self.week_end = (now // HOUR) * HOUR + (1.3 + 2.1 * nth) * DAY
        while self.week_end > now - 60 * DAY:
            self.week_end -= 7 * DAY
        self.used = [0.0, 0.0, 0.0]

    def add(self, at: float, cost: float, is_fable: bool) -> None:
        if at >= self.hours_end:
            self.hours_end, self.used[0] = (at // 600) * 600 + 5 * HOUR, 0.0
        while at >= self.week_end:
            self.week_end += 7 * DAY
            self.used[1:] = [0.0, 0.0]
        self.used = [self.used[0] + cost, self.used[1] + cost, self.used[2] + cost * is_fable]

    def said(self, with_fable: bool) -> dict:
        shown = [str(round(min(used / cap, 0.99), 2)) for used, cap in zip(self.used, self.caps)]
        limits = {"unified-status": "allowed"}
        for name, used, end in (("5h", shown[0], self.hours_end), ("7d", shown[1], self.week_end)) + (
                (("7d_oi", shown[2], self.week_end),) if with_fable else ()):
            limits |= {f"unified-{name}-utilization": used, f"unified-{name}-reset": str(int(end)),
                       f"unified-{name}-status": "allowed"}
        return limits


def iso(at: float) -> str:
    return datetime.fromtimestamp(at, timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")


class History:
    def __init__(self, folder: Path, now: float) -> None:
        self.home, self.data, self.now = folder / "home", folder / "data", now
        self.chance = random.Random(7)
        self.windows = {account: Windows(hours, week, now, nth)
                        for nth, (account, (_, _, hours, week)) in enumerate(ACCOUNTS.items())}
        self.answers = 0

    def answer(self, at: float, session: dict, model: str) -> str:
        """One answer of a model, as Claude Code writes it down."""
        chance, (_, per_in, per_out) = self.chance, MODELS[model]
        self.answers += 1
        session["read"] = min(session["read"] + chance.randrange(500, 6000), 180_000)
        out, wrote = int(chance.lognormvariate(6.2, 1.0)), chance.randrange(300, 7000)
        cost = (session["read"] * per_in * 0.1 + wrote * per_in * 1.25 + out * per_out) / 1e6
        self.windows[session["account"]].add(at, cost, "fable" in model)
        usage = {"input_tokens": chance.randrange(3, 60), "output_tokens": out,
                 "cache_read_input_tokens": session["read"], "cache_creation_input_tokens": wrote,
                 "cache_creation": {"ephemeral_5m_input_tokens": wrote, "ephemeral_1h_input_tokens": 0}}
        message = {"id": f"msg_{self.answers}", "role": "assistant", "model": model, "stop_reason": "end_turn",
                   "usage": usage, "content": []}
        return json.dumps({"type": "assistant", "timestamp": iso(at), "requestId": f"req_{self.answers}",
                           "uuid": f"u{self.answers}", "sessionId": session["id"], "cwd": session["cwd"],
                           "version": "2.1.353", "message": message})

    def reading(self, at: float, session: dict, model: str) -> None:
        """What the plugin tells Pacer of that answer."""
        limits = self.windows[session["account"]].said("fable" in model)
        told = {"v": 1, "at": int(at * 1000), "session": session["id"], "client": "2.1.353",
                "account": session["account"], "model": model, "status": 200, "limits": limits}
        file = self.data / "inbox" / f"plugin-{session['id']}-{int(at * 1000)}.json"
        file.write_text(json.dumps(told))
        os.utime(file, (at, at))

    def session(self, nth: int, account: str) -> dict:
        cwd = self.home / "code" / self.chance.choices(list(FOLDERS), list(FOLDERS.values()))[0]
        return {"id": f"{nth:08x}-0000-4000-8000-{nth:012x}", "account": account, "cwd": str(cwd), "read": 12_000,
                "file": self.home / ".claude/projects" / str(cwd).replace("/", "-").replace(".", "-")}

    def work(self, goes_on) -> None:
        """An answer every two seconds, where the history left off."""
        for account, left in json.loads((self.data.parent / "limits.json").read_text()).items():
            vars(self.windows[account]).update(left)
        session = self.session(0xB, next(iter(ACCOUNTS)))
        session["file"].mkdir(parents=True, exist_ok=True)
        self.answers = int(time.time())
        while goes_on():
            now = time.time()
            with (session["file"] / f"{session['id']}.jsonl").open("a") as file:
                file.write(self.answer(now, session, "claude-opus-4-8") + "\n")
            if now - session.get("told", 0) > 20:
                session["told"] = now
                self.reading(now, session, "claude-opus-4-8")
            time.sleep(2)

    def checkouts(self) -> None:
        code = self.home / "code"
        me = {"HOME": str(self.home), "PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1"} | {
            f"GIT_{who}_{what}": "someone@acme.example" for who in ("AUTHOR", "COMMITTER") for what in ("NAME", "EMAIL")}

        def git(*words) -> None:
            subprocess.run(["git", *map(str, words)], env=me, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        for name in ("storefront", "billing-api", "mobile-app", "infra", "docs-site"):
            git("init", "-q", code / name)
            git("-C", code / name, "commit", "-q", "--allow-empty", "-m", f"Begin {name}")
            git("-C", code / name, "remote", "add", "origin", f"https://git.example/acme/{name}.git")
        git("clone", "-q", code / "docs-site", code / "docs-next")
        git("-C", code / "docs-next", "remote", "set-url", "origin", "https://git.example/acme/docs-next.git")
        git("-C", code / "storefront", "worktree", "add", "-q", "-b", "checkout", code / "storefront.checkout")
        for name in ("storefront/web", "storefront/server", "data-jobs"):
            (code / name).mkdir(exist_ok=True)

    def write(self, days: int) -> None:
        chance, plan = self.chance, []
        names, share = list(ACCOUNTS), [it[1] for it in ACCOUNTS.values()]
        for ago in range(days, -1, -1):
            # A working day of nine hours that ends when now is, with few at the weekend.
            end = self.now - ago * DAY
            rests = datetime.fromtimestamp(end).weekday() >= 5 and ago > 0
            for _ in range(chance.randrange(0, 3) if rests else chance.randrange(5, 11)):
                plan.append((end - chance.uniform(0.4, 9) * HOUR, chance.uniform(12, 100) * MINUTE,
                             chance.choices(names, share)[0]))
        plan.append((self.now - 50 * MINUTE, 49.5 * MINUTE, names[0]))
        plan.append((self.now - 20 * MINUTE, 19 * MINUTE, names[1]))

        # All of them in the order of time, as the limits rise by the answers of every session.
        answers, texts = [], {}
        for nth, (start, length, account) in enumerate(sorted(plan)):
            session = self.session(nth + 1, account)
            main, at = chance.choices(list(MODELS), [it[0] for it in MODELS.values()])[0], start
            while at < min(start + length, self.now - 5):
                helper = chance.random() < 0.15
                answers.append((at, session, "claude-haiku-4-5-20251001" if helper else main))
                at += chance.uniform(15, 100)
        (self.data / "inbox").mkdir(parents=True)
        for at, session, model in sorted(answers, key=lambda it: it[0]):
            texts.setdefault(session["id"], (session, []))[1].append(self.answer(at, session, model))
            if at - session.get("told", 0) > 15 * MINUTE or at > self.now - 10 * MINUTE:
                session["told"] = at
                self.reading(at, session, model)
        self.checkouts()
        for session, lines in texts.values():
            session["file"].mkdir(parents=True, exist_ok=True)
            (session["file"] / f"{session['id']}.jsonl").write_text("\n".join(lines) + "\n")

        (self.data.parent / "limits.json").write_text(
            json.dumps({account: vars(windows) for account, windows in self.windows.items()}))

        # What the accounts are called comes from the list of an account switcher, for each that it
        # says it switched to. That was before all of this.
        swap = self.home / ".claude-swap-backup"
        swap.mkdir()
        roster = {str(nth + 1): {"email": f"someone@{name.lower()}.example", "organizationUuid": account,
                                 "organizationName": name}
                  for nth, (account, (name, *_)) in enumerate(ACCOUNTS.items())}
        (swap / "sequence.json").write_text(json.dumps({"activeAccountNumber": 1, "sequence": [1, 2, 3],
                                                        "accounts": roster}))
        before = [datetime.fromtimestamp(self.now - (days + 2) * DAY + nth * HOUR) for nth in range(3)]
        (swap / "claude-swap.log").write_text("".join(
            f"{at:%Y-%m-%d %H:%M:%S},000 - INFO - Switched from account {one} to {other}\n"
            for at, (one, other) in zip(before, ((1, 2), (2, 3), (3, 1)))))


def set_up(socket: Path, goes_on) -> None:
    """What somebody told Pacer of these projects, once it has found them."""
    def ask(method: str, path: str, value: object = None) -> dict:
        body = "" if value is None else json.dumps(value)
        line = http.client.HTTPConnection("localhost")
        line.sock = stdlib_socket.socket(stdlib_socket.AF_UNIX)
        line.sock.connect(str(socket))
        line.request(method, path, body or None)
        return json.loads(line.getresponse().read())

    known: dict = {}
    while goes_on() and not {"storefront", "billing-api", "mobile-app", "infra", "data-jobs", "old-shop"} <= known.keys():
        time.sleep(0.5)
        try:
            # It is known which ones are the same when it has looked at their folders.
            known = {it["name"]: it["id"] for it in ask("GET", "/v1/projects")["projects"] if "state" in it}
        except (OSError, ValueError, KeyError):
            continue  # it is still starting
    if not goes_on() or ask("GET", "/v1/collections")["collections"]:
        return
    shop, api, mobile = known["storefront"], known["billing-api"], known["mobile-app"]
    code = str(socket.parent.parent / "home/code")
    for name, value in {
        "collection/customers": {"name": "Customers", "order": 1, "projects": [api], "inside": ["shops"]},
        "collection/shops": {"name": "Shops", "order": 2, "projects": [shop, mobile]},
        "collection/writing": {"name": "Writing", "order": 3, "hex": "#eb5757"},
        "collection.folders/writing": {"folders": [f"{code}/docs-*"]},
        f"project.budget/{quote(shop, safe='')}": {"on": True, "day_usd": 60, "week_usd": 250},
        f"project.pair/{quote(known['old-shop'], safe='')}/{quote(shop, safe='')}":
            {"one": False, "project": known["old-shop"], "other": shop},
        f"project.pair/{quote(known['data-jobs'], safe='')}/{quote(known['infra'], safe='')}":
            {"one": True, "project": known["data-jobs"], "other": known["infra"]},
    }.items():
        ask("PUT", f"/v1/settings/{name}", value)


def wait_for_widgets(file: Path, is_alive) -> None:
    """The daemon writes it as it starts, when it has read nothing yet, and then every 15 seconds at most."""
    while is_alive():
        try:
            if json.loads(file.read_bytes())["accounts"]:
                return
        except (OSError, ValueError, KeyError):
            pass
        time.sleep(0.2)


def main() -> int:
    asked = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    asked.add_argument("folder", type=Path)
    asked.add_argument("--days", type=int, default=45)
    asked.add_argument("--busy", action="store_true")
    asked.add_argument("--unpriced", action="store_true")
    asked = asked.parse_args()
    if asked.unpriced:
        MODELS["claude-nimbus-1"] = (1, 5, 25)
    folder = asked.folder.resolve()
    socket = folder / "data" / "pacer.sock"
    if len(str(socket)) > 103:
        return print(f"too long for a socket: {socket}", file=sys.stderr) or 1
    if not PACERD.exists():
        return print("no Vendor/pacerd/pacerd: run `make vendor`", file=sys.stderr) or 1

    history = History(folder, time.time())
    if not history.data.exists():
        history.write(asked.days)
        print(f"{history.answers} invented answers in {folder}", flush=True)
    nowhere = {"ALL_PROXY": "http://127.0.0.1:1", "HTTPS_PROXY": "http://127.0.0.1:1"}
    env = {"HOME": str(history.home), "PACER_DATA_DIR": str(history.data), "PATH": "/usr/bin:/bin",
           "PACER_TELEMETRY": "off", **nowhere} | {k: v for k, v in os.environ.items() if k in ("TZ", "LANG")}
    widgets = folder / "widgets.json"
    daemon = subprocess.Popen([PACERD, "daemon", "--widget-file", widgets], env=env, stdin=subprocess.DEVNULL)
    signal.signal(signal.SIGTERM, lambda *_: daemon.terminate())
    print(f"PACER_SOCKET={socket} PACER_WIDGET_FILE={widgets}", flush=True)
    try:
        is_alive = lambda: daemon.poll() is None
        set_up(socket, is_alive)
        wait_for_widgets(widgets, is_alive)
        print("ready", flush=True)
        if asked.busy:
            history.work(is_alive)
        return daemon.wait()
    except KeyboardInterrupt:
        daemon.terminate()
        return daemon.wait()


if __name__ == "__main__":
    sys.exit(main())
