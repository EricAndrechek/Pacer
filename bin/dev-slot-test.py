#!/usr/bin/env python3
"""Self-test of bin/dev-slot.sh against a THROWAWAY repo in a temp dir. Seconds, no build.
Run with: python3 -I bin/dev-slot-test.py (make test-dev-slots)."""
import os, subprocess, sys, tempfile, time

BIN = os.path.dirname(os.path.abspath(__file__))
SLOT = os.path.join(BIN, "dev-slot.sh")
fails = []


def check(name, ok):
    print(("ok   " if ok else "FAIL ") + name)
    if not ok:
        fails.append(name)


def sh(*cmd, cwd, env=None):
    return subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, env=env)


with tempfile.TemporaryDirectory() as tmp:
    tmp = os.path.realpath(tmp)
    origin, repo = os.path.join(tmp, "origin.git"), os.path.join(tmp, "repo")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PACER_", "GIT_"))}
    env.update(PACER_DEV_SLOTS="2", PACER_SLOT_NOTE="selftest",
               GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")

    def g(*a, cwd=repo):
        r = sh("git", *a, cwd=cwd, env=env)
        assert r.returncode == 0, (a, r.stderr)
        return r.stdout.strip()

    def slot(*a, e=None):
        return sh(SLOT, *a, cwd=repo, env=e or env)

    sh("git", "init", "-q", "--bare", "-b", "main", origin, cwd=tmp)
    os.makedirs(repo)
    g("init", "-q", "-b", "main")
    open(os.path.join(repo, ".gitignore"), "w").write(".worktrees/\n.build/\n")
    open(os.path.join(repo, "a.txt"), "w").write("a\n")
    g("add", "-A"); g("commit", "-qm", "init")
    g("remote", "add", "origin", origin); g("push", "-q", "-u", "origin", "main")

    a = slot("acquire", "task-a")
    pa = a.stdout.strip()
    check("acquire prints exactly the path on stdout", a.returncode == 0 and a.stdout == pa + "\n"
          and pa == os.path.join(repo, ".worktrees", "slot-1") and os.path.isdir(pa))
    check("acquire sends messages to stderr", "slot-1 acquired" in a.stderr)
    check("branch checked out", g("symbolic-ref", "--short", "HEAD", cwd=pa) == "task-a")

    b = slot("acquire", "task-b")
    pb = b.stdout.strip()
    check("second acquire gets a distinct slot", b.returncode == 0 and pb != pa and pb.endswith("slot-2"))

    c = slot("acquire", "task-c")
    check("held slots are not given twice (pool exhausted, nothing on stdout)",
          c.returncode != 0 and c.stdout == "" and "no free slot" in c.stderr)
    check("re-acquiring the same branch returns its slot", slot("acquire", "task-a").stdout.strip() == pa)

    # Build products survive acquire's clean; stray untracked files do not.
    os.makedirs(os.path.join(pa, "PacerCore", ".build"))
    open(os.path.join(pa, "PacerCore", ".build", "obj"), "w").write("x")
    open(os.path.join(pa, "stray.txt"), "w").write("x")
    open(os.path.join(pa, "a.txt"), "a").write("change\n")
    r = slot("release", pa)
    check("release refuses a dirty tree", r.returncode != 0 and "uncommitted" in r.stderr)
    g("commit", "-qam", "work", cwd=pa)
    r = slot("release", pa)
    slot_lock = os.path.join(repo, ".git", "pacer-dev-slots", "slot-1.lock")
    check("release refuses unpushed work", r.returncode != 0 and "no upstream" in r.stderr
          and os.path.isdir(slot_lock))
    g("push", "-q", "-u", "origin", "task-a", cwd=pa)
    r = slot("release", "task-a")
    check("release after push detaches, drops the lock", r.returncode == 0 and not os.path.exists(slot_lock)
          and sh("git", "symbolic-ref", "-q", "HEAD", cwd=pa, env=env).returncode != 0)

    d = slot("acquire", "task-d")
    check("released slot is reused; clean keeps .build, removes strays",
          d.stdout.strip() == pa and os.path.exists(os.path.join(pa, "PacerCore", ".build", "obj"))
          and not os.path.exists(os.path.join(pa, "stray.txt")))

    # A free slot with unpushed commits is refused, the next one tried.
    slot("release", "task-d", "--force-keep")
    open(os.path.join(pa, "b.txt"), "w").write("b\n"); g("add", "-A", cwd=pa); g("commit", "-qm", "unpushed", cwd=pa)
    slot("release", "task-b", "--force-keep")
    e = slot("acquire", "task-e")
    check("acquire skips a slot with unpushed commits", e.returncode == 0 and e.stdout.strip() == pb
          and "unpushed commits" in e.stderr)
    slot("release", "task-e", "--force-keep")
    check("--force-keep leaves the branch checked out", g("symbolic-ref", "--short", "HEAD", cwd=pb) == "task-e")

    # Stale lock: older than the limit.
    lock = os.path.join(repo, ".git", "pacer-dev-slots", "slot-2.lock")
    s = slot("acquire", "task-f")  # slot-1 dirty-unpushed, slot-2 free but task-e's commits? none: reclaimable
    check("setup: task-f got a slot", s.returncode == 0)
    fp = s.stdout.strip()
    flock = lock if fp.endswith("slot-2") else os.path.join(repo, ".git", "pacer-dev-slots", "slot-1.lock")
    info = os.path.join(flock, "info")
    open(info, "w").write("note=old\nbranch=task-f\ntime=%d\n" % (time.time() - 25 * 3600))
    g("push", "-q", "-u", "origin", "task-f", cwd=fp)
    h = slot("acquire", "task-h")
    check("a lock older than 24h is reclaimed with a message",
          "stale" in h.stderr and "older than 24h" in h.stderr and h.returncode == 0 and h.stdout.strip() == fp)

    # Stale lock: branch deleted locally.
    open(os.path.join(flock, "info"), "w").write("note=gone\nbranch=no-such-branch\ntime=%d\n" % time.time())
    i = slot("acquire", "task-i")
    check("a lock whose branch is gone is reclaimed", "no longer exists" in i.stderr and i.returncode == 0)

    l = slot("list")
    check("list shows every slot with branch and build state",
          l.returncode == 0 and "slot-1" in l.stdout and "slot-2" in l.stdout and "built" in l.stdout
          and "no build products" in l.stdout)

    z = slot("acquire", "task-z", e=dict(env, PACER_DEV_SLOTS="0"))
    check("PACER_DEV_SLOTS=0 does not use the pool, and the worktree stays in the temp dir",
          z.returncode == 0 and ".worktrees/slot-" not in z.stdout and os.path.realpath(z.stdout.strip()).startswith(tmp))

    lone = os.path.join(repo, ".worktrees", "slot-1")
    check("nothing outside slot-* touched: main checkout still on main",
          g("symbolic-ref", "--short", "HEAD") == "main" and os.path.isdir(lone))

print("\n%d failure(s)" % len(fails) if fails else "\nall ok")
sys.exit(1 if fails else 0)
