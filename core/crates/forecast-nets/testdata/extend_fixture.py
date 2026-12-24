"""Adds cases to `timestral-5m.json` and PyTorch's raw outputs for its weekly cases, with the
arena's own code (`research/arena`: `kit.fm.meter_model.MeterModel` on Mistral AI's PyTorch
Timestral, the weights at the revision the fixture names). The cases that are in it are
recomputed and must come out as they are, within 2e-3 points, or this stops without writing; the
weekly ones, which had no raw outputs, are replaced by this run's whole answer.

    cd research/arena
    uv run --extra fm python <this file> <fixture.json> <out.json>

The weights must be in the Hugging Face cache (the arena reads them offline). The cases that are
added are the readings of cases that are there, cut as these situations cut them:

- `new-limit-*`: a limit that began minutes ago: the leading patches of the context observed nothing;
- `gap-*`: a gap that spans whole patches (the Mac slept), longer than the 2 h a reading is held;
- `stale-*`: the last reading is more than 2 h old: the forecast is flat at the meter now;
- `edge-*`: the last reading is exactly 2 h old (still held), and 1 ms older (a gap);
- `unsaid-*`: readings with no percent, and readings with no reset (they are idle, whatever their
  state says).

Every added case has `raw` too, weekly ones included. Python is the reference: where 0.9's
Python and this port differ on purpose (a window with no reading of its cycle, which Python
answers with the previous window's level, and a window's reading is never older than 120 days)
no case is made.
"""
import copy
import json
import sys
import tomllib
from pathlib import Path
from types import SimpleNamespace

import numpy as np
import polars as pl

ARENA = Path.cwd()
sys.path.insert(0, str(ARENA))

import pyarrow as pa  # noqa: E402
from arena.snapshot.schema import TABLES  # noqa: E402
from arena.types import Target  # noqa: E402
from kit.fm.meter_model import WINDOW_FOR, MeterModel  # noqa: E402

MIN = 60_000
HOUR = 60 * MIN
WEEK = 7 * 24 * HOUR
LEVELS = [0.05, 0.1, 0.25, 0.5, 0.75, 0.9, 0.95]
CONFIG = tomllib.loads((ARENA / "models/fm-timestral-5m-meter/model.toml").read_text())["config"]


def num(x, nd=6):
    """A float as the shortest JSON number within nd decimals (arena.cli_portfix._num)."""
    if x is None:
        return None
    x = float(x)
    if not np.isfinite(x):
        return None
    r = round(x, nd)
    return int(r) if r == int(r) and abs(r) < 2**53 else r


def arr(a):
    a = np.asarray(a, dtype=np.float64)
    return [arr(x) for x in a] if a.ndim > 1 else [num(x) for x in a]


def target_of(case):
    """Which of the arena's meters a case is: its window is hours or days long."""
    return Target.METER_5H if case["window_ms"] < 24 * HOUR else Target.METER_7D


def frame(case):
    """The readings of a case as the arena's meter_readings table."""
    r = case["readings"]
    keep = [i for i in range(len(r["at"])) if r["at"][i] >= case["history_start"]]
    n = len(keep)
    cols = {
        "t_event": [r["at"][i] for i in keep],
        "t_known": [r["known"][i] for i in keep],
        "t_known_src": ["observed"] * n,
        "account": ["a"] * n,
        "window_kind": [WINDOW_FOR[target_of(case)]] * n,
        "util_pct": [r["percent"][i] for i in keep],
        "resets_at": [r["resets"][i] for i in keep],
        "state": ["active" if r["active"][i] else "idle" for i in keep],
        "source": ["oauth"] * n,
        "origin": ["archive"] * n,
        "backwards_pp": [0.0] * n,
    }
    schema = TABLES["meter_readings"].arrow_schema()
    arrays = []
    for f in schema:
        v = cols.get(f.name, [None] * n)
        arrays.append(pa.array(v, type=pa.int64()).cast(f.type) if pa.types.is_timestamp(f.type)
                      else pa.array(v, type=f.type))
    return pl.from_arrow(pa.Table.from_arrays(arrays, schema=schema))


MODEL = MeterModel(SimpleNamespace(config=CONFIG, rng=np.random.default_rng(0)))


def compute(case):
    target = target_of(case)
    wk = WINDOW_FOR[target]
    grid = np.asarray(case["grid"], dtype=np.int64)
    tr = SimpleNamespace(target=target, accounts=("a",),
                         reset_at=int(case["resets"]), grid=grid, cap=None, n_paths=200)
    mq = MODEL.meter_quantiles(frame(case), int(case["now"]), tr, wk)
    lv = np.asarray(LEVELS)
    if mq.levels is None:
        q = np.repeat(mq.q[:, 0][None, :], len(lv), axis=0)
    else:
        q = np.stack([np.interp(lv, mq.levels, mq.q[j]) for j in range(mq.q.shape[0])], axis=1)
    out = {"quantiles": arr(q), "used": num(mq.used), "step_ms": int(mq.step),
           "horizon_steps": int(mq.horizon), "context": arr(mq.ctx_v), "flat": mq.levels is None}
    if mq.levels is not None:
        out.update(levels_ext=arr(mq.levels), raw_levels=arr(mq.raw_levels), raw=arr(mq.raw))
    return out


def in_cycle(case):
    """Whether a reading of the case's window exists (the port refuses a forecast without one)."""
    r = case["readings"]
    half = case["window_ms"] / 2
    return any(r["active"][i] and r["percent"][i] is not None and r["resets"][i] is not None
               and abs(r["resets"][i] - case["resets"]) < half
               and r["at"][i] <= case["now"] for i in range(len(r["at"])))


def cut(case, ident, keep, edit=None):
    """The case with only the readings `keep(i, at)` says, and `edit(readings)` on them."""
    c = copy.deepcopy(case)
    c["case"] = ident
    r = case["readings"]
    idx = [i for i in range(len(r["at"])) if r["at"][i] >= case["history_start"] and keep(i, r["at"][i])]
    c["readings"] = {k: [v[i] for i in idx] for k, v in r.items()}
    if edit:
        edit(c)
    for key in ("quantiles", "used", "step_ms", "horizon_steps", "context", "flat", "levels_ext",
                "raw_levels", "raw"):
        c.pop(key, None)
    assert in_cycle(c), ident
    return c


def main(src, dst):
    fixture = json.loads(Path(src).read_text())
    by = {c["case"]: c for c in fixture["cases"]}
    worst = 0.0
    # The cases that are there come out as they are; the weekly ones gain their raw outputs.
    for case in fixture["cases"]:
        got = compute(case)
        for j in range(len(LEVELS)):
            d = np.abs(np.asarray(got["quantiles"][j], float) - np.asarray(case["quantiles"][j], float)).max()
            worst = max(worst, float(d))
        ctx = [(-1 if v is None else v) for v in got["context"]]
        was = [(-1 if v is None else v) for v in case["context"]]
        assert np.abs(np.asarray(ctx) - np.asarray(was)).max() < 1e-5, case["case"]
        assert got["flat"] == case["flat"], case["case"]
        if case.get("raw") is None and not got["flat"]:
            # The whole answer comes from this run, so that its raw outputs and its quantiles
            # are one computation (the last bits differ between machines and torch builds).
            case.update(got)
    print(f"recomputed {len(fixture['cases'])} cases: worst difference {worst:.2e} points", file=sys.stderr)
    assert worst < 2e-3, worst

    new = []

    def add(base, ident, keep, edit=None):
        c = cut(by[base], ident, keep, edit)
        c.update(compute(c))
        new.append(c)

    now = lambda b: by[b]["now"]  # noqa: E731
    # A limit that began minutes ago.
    add("c00", "new-limit-hours", lambda i, at: at >= now("c00") - 30 * MIN)
    add("c01", "new-limit-days", lambda i, at: at >= now("c01") - 3 * HOUR)
    # A gap of whole patches (32 steps: 160 min of hours, 8 h of days), after the 2 h a reading is held.
    add("c02", "gap-hours", lambda i, at: not (now("c02") - 10 * HOUR < at < now("c02") - 2 * HOUR))
    add("c03", "gap-days", lambda i, at: not (now("c03") - 60 * HOUR < at < now("c03") - 12 * HOUR))
    # The last reading is older than it is held for.
    add("c12", "stale-hours", lambda i, at: at <= now("c12") - 130 * MIN)
    add("c07", "stale-days", lambda i, at: at <= now("c07") - 3 * HOUR)

    # Exactly 2 h old (held), and 1 ms older (a gap). The last reading before then is moved to it.
    def moved(base, by_ms):
        def edit(c):
            r = c["readings"]
            r["at"][-1] = now(base) - 120 * MIN - by_ms
            r["known"][-1] = r["at"][-1]
        return edit

    for base, ident, by_ms in (("c12", "edge-hours-held", 0), ("c12", "edge-hours-gap", 1),
                               ("c11", "edge-days-held", 0), ("c11", "edge-days-gap", 1)):
        add(base, ident, lambda i, at, b=base: at <= now(b) - 120 * MIN - 1_000, moved(base, by_ms))

    # No percent on some readings, no reset on others (idle, whatever the state says), the last one
    # among them.
    def unsaid(c):
        r = c["readings"]
        n = len(r["at"])
        for i in range(n):
            if i % 5 == 2 or i == n - 1:
                r["percent"][i] = None
            elif i % 7 == 3 or i == n - 2:
                r["resets"][i] = None

    add("c08", "unsaid-hours", lambda i, at: True, unsaid)
    add("c09", "unsaid-days", lambda i, at: True, unsaid)

    fixture["cases"].extend(new)
    fixture["notes"]["raw"] = ("[step][raw level]: the network's quantiles of that burn, each step's sorted; "
                               "for every case that is not flat")
    fixture["notes"]["added"] = ("cases whose id has a dash were made by extend_fixture.py from the readings of "
                                 "the cases before them, cut as that file says; the weekly raw outputs too")
    for c in new:
        print(c["case"], "flat" if c["flat"] else f"horizon {c['horizon_steps']}", "used", c["used"],
              file=sys.stderr)
    Path(dst).write_text(json.dumps(fixture, separators=(",", ":")) + "\n")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
