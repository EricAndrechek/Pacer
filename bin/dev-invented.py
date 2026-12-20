#!/usr/bin/env python3
"""A daemon of its own with an invented history, to draw the app's views against.

    bin/dev-invented.py FOLDER [--days N] [--busy | --still] [--unpriced] [--into-home]

Writes into FOLDER a home with transcripts and limits of three invented accounts that end now,
starts Vendor/pacerd/pacerd (`make vendor`) on it, and prints the socket to give to the app as
PACER_SOCKET, and the widgets' file for PACER_WIDGET_FILE. Then "ready" once all of it can be
drawn: the widgets' file is empty for its first quarter of a minute. Ctrl-C ends it. What is in
FOLDER already is used again as it is, so that two renders show the same history; delete FOLDER
for another one.

    bin/dev-invented.py /tmp/acme
    PACER_SOCKET=/tmp/acme/data/pacer.sock PACER_ISOLATED_DEFAULTS=1 \\
        make render-live PAGES=menu APP=Build/Products/Debug/Pacer.app

With --still the history ends at the moment of the README's pictures, in their time zone, and the
daemon's clock stands there (bin/fixed-clock.sh): the same FOLDER gives the same picture every time.
`make render-live STILL=1` draws with the same clock.

With --into-home nothing is started: the history is written into the home of whoever runs it
(`~/.claude/projects`, `~/code`) and the command ends. For a disposable Mac only, which is what
bin/update-from-release.sh has; FOLDER takes the rest of what the daemon would have read.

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

ROOT = Path(__file__).resolve().parent.parent
PACERD = ROOT / "Vendor/pacerd/pacerd"
MINUTE, HOUR, DAY = 60.0, 3600.0, 86400.0

# The name, how much of the work is done with it, and how full its week is when the history ends.
ACCOUNTS = {
    "0000ac3e-0000-4000-8000-00000000ac3e": ("Acme", 0.60, 0.62),
    "0000610b-0000-4000-8000-00000000610b": ("Globex", 0.28, 0.19),
    "0001217e-0000-4000-8000-00000001217e": ("Initech", 0.12, 0.44),
}
# The folders that agents run in, how often, and how much is written there for what is read.
# `storefront.checkout` is a worktree of `storefront`, `docs-next` began as a copy of `docs-site`,
# and `data-jobs` is no repository. `old-shop` is gone: only the first sessions were there.
FOLDERS = {"storefront": (4, 1.0), "storefront/web": (3, 1.3), "storefront/server": (1, 0.8),
           "storefront.checkout": (1, 1.0), "billing-api": (5, 0.7), "mobile-app": (4, 1.2), "infra": (2, 0.5),
           "docs-site": (2, 2.2), "docs-next": (1, 1.9), "data-jobs": (1, 0.4), "old-shop": (0, 1.0)}
# How often, dollars for a million tokens, only to let the limits rise about as they would, and how
# much it writes.
MODELS = {"claude-opus-4-8": (6, 5, 25, 1.0), "claude-sonnet-5": (4, 2, 10, 0.8), "claude-fable-5": (3, 10, 50, 1.4),
          "claude-haiku-4-5-20251001": (1, 1, 5, 0.5), "claude-sonnet-4-6": (0, 3, 15, 0.7)}
OPUS, SONNET, FABLE, HAIKU, OLD_SONNET = MODELS


class Windows:
    """What an account has used of its limits."""

    def __init__(self, week: float, now: float, nth: int) -> None:
        """`week` is how many dollars use it up, and the other limits are parts of that."""
        self.caps = (week / 3.6, week, week * 0.7)
        self.hours_end = 0.0
        # Each account's week ends at another time, as they do.
        self.week_end = (now // HOUR) * HOUR + (3.1 + 2.1 * nth) % 7 * DAY
        while self.week_end > now - 400 * DAY:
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
        """What the server says of them. Of Fable's it only does to whoever asked Fable."""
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
        self.home, self.data, self.now = folder, folder / "data", now
        self.chance = random.Random(7)
        self.windows = self.limits({account: 1 for account in ACCOUNTS})
        self.answers = 0

    def limits(self, weeks: dict) -> dict:
        return {account: Windows(weeks[account], self.now, nth) for nth, account in enumerate(ACCOUNTS)}

    def answer(self, at: float, session: dict, model: str) -> tuple[str, float]:
        """One answer of a model, as Claude Code writes it down, and the dollars it took."""
        chance, (_, per_in, per_out, talks) = self.chance, MODELS[model]
        self.answers += 1
        session["read"] = min(session["read"] + chance.randrange(500, 6000), 180_000)
        # A helper reads a part of it, and what it read is kept for five minutes and not for an hour.
        read, hour = (session["read"] // 4, 0) if model == HAIKU else (session["read"], chance.uniform(0.5, 1))
        out, wrote = int(chance.lognormvariate(6.6, 1.0) * talks * session["talks"]), chance.randrange(300, 9000)
        hour = int(wrote * hour)
        cost = (read * per_in * 0.1 + ((wrote - hour) * 1.25 + hour * 2) * per_in + out * per_out) / 1e6
        usage = {"input_tokens": chance.randrange(3, 60), "output_tokens": out,
                 "cache_read_input_tokens": read, "cache_creation_input_tokens": wrote,
                 "cache_creation": {"ephemeral_5m_input_tokens": wrote - hour, "ephemeral_1h_input_tokens": hour}}
        message = {"id": f"msg_{self.answers}", "role": "assistant", "model": model, "stop_reason": "end_turn",
                   "usage": usage, "content": []}
        line = json.dumps({"type": "assistant", "timestamp": iso(at), "requestId": f"req_{self.answers}",
                           "uuid": f"u{self.answers}", "sessionId": session["id"], "cwd": session["cwd"],
                           "version": "2.1.353", "message": message})
        return line, cost

    def reading(self, at: float, session: dict, model: str) -> None:
        """What the plugin tells Pacer of that answer."""
        limits = self.windows[session["account"]].said(model == FABLE)
        told = {"v": 1, "at": int(at * 1000), "session": session["id"], "client": "2.1.353",
                "account": session["account"], "model": model, "status": 200, "limits": limits}
        file = self.data / "inbox" / f"plugin-{session['id']}-{int(at * 1000)}.json"
        file.write_text(json.dumps(told))
        os.utime(file, (at, at))

    def session(self, nth: int, account: str, folder: str | None = None) -> dict:
        folder = folder or self.chance.choices(list(FOLDERS), [it[0] for it in FOLDERS.values()])[0]
        cwd = self.home / "code" / folder
        return {"id": f"{nth:08x}-0000-4000-8000-{nth:012x}", "account": account, "cwd": str(cwd), "read": 12_000,
                "talks": FOLDERS[folder][1],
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
            line, cost = self.answer(now, session, OPUS)
            self.windows[session["account"]].add(now, cost, False)
            with (session["file"] / f"{session['id']}.jsonl").open("a") as file:
                file.write(line + "\n")
            if now - session.get("told", 0) > 20:
                session["told"] = now
                self.reading(now, session, OPUS)
            time.sleep(2)

    def checkouts(self, began: float) -> None:
        code = self.home / "code"
        me = {"HOME": str(self.home), "PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1"} | {
            f"GIT_{who}_{what}": "someone@acme.example" for who in ("AUTHOR", "COMMITTER") for what in ("NAME", "EMAIL")} | {
            # A repository is known by its first commit, and that by its moment too.
            f"GIT_{who}_DATE": f"{int(began)} +0000" for who in ("AUTHOR", "COMMITTER")}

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
            # A working day from seven hours before the hour it is now to four after, with little at
            # the weekend. Of today there is what is over.
            hour = self.now - ago * DAY
            rests = datetime.fromtimestamp(hour).weekday() >= 5 and ago > 0
            for _ in range(chance.randrange(0, 3) if rests else chance.randrange(4, 14)):
                plan.append((hour + chance.uniform(-6.9, 3) * HOUR, chance.uniform(12, 100) * MINUTE,
                             chance.choices(names, share)[0], None))
        # And what goes on now: the first account has begun its five hours two hours ago.
        plan += [(self.now - 7 * HOUR, 80 * MINUTE, names[0], OPUS), (self.now - 1.95 * HOUR, DAY, names[0], FABLE),
                 (self.now - 80 * MINUTE, 70 * MINUTE, names[1], OPUS), (self.now - 4 * HOUR, HOUR, names[2], SONNET)]

        answers = []
        for nth, (start, length, account, main) in enumerate(sorted(plan, key=lambda it: it[0])):
            session = self.session(nth + 1, account, "old-shop" if nth < 3 else None)
            main = main or chance.choices(list(MODELS), [it[0] for it in MODELS.values()])[0]
            if main == FABLE and account != names[0]:
                main = OPUS  # only one of them has a limit of its own for it
            # A model is followed by the next one, and people change to it one after the other.
            if main == SONNET and start < self.now - chance.uniform(0.5, 0.75) * days * DAY:
                main = OLD_SONNET
            at = start
            while at < min(start + length, self.now - 5):
                answers.append((at, session, HAIKU if chance.random() < 0.15 else main))
                at += chance.uniform(15, 100)

        # All of them in the order of time, as the limits rise by the answers of every session. Twice,
        # as only all of them tell how much a week has to hold to be as full as it should be.
        (self.data / "inbox").mkdir(parents=True)
        texts, costs = {}, []
        for at, session, model in sorted(answers, key=lambda it: it[0]):
            line, cost = self.answer(at, session, model)
            texts.setdefault(session["id"], (session, []))[1].append(line)
            costs.append((at, session, model, cost))
            self.windows[session["account"]].add(at, cost, model == FABLE)
        self.windows = self.limits({account: max(self.windows[account].used[1], 1) / full
                                    for account, (_, _, full) in ACCOUNTS.items()})
        for at, session, model, cost in costs:
            self.windows[session["account"]].add(at, cost, model == FABLE)
            if model != HAIKU and at - session.get("told", 0) > 6 * MINUTE or at > self.now - 5 * MINUTE:
                session["told"] = at
                self.reading(at, session, model)
        self.checkouts(self.now - (days + 2) * DAY)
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
    code = str(socket.parent.parent / "code")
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
    ends = asked.add_mutually_exclusive_group()
    ends.add_argument("--busy", action="store_true")
    ends.add_argument("--still", action="store_true")
    asked.add_argument("--unpriced", action="store_true")
    asked.add_argument("--into-home", action="store_true")
    asked = asked.parse_args()
    if asked.unpriced:
        MODELS["claude-nimbus-1"] = (1, 5, 25)
    folder = asked.folder.resolve()
    if asked.into_home:
        # A disposable Mac's own home, for programs that read it as people's are read.
        history = History(folder, time.time())
        history.home = Path.home()
        history.write(asked.days)
        print(f"{history.answers} invented answers in {history.home}", flush=True)
        return 0

    socket = folder / "data" / "pacer.sock"
    if len(str(socket)) > 103:
        return print(f"too long for a socket: {socket}", file=sys.stderr) or 1
    if not PACERD.exists():
        return print("no Vendor/pacerd/pacerd: run `make vendor`", file=sys.stderr) or 1

    still = {}
    if asked.still:
        lines = subprocess.run([ROOT / "bin/fixed-clock.sh"], check=True, capture_output=True, text=True).stdout
        still = dict(line.split("=", 1) for line in lines.splitlines())
        os.environ["TZ"] = still["TZ"]
        time.tzset()
    history = History(folder, float(still.get("PACER_FIXED_NOW", time.time())))
    if not history.data.exists():
        history.write(asked.days)
        print(f"{history.answers} invented answers in {folder}", flush=True)
    nowhere = {"ALL_PROXY": "http://127.0.0.1:1", "HTTPS_PROXY": "http://127.0.0.1:1"}
    env = {"HOME": str(history.home), "PACER_DATA_DIR": str(history.data), "PATH": "/usr/bin:/bin",
           "PACER_TELEMETRY": "off", **nowhere} | {k: v for k, v in os.environ.items() if k in ("TZ", "LANG")} | still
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
