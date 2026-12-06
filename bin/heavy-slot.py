#!/usr/bin/env python3
"""Machine-wide counting lock for heavy dev steps (#532).

    python3 -I bin/heavy-slot.py [-l LABEL] -- COMMAND [ARGS...]

Takes an flock on one of PACER_HEAVY_SLOTS (default 2) files under
PACER_HEAVY_SLOT_DIR (default ~/Library/Caches/Pacer-dev-builds/slots), waiting
until one is free, then runs COMMAND as a child and exits with its status
(128+N if it died of signal N). This process holds the lock on its open file
and the child does NOT inherit it, so a background grandchild that outlives
the step cannot keep the slot; the kernel drops the lock when this process
ends, however it ends (kill -9 included): no pid bookkeeping, nothing stale.
SIGINT/SIGTERM/SIGHUP are forwarded to the child's process group.
PACER_HEAVY_HELD=1 is set for the step so a nested locked target skips the
lock instead of waiting on itself. macOS has no flock(1), hence this.

The waiting and acquired lines go to the controlling terminal (/dev/tty), so
no pipe or redirect in the Makefile hides them (`make verify` greps its
output, `make test` logs it); with no terminal they go to stderr.
PACER_HEAVY_TTY names another file for them (the self-test).
"""
import fcntl, os, signal, subprocess, sys, time

POLL = float(os.environ.get("PACER_HEAVY_POLL", "3"))


def say(msg):
    try:
        with open(os.environ.get("PACER_HEAVY_TTY") or "/dev/tty", "a") as tty:
            tty.write(msg + "\n")
        return
    except OSError:
        pass
    try:
        print(msg, file=sys.stderr, flush=True)
    except OSError:
        pass


def die(sig, _frame):
    sys.exit(128 + sig)


def run(cmd):
    """Run cmd as a child without the lock fd; return its exit status."""
    tty = None
    try:
        tty = os.open("/dev/tty", os.O_RDWR | os.O_CLOEXEC)
    except OSError:
        pass
    try:
        child = subprocess.Popen(cmd, close_fds=True, pass_fds=(), preexec_fn=lambda: os.setpgid(0, 0))
    except OSError as e:
        print("heavy-slot: %s: %s" % (cmd[0], e.strerror), file=sys.stderr)
        return 127
    # Its own group, so the signals below reach what it started; hand it the
    # terminal so Ctrl-C and tty reads still work, and take it back after.
    old = signal.signal(signal.SIGTTOU, signal.SIG_IGN)
    given = False
    if tty is not None and os.isatty(0):
        try:
            os.tcsetpgrp(tty, child.pid)
            given = True
        except OSError:
            pass

    def forward(sig, _frame):
        try:
            os.killpg(child.pid, sig)
        except OSError:
            pass

    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, forward)
    rc = child.wait()
    if given:
        try:
            os.tcsetpgrp(tty, os.getpgrp())
        except OSError:
            pass
    signal.signal(signal.SIGTTOU, old)
    return 128 - rc if rc < 0 else rc


def main(argv):
    label = "?"
    while argv and argv[0] != "--":
        if argv[0] == "-l" and len(argv) > 1:
            label, argv = argv[1], argv[2:]
        else:
            sys.exit("usage: heavy-slot.py [-l LABEL] -- COMMAND ...")
    cmd = argv[1:]
    if not cmd:
        sys.exit("usage: heavy-slot.py [-l LABEL] -- COMMAND ...")
    try:
        n = int(os.environ.get("PACER_HEAVY_SLOTS", "2"))
    except ValueError:
        n = 2
    if n <= 0 or os.environ.get("PACER_HEAVY_HELD"):
        os.execvp(cmd[0], cmd)
    d = os.environ.get("PACER_HEAVY_SLOT_DIR") or os.path.expanduser(
        "~/Library/Caches/Pacer-dev-builds/slots")
    os.makedirs(d, exist_ok=True)
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, die)
    last = None
    while True:
        busy = []
        for i in range(n):
            path = os.path.join(d, "slot.%d" % i)
            fd = os.open(path, os.O_RDWR | os.O_CREAT, 0o644)  # not inheritable
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError:
                try:
                    busy.append(os.pread(fd, 200, 0).decode(errors="replace").strip() or "?")
                except OSError:
                    busy.append("?")
                os.close(fd)
                continue
            os.ftruncate(fd, 0)
            os.pwrite(fd, label.encode(), 0)
            os.environ["PACER_HEAVY_HELD"] = "1"
            if last:
                say("heavy-build slot acquired")
            return run(cmd)  # fd stays open here until this process ends
        msg = "waiting for a heavy-build slot: %d in use by %s" % (len(busy), "; ".join(busy))
        if msg != last:  # one line, again only if the holders change
            say(msg)
            last = msg
        time.sleep(POLL)


try:
    sys.exit(main(sys.argv[1:]))
except KeyboardInterrupt:
    sys.exit(130)
