#!/usr/bin/env python3
"""Memory and CPU of one program on macOS, with its children and the WebKit processes started
for it, from proc_pid_rusage. A web view's WebKit processes are launchd's children, and their
responsible process is the ssh session's, not the program's: they are counted as the program's
when they started after it and MACSTATS_WEBKIT=1 says the program has a web view: the
system's own apps start WebKit processes now and then too (one did during a Slint run).

  macstats.py mem PID           phys_footprint (what Activity Monitor calls Memory) and RSS
  macstats.py cpu PID SECONDS   CPU over that stretch, as a percent of one core
  macstats.py tree PID          the processes counted

macOS has no PSS: phys_footprint is the nearest, the memory the process is charged for.
"""
import ctypes
import json
import os
import subprocess
import sys
import time

libc = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
u64 = ctypes.c_uint64


class RusageInfoV2(ctypes.Structure):
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [
        (name, u64)
        for name in (
            "user_time", "system_time", "pkg_idle_wkups", "interrupt_wkups", "pageins",
            "wired_size", "resident_size", "phys_footprint", "proc_start_abstime",
            "proc_exit_abstime", "child_user_time", "child_system_time", "child_pkg_idle_wkups",
            "child_interrupt_wkups", "child_pageins", "child_elapsed_abstime",
            "diskio_bytesread", "diskio_byteswritten",
        )
    ]


class Timebase(ctypes.Structure):
    _fields_ = [("numer", ctypes.c_uint32), ("denom", ctypes.c_uint32)]


timebase = Timebase()
libc.mach_timebase_info(ctypes.byref(timebase))
def usage(pid):
    info = RusageInfoV2()
    if libc.proc_pid_rusage(pid, 2, ctypes.byref(info)) != 0:
        return None
    return info


def names():
    out = subprocess.run(["ps", "-axo", "pid=,ppid=,comm="], capture_output=True, text=True).stdout
    table = {}
    for line in out.splitlines():
        pid, ppid, comm = line.strip().split(None, 2)
        table[int(pid)] = (int(ppid), comm.rsplit("/", 1)[-1])
    return table


def tree(root):
    """The program, its children, and the WebKit processes that started after it."""
    table = names()
    found = {root}
    began = usage(root).proc_start_abstime if usage(root) else 0
    web_view = os.environ.get("MACSTATS_WEBKIT") == "1"
    for pid, (_, name) in table.items():
        info = usage(pid) if web_view and name.startswith("com.apple.WebKit.") else None
        if info and info.proc_start_abstime >= began:
            found.add(pid)
    grew = True
    while grew:
        grew = False
        for pid, (ppid, _) in table.items():
            if pid not in found and ppid in found:
                found.add(pid)
                grew = True
    return [(pid, table.get(pid, (0, "?"))[1]) for pid in sorted(found) if pid in table]


def mib(n):
    return round(n / 1048576, 1)


def mem(root):
    each = []
    for pid, name in tree(root):
        info = usage(pid)
        if info:
            each.append({"pid": pid, "name": name, "footprint_mib": mib(info.phys_footprint), "rss_mib": mib(info.resident_size)})
    return {
        "processes": len(each),
        "footprint_mib": round(sum(e["footprint_mib"] for e in each), 1),
        "rss_mib": round(sum(e["rss_mib"] for e in each), 1),
        "each": each,
    }


def cpu_ns(pids):
    total = 0
    for pid in pids:
        info = usage(pid)
        if info:
            total += (info.user_time + info.system_time) * timebase.numer // timebase.denom
    return total


def cpu(root, seconds):
    pids = [pid for pid, _ in tree(root)]
    began, first = time.monotonic(), cpu_ns(pids)
    time.sleep(seconds)
    # Processes that came in the meantime are counted from the second reading only.
    elapsed, last = time.monotonic() - began, cpu_ns(pids)
    return {"seconds": round(elapsed, 1), "cpu_percent": round((last - first) / 1e9 / elapsed * 100, 2), "processes": len(pids)}


def main():
    what, root = sys.argv[1], int(sys.argv[2])
    if what == "mem":
        print(json.dumps(mem(root)))
    elif what == "cpu":
        print(json.dumps(cpu(root, float(sys.argv[3]))))
    elif what == "tree":
        print(json.dumps(tree(root)))


main()
