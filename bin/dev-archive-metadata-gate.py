#!/usr/bin/env python3
"""Differential gate for the raw archive's transcript metadata tables (#275).

    bin/dev-archive-metadata-gate.py <frozen claude dir> <archive.duckdb>
    make archive-metadata-gate CLAUDE=<frozen claude dir> ARCHIVE=<archive copy>

Reads every transcript under `<claude dir>/projects/` with Python's own JSON
parser, an implementation that shares no code with either ingest path
(`TranscriptMetadataExtractor`, the line scanner's; `ArchiveImporter.metadataSQL`,
the bulk importer's), and compares it with the archive's tables, per UTC day:

  - turn_start: rows by `turn_origin`, and by `origin_kind`;
  - tool_call:  rows by tool `name`, and their `result_chars` summed.

Every (day, group) cell must agree within 0.5% (exactly, for a cell under 200).
The archive is read with the `duckdb` command line, read-only; close Pacer
first if it is the live file (DuckDB's lock), or better, pass a copy, e.g. the
one `make ingest-harness CLAUDE=<dir> ARCHIVE=<new path>` leaves in its run
folder after ingesting the same frozen tree. The tree must be the one the
archive was filled from: a live `~/.claude` that has moved on will differ.

The rules it applies are the ones the tables document: a user record is a
turn start unless its content holds a `tool_result` block; it needs a
timestamp and a canonical `uuid`; a line must hold `"type":"user"` (a user
record) or `"assistant"` and `"type":"tool_use"` (a tool use), as Claude Code
writes them; hidden paths are skipped; one row per identity, the earliest copy
kept (then the path), as both ingest paths keep it. Characters are Python's
`len`, Unicode scalars.
"""
import collections
import datetime
import json
import os
import re
import subprocess
import sys

UUID = re.compile(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}")
EPOCH = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)


def micros(stamp):
    if not isinstance(stamp, str):
        return None
    try:
        when = datetime.datetime.fromisoformat(stamp.replace("Z", "+00:00"))
    except ValueError:
        return None
    if when.tzinfo is None:
        return None
    return (when - EPOCH) // datetime.timedelta(microseconds=1)


def text(value):
    return value if isinstance(value, str) else None


def text_chars(content):
    if isinstance(content, str):
        return len(content)
    if isinstance(content, list):
        return sum(len(b["text"]) for b in content
                   if isinstance(b, dict) and b.get("type") == "text" and isinstance(b.get("text"), str))
    return None


def transcripts(projects):
    for top, dirs, files in os.walk(projects):
        dirs[:] = sorted(d for d in dirs if not d.startswith("."))
        for name in sorted(files):
            if name.endswith(".jsonl") and not name.startswith("."):
                yield os.path.join(top, name)


def keep(table, key, ts, path, row):
    held = table.get(key)
    if held is None or (ts, path.encode()) < (held[0], held[1].encode()):
        table[key] = (ts, path, row)


def read(projects):
    starts, uses, results = {}, {}, {}
    for path in transcripts(projects):
        with open(path, "rb") as f:
            for raw in f:
                user = b'"type":"user"' in raw
                tool = b'"assistant"' in raw and b'"type":"tool_use"' in raw
                if not (user or tool):
                    continue
                try:
                    line = json.loads(raw)
                except ValueError:
                    continue
                if not isinstance(line, dict):
                    continue
                ts = micros(line.get("timestamp"))
                if ts is None:
                    continue
                message = line.get("message")
                content = message.get("content") if isinstance(message, dict) else None
                kind = line.get("type")
                if kind == "user" and user:
                    blocks = content if isinstance(content, list) else []
                    answers = [b for b in blocks if isinstance(b, dict) and b.get("type") == "tool_result"]
                    if answers:
                        for b in answers:
                            key = text(b.get("tool_use_id"))
                            if key is not None:
                                keep(results, key, ts, path, text_chars(b.get("content")))
                        continue
                    uuid = text(line.get("uuid"))
                    if uuid is None or not UUID.fullmatch(uuid):
                        continue
                    origin = line.get("origin")
                    keep(starts, uuid.lower(), ts, path, (
                        text(line.get("turnOrigin")),
                        text(origin.get("kind")) if isinstance(origin, dict) else None))
                elif kind == "assistant" and tool and isinstance(content, list):
                    for b in content:
                        if isinstance(b, dict) and b.get("type") == "tool_use":
                            key = text(b.get("id"))
                            if key is not None:
                                keep(uses, key, ts, path, text(b.get("name")))
    return starts, uses, results


def day(ts):
    return (EPOCH + datetime.timedelta(microseconds=ts)).strftime("%Y-%m-%d")


def expected(projects):
    starts, uses, results = read(projects)
    by_origin = collections.Counter()
    by_kind = collections.Counter()
    for ts, _, (origin, kind) in starts.values():
        by_origin[(day(ts), origin or "∅")] += 1
        by_kind[(day(ts), kind or "∅")] += 1
    calls = collections.Counter()
    chars = collections.Counter()
    for key, (ts, _, name) in uses.items():
        cell = (day(ts), name or "∅")
        calls[cell] += 1
        answer = results.get(key)
        chars[cell] += (answer[2] or 0) if answer else 0
    return {"turn_start by turn_origin": by_origin, "turn_start by origin_kind": by_kind,
            "tool_call rows by name": calls, "tool_call result_chars by name": chars}


def archived(archive):
    queries = {
        "turn_start by turn_origin":
            "SELECT strftime(ts, '%Y-%m-%d'), COALESCE(turn_origin, '∅'), COUNT(*) FROM turn_start GROUP BY ALL",
        "turn_start by origin_kind":
            "SELECT strftime(ts, '%Y-%m-%d'), COALESCE(origin_kind, '∅'), COUNT(*) FROM turn_start GROUP BY ALL",
        "tool_call rows by name":
            "SELECT strftime(ts, '%Y-%m-%d'), COALESCE(name, '∅'), COUNT(*) FROM tool_call GROUP BY ALL",
        "tool_call result_chars by name":
            "SELECT strftime(ts, '%Y-%m-%d'), COALESCE(name, '∅'), "
            "CAST(COALESCE(SUM(result_chars), 0) AS BIGINT) FROM tool_call GROUP BY ALL",
    }
    out = {}
    for name, sql in queries.items():
        rows = subprocess.run(["duckdb", "-no-agent", "-readonly", "-noheader", "-list", "-separator", "\t",
                               archive, "-c", sql], check=True, capture_output=True, text=True).stdout
        cells = collections.Counter()
        for row in rows.splitlines():
            d, group, value = row.split("\t")
            cells[(d, group)] = int(value)
        out[name] = cells
    return out


def main():
    if len(sys.argv) != 3:
        print(__doc__)
        return 64
    claude, archive = sys.argv[1], sys.argv[2]
    projects = os.path.join(claude, "projects")
    if not os.path.isdir(projects) or not os.path.isfile(archive):
        print("need <claude dir with projects/> <archive file>", file=sys.stderr)
        return 64
    want = expected(projects)
    have = archived(archive)
    failed = False
    for name, cells in want.items():
        got = have[name]
        bad = []
        for cell in sorted(set(cells) | set(got)):
            a, b = cells.get(cell, 0), got.get(cell, 0)
            if a != b and abs(a - b) > 0.005 * max(a, b):
                bad.append((cell, a, b))
        total_a, total_b = sum(cells.values()), sum(got.values())
        print(f"[gate] {name}: {len(set(cells) | set(got))} cells, jsonl {total_a}, archive {total_b}, "
              f"{len(bad)} beyond 0.5%")
        for cell, a, b in bad[:10]:
            print(f"[gate]   {cell[0]} {cell[1]}: jsonl {a} archive {b}")
        failed = failed or bool(bad)
    print("[gate] VERDICT:", "FAIL" if failed else "pass")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
