#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Whether the core's ports of Pacer 0.9's curve fits say what 0.9 said: for the owner, on
his own history, and never in CI, as both inputs are private.

It joins what `pacer forecast-replay --at-cuts` says at 0.9's cuts with the record 0.9 kept
of what each fit said then (`ZENGINEEVALOUTCOME`, the `rl-` surfaces, the cuts of grading
v3), by limit, account, window and cut, and prints aggregates only: for each kind of limit
and each fit, how many moments both answered at, the median gap between the two, and each
one's mean miss at the reset. The pass bar (`core/docs/forecast-roster.md`): a median gap
of at most half a point, and a mean miss within 5% of 0.9's.

0.9's mean miss is given twice: against where 0.9 saw the window end, as its record has it,
and against where the core saw it end, as the core's is. Where the two disagree, only the
second says whether the port is faithful: the first is also how differently the two read the
same window.

    PACER_DATA_DIR=<copy of the core's store> pacer forecast-replay \\
        --at-cuts 0.1,0.175,0.25,0.325,0.4,0.475,0.55,0.625,0.7,0.775,0.85,0.925 > cuts.tsv
    uv run core/tools/parity/forecast-0.9.py --replay cuts.tsv --db <copy of pacer.sqlite>

Open only a copy of 0.9's database: it is opened to read, but SQLite may still write its
-shm beside it. Nothing it prints names an account, a window or an amount.
"""

import argparse
import datetime
import re
import sqlite3
import statistics
import sys
from collections import defaultdict

FITS = [
    "linear-recent",
    "recent-rate",
    "recency-weighted",
    "saturating",
    "diurnal-rate",
    "damped-acceleration",
    "kalman-trend",
]
# 0.9's grading v3 (`EngineSelfEval.rlGrading`).
CUTS = [0.1, 0.175, 0.25, 0.325, 0.4, 0.475, 0.55, 0.625, 0.7, 0.775, 0.85, 0.925]
UUID = re.compile(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")
GAP_BAR = 0.5
MISS_BAR = 0.05


def surface_of(kind):
    """The core's kind, as "five_hour (5 h)" or "weekly_scoped of Fable (7 d)", as 0.9's
    surface begins."""
    name = kind.rsplit(" (", 1)[0]
    if " of " in name:
        window, model = name.split(" of ", 1)
        return f"rl-{window}|{model}|"
    return f"rl-{name}"


def period_of(resets_ms):
    """0.9's period key: the reset, to the nearest minute (`EngineSelfEval.periodKeyRL`)."""
    minute = round(resets_ms / 60_000) * 60
    at = datetime.datetime.fromtimestamp(minute, datetime.timezone.utc)
    return at.strftime("%Y-%m-%dT%H:%M:%SZ")


def read_replay(path):
    """(surface, uuid, period, cut) -> {fit: value or None}, and the truth."""
    said = {}
    with open(path, encoding="utf-8") as lines:
        header = next(lines).rstrip("\n").split("\t")
        at = {name: place for place, name in enumerate(header)}
        for line in lines:
            row = line.rstrip("\n").split("\t")
            account = UUID.search(row[at["account"]])
            if not account:
                continue
            cut = min(CUTS, key=lambda it: abs(it - float(row[at["cut"]])))
            if abs(cut - float(row[at["cut"]])) > 1e-6:
                continue
            key = (
                surface_of(row[at["kind"]]),
                account.group(0).lower(),
                period_of(int(row[at["resets"]])),
                cut,
            )
            values = {fit: None if row[at[fit]] == "-" else float(row[at[fit]]) for fit in FITS}
            said[key] = (values, float(row[at["truth"]]), row[at["scored"]] == "true")
    return said


def read_record(path):
    """(surface, uuid, period, cut) -> {fit: (predicted, truth)}, of 0.9's record."""
    db = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
    record = defaultdict(dict)
    marks = ",".join("?" * len(FITS))
    query = (
        "select ZSURFACE, ZMETHOD, ZBUCKET, ZPERIODKEY, ZPREDICTED, ZTRUTH "
        f"from ZENGINEEVALOUTCOME where ZSURFACE like 'rl-%' and ZMETHOD in ({marks}) "
        "and ZBUCKET like 'cut=%|v3'"
    )
    for surface, method, bucket, period, predicted, truth in db.execute(query, FITS):
        if "#" not in surface or predicted is None or truth is None:
            continue
        prefix, account = surface.rsplit("#", 1)
        cut = float(bucket.split("=", 1)[1].split("|", 1)[0])
        record[(prefix, account.lower(), period, cut)][method] = (predicted, truth)
    db.close()
    return record


def main():
    ask = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ask.add_argument("--replay", required=True, help="what `pacer forecast-replay --at-cuts` said")
    ask.add_argument("--db", required=True, help="a copy of 0.9's pacer.sqlite")
    ask.add_argument("--all", action="store_true", help="also moments the replay does not score")
    asked = ask.parse_args()
    said = read_replay(asked.replay)
    record = read_record(asked.db)
    # By kind and fit: the gaps, each one's misses, and the moments only one answered at.
    gaps = defaultdict(list)
    ours = defaultdict(list)
    theirs = defaultdict(list)
    theirs_here = defaultdict(list)
    truths_apart = defaultdict(int)
    only_ours = defaultdict(int)
    only_theirs = defaultdict(int)
    for key, (values, truth, scored) in said.items():
        if not (scored or asked.all) or key not in record:
            continue
        kind = key[0].split("|")[0] + ("|model" if "|" in key[0] else "")
        kind = kind.removeprefix("rl-")
        for fit in FITS:
            mine, old = values[fit], record[key].get(fit)
            if mine is None and old is None:
                continue
            if old is None:
                only_ours[(kind, fit)] += 1
                continue
            if mine is None:
                only_theirs[(kind, fit)] += 1
                continue
            gaps[(kind, fit)].append(abs(mine - old[0]))
            ours[(kind, fit)].append(abs(mine - truth))
            theirs[(kind, fit)].append(abs(old[0] - old[1]))
            theirs_here[(kind, fit)].append(abs(old[0] - truth))
            truths_apart[(kind, fit)] += abs(old[1] - truth) > 0.5
    windows = {key[:3] for key in said if key in record}
    print(f"joined: {sum(1 for key in said if key in record)} moments in {len(windows)} windows")
    print(
        f"{'kind':<22} {'fit':<20} {'both':>5} {'here':>4} {'0.9':>4} {'gap: median':>11} "
        f"{'p90':>5} {'mean':>5} {'miss':>6} {'0.9':>6} {'bar':>3} {'0.9 here':>8} {'bar':>3} "
        f"{'truths apart':>12}"
    )
    passed = failed = passed_here = 0
    for kind in sorted({key[0] for key in list(gaps) + list(only_ours) + list(only_theirs)}):
        for fit in FITS:
            key = (kind, fit)
            both = len(gaps[key])
            if both == 0:
                print(f"{kind:<22} {fit:<20} {0:>5} {only_ours[key]:>4} {only_theirs[key]:>4}")
                continue
            median = statistics.median(gaps[key])
            p90 = statistics.quantiles(gaps[key], n=10)[-1] if both > 1 else gaps[key][0]
            mine, old = statistics.fmean(ours[key]), statistics.fmean(theirs[key])
            here = statistics.fmean(theirs_here[key])
            ok = median <= GAP_BAR and abs(mine - old) <= MISS_BAR * old
            ok_here = median <= GAP_BAR and abs(mine - here) <= MISS_BAR * here
            passed, failed, passed_here = passed + ok, failed + (not ok), passed_here + ok_here
            mark = lambda it: "ok" if it else "no"
            print(
                f"{kind:<22} {fit:<20} {both:>5} {only_ours[key]:>4} {only_theirs[key]:>4} "
                f"{median:>11.2f} {p90:>5.2f} {statistics.fmean(gaps[key]):>5.2f} {mine:>6.2f} "
                f"{old:>6.2f} {mark(ok):>3} {here:>8.2f} {mark(ok_here):>3} "
                f"{truths_apart[key] / both:>11.0%}"
            )
    print(f"against 0.9's record: {passed} pass, {failed} do not; against the same ends: "
          f"{passed_here} pass, {passed + failed - passed_here} do not")
    return 0


if __name__ == "__main__":
    sys.exit(main())
