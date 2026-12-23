#!/usr/bin/env python3
"""Memory and CPU of a process and everything it started, from /proc.

    procstats.py mem PID          # one JSON line: processes, RSS and PSS summed, in MiB
    procstats.py cpu PID SECONDS  # one JSON line: the tree's CPU over SECONDS, in % of one core
    procstats.py libs PID         # the shared libraries the tree has mapped

A web view runs separate processes (WebKit's web and network processes), so every number is of
the whole tree: the process and its descendants, found by their parent ids each time.
"""

import json
import os
import sys
import time

TICK = os.sysconf("SC_CLK_TCK")


def parents():
    found = {}
    for name in os.listdir("/proc"):
        if not name.isdigit():
            continue
        try:
            with open(f"/proc/{name}/stat") as file:
                fields = file.read().rsplit(")", 1)[1].split()
        except OSError:
            continue
        found[int(name)] = int(fields[1])
    return found


def tree(root):
    by_parent = {}
    for pid, parent in parents().items():
        by_parent.setdefault(parent, []).append(pid)
    out, todo = [], [root]
    while todo:
        pid = todo.pop()
        out.append(pid)
        todo.extend(by_parent.get(pid, []))
    return out


def name(pid):
    try:
        with open(f"/proc/{pid}/comm") as file:
            return file.read().strip()
    except OSError:
        return "?"


def rollup(pid):
    values = {}
    try:
        with open(f"/proc/{pid}/smaps_rollup") as file:
            for line in file:
                parts = line.split()
                if len(parts) >= 2 and parts[0].endswith(":") and parts[1].isdigit():
                    values[parts[0][:-1]] = int(parts[1])
    except OSError:
        pass
    return values


def mem(root):
    rss = pss = 0
    each = []
    for pid in tree(root):
        values = rollup(pid)
        rss += values.get("Rss", 0)
        pss += values.get("Pss", 0)
        each.append({"pid": pid, "name": name(pid), "pss_mib": round(values.get("Pss", 0) / 1024, 1)})
    return {"processes": len(each), "rss_mib": round(rss / 1024, 1), "pss_mib": round(pss / 1024, 1), "each": each}


def ticks(pid):
    try:
        with open(f"/proc/{pid}/stat") as file:
            fields = file.read().rsplit(")", 1)[1].split()
        # utime, stime, and what waited-for children used
        return int(fields[11]) + int(fields[12]) + int(fields[13]) + int(fields[14])
    except OSError:
        return 0


def cpu(root, seconds):
    began = {pid: ticks(pid) for pid in tree(root)}
    start = time.monotonic()
    time.sleep(seconds)
    wall = time.monotonic() - start
    ended = {pid: ticks(pid) for pid in tree(root)}
    used = sum(ended[pid] - began.get(pid, 0) for pid in ended)
    return {"seconds": round(wall, 1), "cpu_percent": round(100 * used / TICK / wall, 2), "processes": len(ended)}


def libs(root):
    found = set()
    for pid in tree(root):
        try:
            with open(f"/proc/{pid}/maps") as file:
                for line in file:
                    path = line.split(maxsplit=5)[-1].strip()
                    if ".so" in path:
                        found.add(os.path.basename(path))
        except OSError:
            pass
    return sorted(found)


def main():
    what, pid = sys.argv[1], int(sys.argv[2])
    if what == "mem":
        print(json.dumps(mem(pid)))
    elif what == "cpu":
        print(json.dumps(cpu(pid, float(sys.argv[3]))))
    elif what == "libs":
        print("\n".join(libs(pid)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
