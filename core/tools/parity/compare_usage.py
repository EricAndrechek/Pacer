#!/usr/bin/env python3
"""Compares what `pacer usage` answers with the rollups the Mac app keeps.

    compare_usage.py --pacer target/release/pacer --swift swift.sqlite

Both must have read the same frozen folder (README.md). Run it with the
CLAUDE_CONFIG_DIR of that folder and a PACER_DATA_DIR of its own.

Compared are every kind of token and the cost, for each day and model.

Not projects: a fresh import by the app has not looked at any folder yet, so
its worktrees and moved clones are still projects of their own. How the two
group a history is compared on the facts of a store in use (#688).
"""

import argparse
import json
import sqlite3
import subprocess
import sys

TOKENS = ["input", "output", "cache_read", "cache_write_5m", "cache_write_1h"]
COLUMNS = ["ZINPUTTOKENS", "ZOUTPUTTOKENS", "ZCACHEREADTOKENS",
           "ZCACHECREATION5MTOKENS", "ZCACHECREATION1HTOKENS"]


def core(pacer, by):
    answer = subprocess.run([pacer, "usage", "all", "--by", by, "--json"],
                            check=True, capture_output=True, text=True).stdout
    keys = by.split(",")
    rows = {}
    for row in json.loads(answer)["rows"]:
        tokens = tuple(row[f"{kind}_tokens"] or 0 for kind in TOKENS)
        rows[tuple(row[key] for key in keys)] = (tokens, row["cost_usd"] or 0.0)
    return rows


def swift(database, table, keys):
    select = ",".join(keys + [f"sum({c})" for c in COLUMNS] + ["sum(ZTOTALCOSTUSD)"])
    query = f"select {select} from {table} group by {','.join(keys)}"
    db = sqlite3.connect(f"file:{database}?mode=ro", uri=True)
    rows = {}
    for row in db.execute(query):
        key, tokens, cost = row[:len(keys)], row[len(keys):-1], row[-1]
        rows[tuple(key)] = (tuple(int(t or 0) for t in tokens), cost or 0.0)
    return rows


def days_and_models(args):
    ours, theirs = core(args.pacer, "day,model"), swift(args.swift, "ZDAILYAGGREGATE", ["ZDATE", "ZMODEL"])
    nothing = ((0,) * len(TOKENS), 0.0)
    tokens_off, cost_off, worst = [], [], 0.0
    for key in sorted(set(ours) | set(theirs)):
        mine, other = ours.get(key, nothing), theirs.get(key, nothing)
        if mine[0] != other[0]:
            tokens_off.append((key, mine[0], other[0]))
        gap = abs(mine[1] - other[1])
        worst = max(worst, gap)
        if gap > args.cents / 100:
            cost_off.append((key, mine[1], other[1]))
    print(f"days and models: {len(ours)} here, {len(theirs)} in the app; "
          f"tokens differ in {len(tokens_off)}, cost by more than {args.cents} cents in {len(cost_off)}; "
          f"largest difference ${worst:.6f}")
    for key, mine, other in tokens_off[:20]:
        print(f"  {' '.join(key)}: tokens {mine} here, {other} in the app")
    for key, mine, other in cost_off[:20]:
        print(f"  {' '.join(key)}: ${mine:.4f} here, ${other:.4f} in the app")
    total, their_total = (sum(cost for _, cost in rows.values()) for rows in (ours, theirs))
    print(f"total: ${total:.6f} here, ${their_total:.6f} in the app")
    return not tokens_off and not cost_off


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--pacer", required=True)
    parser.add_argument("--swift", required=True)
    parser.add_argument("--cents", type=float, default=0.01, help="a cost may differ by this much")
    args = parser.parse_args()
    sys.exit(0 if days_and_models(args) else 1)


if __name__ == "__main__":
    main()
