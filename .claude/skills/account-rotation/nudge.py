#!/usr/bin/env python3
"""Sessions to nudge when a hold ends.

  python3 -I nudge.py [START_EPOCH END_EPOCH]     (default: the last hold)

With no account to go to, `pacer wait` can exit 20 (the reset is beyond
--max-wait) and tell the session to checkpoint and stop. That is a clean stop:
no limit error for stuck.py to find, and nothing left running to wake it
(2026-12-15 10:08Z hold: three sessions sat idle after room came back).

So this lists every live session that was working when the hold began, from the
session registry and transcript modification times only (no transcript is
opened):

  stopped   wrote nothing after the hold began: nudge it
  woke      wrote during the hold (a timer or a message), and may still have
            dropped its work: nudge it conditionally
"""
import glob, json, os, sys, time

WORKING = 2 * 3600   # wrote this recently before the hold: it was working
SETTLE = 600         # the checkpoint it writes as the hold begins

home = os.path.expanduser("~")
state = os.environ.get("ROTATE_STATE") or os.path.join(
    os.environ.get("ROTATE_HOME", f"{home}/.local/state/pacer-account-rotation"), "state")
if len(sys.argv) > 2:
    start, end = float(sys.argv[1]), float(sys.argv[2])
else:
    try:
        start, end = map(float, open(f"{state}/hold.last").read().split()[:2])
    except (OSError, ValueError):
        sys.exit(0)

written = {}
for root in [f"{home}/.claude/projects", f"{home}/.config/claude/projects"]:
    for p in glob.glob(f"{root}/*/*.jsonl"):
        try:
            sid = os.path.basename(p)[:-6]
            written[sid] = max(written.get(sid, 0), os.path.getmtime(p))
        except OSError:
            pass

me = os.environ.get("CLAUDE_CODE_SESSION_ID", "")
rows = []
for f in glob.glob(f"{home}/.claude/sessions/*.json"):
    try:
        s = json.load(open(f))
        os.kill(int(s["pid"]), 0)
    except PermissionError:
        pass
    except (OSError, ValueError, KeyError, TypeError):
        continue
    sid, last = s.get("sessionId"), written.get(s.get("sessionId"))
    if not last or sid == me or last < start - WORKING:
        continue
    kind = "stopped" if last <= start + SETTLE else "woke"
    rows.append((kind, s.get("name") or sid[:8], last))
if rows:
    hm = lambda t: time.strftime("%a %H:%MZ", time.gmtime(t))
    print(f"nudge (hold {hm(start)} to {hm(end)}):")
    for kind, name, last in sorted(rows):
        print(f"  {kind:8}{name} (last wrote {hm(last)})")
