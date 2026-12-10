#!/usr/bin/env python3
"""Warm builder slots (#605): a few persistent, already-built worktrees.

    bin/dev-slot.py acquire <branch> [--base <ref>]   prints the slot's path (stdout only)
    bin/dev-slot.py release [<path-or-branch>] [--force-keep]
    bin/dev-slot.py list
    bin/dev-slot.py warm [<n>]

(`bin/dev-slot.sh` is the same thing; it only runs this under python3 -I.)

A fresh worktree has nothing compiled, so a builder's first `make test-changed`
recompiles all of PacerCore (about 6 CPU-minutes). A slot keeps `PacerCore/.build`
and `Build/` between tasks: `acquire` switches it to the task's branch and the
first build recompiles only what differs from the slot's last build.

Slots are `.worktrees/slot-1 .. slot-N` (N = PACER_DEV_SLOTS, default 3; 0 means
no pool, and `acquire` makes a normal fresh worktree with `wt`). Only slot-*
worktrees are ever touched, and no branch is ever deleted.

The lock lasts for the task, across separate tool calls, so it cannot be a held
flock. It is a directory `<git-common-dir>/pacer-dev-slots/slot-N.lock`: mkdir
is atomic, and its `info` file holds the note, the branch and the epoch time.
A lock is stale, and is reclaimed with a message, when it is older than 24 h
(PACER_DEV_SLOT_MAX_AGE, seconds) or its branch no longer exists locally.
"""
import os, shutil, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
MAX_AGE = float(os.environ.get("PACER_DEV_SLOT_MAX_AGE", 24 * 3600))


def say(msg):
    print("dev-slot: " + msg, file=sys.stderr, flush=True)


def die(msg, code=1):
    say(msg)
    sys.exit(code)


def git(*args, cwd=None, check=False):
    r = subprocess.run(["git"] + list(args), cwd=cwd, capture_output=True, text=True)
    if check and r.returncode:
        die("git %s failed: %s" % (" ".join(args), r.stderr.strip()))
    return r


def out(*args, cwd=None):
    r = git(*args, cwd=cwd)
    return r.stdout.strip() if r.returncode == 0 else ""


class Repo:
    def __init__(self):
        common = out("rev-parse", "--path-format=absolute", "--git-common-dir")
        if not common:
            die("not inside a git repository")
        self.common = common
        self.root = os.path.dirname(common)  # the main checkout
        self.pool = os.path.join(self.root, ".worktrees")
        self.locks = os.path.join(common, "pacer-dev-slots")
        try:
            self.n = int(os.environ.get("PACER_DEV_SLOTS", "3"))
        except ValueError:
            self.n = 3

    def path(self, i):
        return os.path.join(self.pool, "slot-%d" % i)

    def lock(self, i):
        return os.path.join(self.locks, "slot-%d.lock" % i)

    def slots(self):
        return range(1, self.n + 1)


def read_info(lock):
    info = {}
    try:
        for line in open(os.path.join(lock, "info")).read().splitlines():
            k, _, v = line.partition("=")
            info[k] = v
    except OSError:
        pass
    return info


def branch_exists(repo, b):
    return bool(b) and git("show-ref", "--verify", "--quiet", "refs/heads/" + b, cwd=repo.root).returncode == 0


def stale_reason(repo, lock):
    info = read_info(lock)
    try:
        t = float(info.get("time", "0"))
    except ValueError:
        t = 0
    if time.time() - t > MAX_AGE:
        return "older than %dh" % (MAX_AGE // 3600)
    if not branch_exists(repo, info.get("branch")):
        return "its branch %r no longer exists locally" % info.get("branch")
    return None


def take(repo, i, branch, note):
    """Atomically take slot i's lock; reclaim it if stale. False when held."""
    lock = repo.lock(i)
    os.makedirs(repo.locks, exist_ok=True)
    for _ in range(2):
        try:
            os.mkdir(lock)
        except FileExistsError:
            why = stale_reason(repo, lock)
            if not why:
                return False
            info = read_info(lock)
            say("reclaiming slot-%d: lock (%s, branch %s) is stale: %s"
                % (i, info.get("note", "?"), info.get("branch", "?"), why))
            shutil.rmtree(lock, ignore_errors=True)
            continue
        write_info(lock, branch, note)
        return True
    return False


def write_info(lock, branch, note):
    tmp = os.path.join(lock, "info.tmp")
    with open(tmp, "w") as f:
        f.write("note=%s\nbranch=%s\ntime=%d\n" % (note, branch, time.time()))
    os.replace(tmp, os.path.join(lock, "info"))


def drop(repo, i):
    shutil.rmtree(repo.lock(i), ignore_errors=True)


def make_note():
    return os.environ.get("PACER_SLOT_NOTE") or "%s in %s" % (os.environ.get("USER", "?"), os.getcwd())


def ensure_worktree(repo, i):
    p = repo.path(i)
    if os.path.isdir(p):
        return True
    os.makedirs(repo.pool, exist_ok=True)
    say("creating slot-%d" % i)
    r = git("worktree", "add", "--detach", p, "origin/main", cwd=repo.root)
    if r.returncode:
        say("could not create slot-%d: %s" % (i, r.stderr.strip()))
        return False
    # The gitignored vendored frameworks, as `wt switch --create` would copy.
    if os.path.exists(os.path.join(repo.root, ".worktreeinclude")) and shutil.which("wt"):
        subprocess.run(["wt", "step", "copy-ignored"], cwd=p, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL)
    return True


def unsafe_reason(p):
    """Why a slot may not be handed out: uncommitted tracked changes or unpushed commits."""
    if out("status", "--porcelain", "--untracked-files=no", cwd=p):
        return "uncommitted tracked changes"
    br = out("symbolic-ref", "-q", "--short", "HEAD", cwd=p)
    if not br:
        return None  # detached: the state release leaves it in
    up = git("rev-parse", "--verify", "-q", "@{u}", cwd=p)
    rng = "@{u}..HEAD" if up.returncode == 0 else "origin/main..HEAD"
    if out("rev-list", "--count", rng, cwd=p) not in ("", "0"):
        return "unpushed commits on %s" % br
    return None


def cmd_acquire(args):
    base, branch = None, None
    while args:
        a = args.pop(0)
        if a == "--base" and args:
            base = args.pop(0)
        elif branch is None and not a.startswith("-"):
            branch = a
        else:
            die("usage: dev-slot acquire <branch> [--base <ref>]")
    if not branch:
        die("usage: dev-slot acquire <branch> [--base <ref>]")
    repo = Repo()
    git("fetch", "-q", "origin", cwd=repo.root)
    base = base or "origin/main"
    if repo.n <= 0:
        r = subprocess.run(["wt", "switch", "--create", branch, "--base", base, "--no-cd"],
                           cwd=repo.root, stdout=subprocess.DEVNULL, stderr=sys.stderr)
        if r.returncode:
            die("wt switch --create failed", r.returncode)
        for line in out("worktree", "list", "--porcelain", cwd=repo.root).split("\n\n"):
            if "branch refs/heads/%s\n" % branch in line + "\n":
                print(line.split("\n")[0][len("worktree "):])
                return
        die("created %s but cannot find its worktree" % branch)
    for i in repo.slots():
        info = read_info(repo.lock(i))
        if info.get("branch") == branch and os.path.isdir(repo.lock(i)) and not stale_reason(repo, repo.lock(i)):
            say("slot-%d already holds %s; reusing it" % (i, branch))
            print(repo.path(i))
            return
    skipped = []
    for i in repo.slots():
        if not take(repo, i, branch, make_note()):
            skipped.append("slot-%d held" % i)
            continue
        ok = False
        try:
            if not ensure_worktree(repo, i):
                skipped.append("slot-%d not creatable" % i)
                continue
            p = repo.path(i)
            why = unsafe_reason(p)
            if why:
                say("slot-%d refused: %s; trying the next" % (i, why))
                skipped.append("slot-%d dirty" % i)
                continue
            git("fetch", "-q", "origin", cwd=p)
            r = git("switch", "--no-track", "-C", branch, base, cwd=p)
            if r.returncode:
                die("git switch -C %s %s failed in slot-%d: %s" % (branch, base, i, r.stderr.strip()))
            # No -x: ignored files (Build/, PacerCore/.build, Vendor/ frameworks) stay.
            git("clean", "-fdq", cwd=p)
            ok = True
            say("slot-%d acquired for %s" % (i, branch))
            print(p)
            return
        finally:
            if not ok:
                drop(repo, i)
    die("no free slot (%s). Raise PACER_DEV_SLOTS, release one, or use `wt switch --create`."
        % ", ".join(skipped))


def find_slot(repo, target):
    """Slot number for a path, a branch name, or (no target) the current directory."""
    if target is None or os.path.exists(target):
        p = os.path.realpath(target or os.getcwd())
        for i in range(1, 1000):
            sp = os.path.realpath(repo.path(i))
            if p == sp or p.startswith(sp + os.sep):
                return i
            if i > repo.n and not os.path.isdir(repo.path(i)):
                break
        die("%s is not inside a slot-* worktree" % p)
    for i in range(1, 1000):
        if read_info(repo.lock(i)).get("branch") == target:
            return i
        if i > repo.n and not os.path.isdir(repo.lock(i)):
            break
    die("no slot holds branch %r" % target)


def cmd_release(args):
    force = "--force-keep" in args
    args = [a for a in args if a != "--force-keep"]
    repo = Repo()
    i = find_slot(repo, args[0] if args else None)
    p = repo.path(i)
    if not force:
        missing = []
        if out("status", "--porcelain", "--untracked-files=no", cwd=p):
            missing.append("the tree has uncommitted tracked changes")
        br = out("symbolic-ref", "-q", "--short", "HEAD", cwd=p)
        head = out("rev-parse", "HEAD", cwd=p)
        if br:
            up = out("rev-parse", "--verify", "-q", "@{u}", cwd=p)
            if not up:
                missing.append("%s has no upstream (push it)" % br)
            elif up != head:
                missing.append("%s is not pushed (HEAD differs from its upstream)" % br)
        if missing:
            die("slot-%d not released: %s. Commit and push, or pass --force-keep to drop the "
                "lock and leave the branch checked out." % (i, "; ".join(missing)))
        git("fetch", "-q", "origin", cwd=p)
        r = git("switch", "--detach", "origin/main", cwd=p)
        if r.returncode:
            die("git switch --detach origin/main failed: %s" % r.stderr.strip())
    drop(repo, i)
    say("slot-%d released%s" % (i, " (branch left checked out)" if force else ""))


def du(path):
    r = subprocess.run(["du", "-sh", path], capture_output=True, text=True)
    return r.stdout.split()[0] if r.returncode == 0 and r.stdout else "?"


def cmd_list(_args):
    repo = Repo()
    if repo.n <= 0:
        print("no pool (PACER_DEV_SLOTS=0)")
        return
    for i in repo.slots():
        p = repo.path(i)
        lock = repo.lock(i)
        if os.path.isdir(lock):
            info = read_info(lock)
            age = int((time.time() - float(info.get("time", "0") or 0)) / 60)
            why = stale_reason(repo, lock)
            state = "held by %s (%s) for %dm%s" % (info.get("branch", "?"), info.get("note", "?"), age,
                                                    ", STALE: " + why if why else "")
        else:
            state = "free"
        if not os.path.isdir(p):
            print("slot-%d  %s  (not created yet)" % (i, state))
            continue
        cur = out("symbolic-ref", "-q", "--short", "HEAD", cwd=p) or "detached@" + out("rev-parse", "--short", "HEAD", cwd=p)
        b = os.path.join(p, "PacerCore", ".build")
        built = "built %s" % du(b) if os.path.isdir(b) else "no build products"
        print("slot-%d  %s  on %s  %s  %s" % (i, state, cur, built, p))


def cmd_warm(args):
    repo = Repo()
    if repo.n <= 0:
        die("no pool (PACER_DEV_SLOTS=0)")
    nums = [int(args[0])] if args else list(repo.slots())
    heavy = os.path.join(HERE, "heavy-slot.py")
    for i in nums:
        if i not in repo.slots():
            die("slot-%d is outside the pool (1..%d)" % (i, repo.n))
        if not take(repo, i, "(warming)", make_note()):
            say("slot-%d is held; skipping" % i)
            continue
        # The lock's branch is not a real branch: stale check would reclaim it, so
        # pin it to something that exists while the build runs.
        write_info(repo.lock(i), out("rev-parse", "--abbrev-ref", "HEAD", cwd=repo.root) or "main", make_note())
        try:
            if not ensure_worktree(repo, i):
                continue
            p = repo.path(i)
            if os.path.isdir(os.path.join(p, "PacerCore", ".build")):
                say("slot-%d already has build products" % i)
                continue
            say("warming slot-%d (make test FILTER=CSVFieldTests, under the heavy-step lock)" % i)
            r = subprocess.run([sys.executable, "-I", heavy, "-l", "warm slot-%d" % i, "--",
                                "make", "test", "FILTER=CSVFieldTests"], cwd=p, stdout=sys.stderr)
            if r.returncode:
                say("warm of slot-%d failed (exit %d)" % (i, r.returncode))
        finally:
            drop(repo, i)


def main(argv):
    if not argv or argv[0] not in ("acquire", "release", "list", "warm"):
        die("usage: dev-slot.sh acquire <branch> [--base <ref>] | release [<path-or-branch>] [--force-keep] | list | warm [<n>]", 2)
    {"acquire": cmd_acquire, "release": cmd_release, "list": cmd_list, "warm": cmd_warm}[argv[0]](argv[1:])


if __name__ == "__main__":
    main(sys.argv[1:])
