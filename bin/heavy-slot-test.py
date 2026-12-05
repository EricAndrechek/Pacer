#!/usr/bin/env python3
"""Self-test of bin/heavy-slot.py and its build-env.sh switch. Seconds, no build.
Run with: python3 -I bin/heavy-slot-test.py (make test-heavy-slots)."""
import os, subprocess, sys, tempfile, time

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
