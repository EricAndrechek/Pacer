#!/usr/bin/env python3
"""Export a Swift-written Pacer store (TokenSample) to the parity format.

    python3 -I export_swift.py <store.sqlite> <out.tsv> [<raw folder>]

The raw folder (a frozen Claude config folder holding projects/) is only
hashed, by relative path and size, so the export says which input it came
from without containing a path. The format is in README.md. Output holds
session ids and message ids: keep it in the private folder, never the repo.
"""
import hashlib
import os
import sqlite3
import sys
from collections import defaultdict
from datetime import datetime, timezone

# Seconds between 1970-01-01 and Core Data's reference date, 2001-01-01.
CORE_DATA_EPOCH = 978307200

FIELDS = ("input", "output", "cache_read", "cache_5m", "cache_1h", "thinking")


def raw_folder_hash(root):
    h = hashlib.sha256()
    entries = []
    for dirpath, _dirs, files in os.walk(root):
        for name in files:
            p = os.path.join(dirpath, name)
            entries.append((os.path.relpath(p, root), os.lstat(p).st_size))
    for rel, size in sorted(entries):
        h.update(f"{rel}\0{size}\n".encode())
    return h.hexdigest()[:16], len(entries)


def ms_of(core_data_seconds):
    # Round, not truncate: the store keeps a double and ms must match the JSONL's.
    return round((core_data_seconds + CORE_DATA_EPOCH) * 1000)


def export(store, out, raw=None):
    db = sqlite3.connect(f"file:{store}?mode=ro", uri=True)
    rows = []
    # The Swift store keeps no stop_reason, so the finished marker is "-".
    q = ("SELECT ZDEDUPKEY, ZSAMPLEDAT, ZMODEL, ZINPUTTOKENS, ZOUTPUTTOKENS, "
         "ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, ZCACHECREATION1HTOKENS, "
         "ZTHINKINGTOKENS, ZSESSIONID FROM ZTOKENSAMPLE")
    for key, at, model, i, o, cr, c5, c1, th, sid in db.execute(q):
        ms = ms_of(at)
        if not key:
            key = f"nokey:{sid or ''}:{ms}"
        rows.append((key, ms, model or "", i, o, cr, c5, c1,
                     "-" if th is None else th, "-", sid or ""))
    rows.sort(key=lambda r: tuple(str(x) for x in r))
    daily = defaultdict(lambda: [0] * 7)
    for key, ms, model, i, o, cr, c5, c1, th, _f, _s in rows:
        day = datetime.fromtimestamp(ms / 1000, timezone.utc).strftime("%Y-%m-%d")
        d = daily[(day, model)]
        d[0] += 1
        for n, v in enumerate((i, o, cr, c5, c1), 1):
            d[n] += v
        d[6] += 0 if th == "-" else th
    with open(out, "w") as f:
        f.write("#pacer-parity 1\n")
        if raw:
            h, n = raw_folder_hash(raw)
            f.write(f"#raw {h} files={n}\n")
        f.write("#cols R key ms model input output cache_read cache_5m cache_1h thinking finished session\n")
        f.write("#cols D day_utc model rows input output cache_read cache_5m cache_1h thinking\n")
        for r in rows:
            f.write("R\t" + "\t".join(str(x) for x in r) + "\n")
        for (day, model), d in sorted(daily.items()):
            f.write("D\t" + day + "\t" + model + "\t" + "\t".join(str(x) for x in d) + "\n")
    return len(rows)


if __name__ == "__main__":
    if len(sys.argv) not in (3, 4):
        sys.exit(__doc__)
    print("rows", export(*sys.argv[1:]))
