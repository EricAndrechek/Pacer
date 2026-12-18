#!/usr/bin/env python3
"""Compare two parity exports. Prints counts only; exit 0 when identical.

    python3 -I compare.py <a.tsv> <b.tsv>

Never prints a path, project, session id or message text: examples are the
first 12 hex digits of a hash of the request key, which cannot be reversed to
a message id by reading the report.
"""
import hashlib
import sys

R_COLS = ("ms", "model", "input", "output", "cache_read", "cache_5m",
          "cache_1h", "thinking", "finished", "session")
D_COLS = ("rows", "input", "output", "cache_read", "cache_5m", "cache_1h", "thinking")
EXAMPLES = 3


def load(path):
    reqs, daily, dup, raw = {}, {}, 0, None
    with open(path) as f:
        for line in f:
            line = line.rstrip("\n")
            if line.startswith("#raw "):
                raw = line.split()[1]
            if not line or line[0] == "#":
                continue
            p = line.split("\t")
            if p[0] == "R":
                if p[1] in reqs:
                    dup += 1
                reqs[p[1]] = p[2:]
            elif p[0] == "D":
                daily[(p[1], p[2])] = p[3:]
    return reqs, daily, dup, raw


def h(key):
    return hashlib.sha256(key.encode()).hexdigest()[:12]


def compare(a_path, b_path, out=sys.stdout):
    a, da, dupa, rawa = load(a_path)
    b, db, dupb, rawb = load(b_path)
    diffs = 0

    def say(kind, n, ex=()):
        nonlocal diffs
        if n:
            diffs += n
            out.write(f"{kind}: {n}" + (f" e.g. {' '.join(ex)}" if ex else "") + "\n")

    out.write(f"requests: A={len(a)} B={len(b)}\n")
    out.write(f"raw folder: A={rawa} B={rawb}\n")
    say("duplicate key in A", dupa)
    say("duplicate key in B", dupb)
    only_a = sorted(set(a) - set(b))
    only_b = sorted(set(b) - set(a))
    say("missing in B (only in A)", len(only_a), [h(k) for k in only_a[:EXAMPLES]])
    say("missing in A (only in B)", len(only_b), [h(k) for k in only_b[:EXAMPLES]])
    both = sorted(set(a) & set(b))
    for i, col in enumerate(R_COLS):
        bad = [k for k in both if a[k][i] != b[k][i]
               and not (col == "finished" and "-" in (a[k][i], b[k][i]))]
        say(f"field differs: {col}", len(bad), [h(k) for k in bad[:EXAMPLES]])
    # Daily totals, by (day, model): shown as a count of cells, never a name.
    cells = sorted(set(da) | set(db))
    say("daily cells missing in A", sum(1 for c in cells if c not in da))
    say("daily cells missing in B", sum(1 for c in cells if c not in db))
    for i, col in enumerate(D_COLS):
        say(f"daily field differs: {col}",
            sum(1 for c in cells if c in da and c in db and da[c][i] != db[c][i]))
    out.write("identical\n" if diffs == 0 else f"differences: {diffs}\n")
    return 0 if diffs == 0 else 1


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    sys.exit(compare(*sys.argv[1:]))
