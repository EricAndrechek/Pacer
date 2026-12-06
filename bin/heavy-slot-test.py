#!/usr/bin/env python3
"""Self-test of bin/heavy-slot.py and its build-env.sh switch. Seconds, no build.
Run with: python3 -I bin/heavy-slot-test.py (make test-heavy-slots)."""
import os, signal, subprocess, sys, tempfile, time

BIN = os.path.dirname(os.path.abspath(__file__))
SLOT = [sys.executable, "-I", os.path.join(BIN, "heavy-slot.py")]
fails = []


def check(name, ok):
    print(("ok   " if ok else "FAIL ") + name)
    if not ok:
        fails.append(name)


with tempfile.TemporaryDirectory() as tmp:
    env = {k: v for k, v in os.environ.items() if not k.startswith("PACER_HEAVY") and k not in ("CI", "PACER_FOREGROUND")}
    env.update(PACER_HEAVY_SLOT_DIR=os.path.join(tmp, "slots"), PACER_HEAVY_SLOTS="2", PACER_HEAVY_POLL="0.2")

    def step(label, script, e=env):
        return subprocess.Popen(SLOT + ["-l", label, "--", "/bin/sh", "-c", script], env=e,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

    # 3 steps, 2 slots: never more than 2 at once. Each logs start/end times.
    log = os.path.join(tmp, "log")
    body = 'echo "s $$" >> %s; sleep 1; echo "e $$" >> %s' % (log, log)
    ps = [step("t%d" % i, body) for i in range(3)]
    for p in ps:
        p.communicate(timeout=30)
    running = peak = 0
    for line in open(log).read().splitlines():
        running += 1 if line[0] == "s" else -1
        peak = max(peak, running)
    check("3 steps, 2 slots: peak concurrency is 2", peak == 2 and running == 0)

    # The waiting line names the holders.
    a, b = step("holderA", "sleep 30"), step("holderB", "sleep 30")
    time.sleep(0.8)
    c = step("waiter", "echo done")
    time.sleep(0.8)
    check("waiter still blocked", c.poll() is None)
    # A killed holder frees its slot (kernel releases the flock).
    a.kill(); a.wait()
    out, _ = c.communicate(timeout=10)
    check("killed holder frees its slot", "done" in out)
    check("waiting line names the holders", "waiting for a heavy-build slot: 2 in use by" in out and "holderB" in out)
    b.kill(); b.wait()

    # Nesting: a step holding both slots runs a nested one without deadlock.
    e1 = dict(env, PACER_HEAVY_SLOTS="1")
    inner = " ".join(SLOT) + " -l inner -- echo nested-ok"
    p = step("outer", inner, e1)
    out, _ = p.communicate(timeout=10)
    check("nesting does not deadlock", "nested-ok" in out)

    # The waiting line reaches the person even when stdout and stderr are
    # piped or redirected: it goes to the controlling terminal (stood in for
    # here by PACER_HEAVY_TTY), and to stderr when there is none.
    e1 = dict(env, PACER_HEAVY_SLOTS="1")
    h = step("holder", "sleep 30", e1)
    time.sleep(0.8)
    tty = os.path.join(tmp, "tty")
    e2 = dict(e1, PACER_HEAVY_TTY=tty)
    w = subprocess.Popen(SLOT + ["-l", "w", "--", "/bin/sh", "-c", "echo ran"], env=e2,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, text=True)
    time.sleep(0.8)
    check("waiting line reaches the tty under a redirect",
          os.path.exists(tty) and "waiting for a heavy-build slot" in open(tty).read())
    # Ctrl-C while waiting: quiet exit 130, no traceback.
    w.send_signal(signal.SIGINT)
    check("SIGINT while waiting exits 130", w.wait(timeout=10) == 130)
    # With no tty at all, stderr carries it.
    w2 = subprocess.Popen(SLOT + ["-l", "w", "--", "/bin/sh", "-c", "echo ran"], env=dict(e1, PACER_HEAVY_TTY="/nonexistent/x"),
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, start_new_session=True)
    time.sleep(0.8)
    w2.send_signal(signal.SIGINT)
    o, err = w2.communicate(timeout=10)
    check("no tty: waiting line on stderr, no traceback, 130",
          "waiting for a heavy-build slot" in err and "Traceback" not in err and w2.returncode == 130)
    h.kill(); h.wait()

    # A background grandchild that outlives its step does not keep the slot.
    t0 = time.time()
    g = step("bg", "sleep 4 >/dev/null 2>&1 &", e1)
    g.communicate(timeout=10)
    q = step("next", "echo got", e1)
    out, _ = q.communicate(timeout=10)
    check("grandchild does not hold the slot", "got" in out and time.time() - t0 < 3.5)

    # Exit codes and signal forwarding.
    p = step("rc", "exit 7", e1)
    p.communicate(timeout=10)
    check("exit status passes through", p.returncode == 7)
    p = step("sig", "echo started; sleep 30", e1)
    p.stdout.readline()
    p.send_signal(signal.SIGTERM)
    p.wait(timeout=10)
    check("SIGTERM is forwarded; 128+15", p.returncode == 143)
    p = step("sigint", "echo started; sleep 30", e1)
    p.stdout.readline()
    p.send_signal(signal.SIGINT)
    p.wait(timeout=10)
    check("SIGINT is forwarded to the child's group", p.returncode == 130)
    p = step("killed", "echo started; kill -9 $$", e1)
    p.communicate(timeout=10)
    check("child killed by a signal exits 128+N", p.returncode == 137)

    # build-env.sh slot: prints a prefix normally, nothing when bypassed.
    def slot_env(**kw):
        return subprocess.run([os.path.join(BIN, "build-env.sh"), "slot"], env=dict(env, **kw),
                              capture_output=True, text=True).stdout.strip()
    check("build-env slot prints the helper", slot_env().endswith("heavy-slot.py"))
    check("PACER_FOREGROUND=1 bypasses", slot_env(PACER_FOREGROUND="1") == "")
    check("PACER_HEAVY_SLOTS=0 bypasses", slot_env(PACER_HEAVY_SLOTS="0") == "")
    check("CI bypasses", slot_env(CI="1") == "")
    check("nested (PACER_HEAVY_HELD) bypasses", slot_env(PACER_HEAVY_HELD="1") == "")

sys.exit(1 if fails else 0)
