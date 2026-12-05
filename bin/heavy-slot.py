#!/usr/bin/env python3
"""Machine-wide counting lock for heavy dev steps (#532).

    python3 -I bin/heavy-slot.py [-l LABEL] -- COMMAND [ARGS...]

Takes an flock on one of PACER_HEAVY_SLOTS (default 2) files under
PACER_HEAVY_SLOT_DIR (default ~/Library/Caches/Pacer-dev-builds/slots), waiting
until one is free, then execs COMMAND with the file descriptor inherited. The
lock lives on that open file, so the kernel drops it when the step and its
children end, however they end (kill -9 included): no pid bookkeeping, nothing
stale. PACER_HEAVY_HELD=1 is set for the step so a nested locked target skips
the lock instead of waiting on itself. macOS has no flock(1), hence this.
"""
import fcntl, os, sys, time

POLL = float(os.environ.get("PACER_HEAVY_POLL", "3"))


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
    last = None
    while True:
        busy = []
        for i in range(n):
            path = os.path.join(d, "slot.%d" % i)
            fd = os.open(path, os.O_RDWR | os.O_CREAT, 0o644)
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
            os.set_inheritable(fd, True)
            os.environ["PACER_HEAVY_HELD"] = "1"
            if last:
                print("heavy-build slot acquired", flush=True)
            os.execvp(cmd[0], cmd)
        msg = "waiting for a heavy-build slot: %d in use by %s" % (len(busy), "; ".join(busy))
        if msg != last:  # one line, again only if the holders change
            print(msg, flush=True)
            last = msg
        time.sleep(POLL)


main(sys.argv[1:])
