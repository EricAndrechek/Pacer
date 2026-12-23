#!/usr/bin/env python3
"""The table of RESULTS.md, from the results.txt that measure.sh (Linux) or measure-mac.sh
(macOS) wrote for each toolkit.

    summarize.py RUN NAME...     # RUN/NAME/results.txt for each NAME

Memory is PSS on Linux and phys_footprint on macOS, which has no PSS. A cold start is one with
nothing of the program in the file cache: cold.sh's on Linux (RUN/cold.txt, when there is one),
measure-mac.sh's own on macOS (`purge`), else the first start after the others.
"""

import json
import re
import statistics
import sys
from pathlib import Path


def memory(value: dict) -> float:
    return value.get("pss_mib", value.get("footprint_mib", 0.0))


def numbers(path: Path, name: str) -> dict:
    found = {"starts": [], "colds": []}
    cold_file = path.parent.parent / "cold.txt"
    if cold_file.exists():
        for line in cold_file.read_text().splitlines():
            if match := re.match(rf"cold {re.escape(name)} \d+: .*first-frame-ms=(\d+)", line):
                found["colds"].append(int(match[1]))
    for line in path.read_text().splitlines():
        if match := re.match(r"cold \d+: .*first-frame-ms=(\d+)", line):
            found["colds"].append(int(match[1]))
        if line.startswith("binary "):
            found["binary_mb"] = int(line.split()[1]) / 1e6
        if match := re.match(r"start (\d+): .*first-frame-ms=(\d+)", line):
            found["starts"].append((int(match[1]), int(match[2])))
        if "{" not in line:
            continue
        label, _, value = line.partition(": {")
        value = json.loads("{" + value)
        if label.startswith("idle 2 min"):
            found["idle2"] = memory(value)
            found["idle2_rss"] = value["rss_mib"]
            found["processes"] = value["processes"]
        elif label.startswith(("idle 10 min", "idle 4 min")):
            found["idle10"] = memory(value)
        elif label.startswith("idle cpu"):
            found["idle_cpu"] = value["cpu_percent"]
        elif label.startswith(("tray only cpu", "menu bar only cpu")):
            found["tray_cpu"] = value["cpu_percent"]
        elif label.startswith(("tray only", "menu bar only")):
            found["tray"] = memory(value)
        elif label.startswith("busy cpu"):
            found["busy_cpu"] = value["cpu_percent"]
        elif label.startswith("busy daemon"):
            found["daemon_cpu"] = value["cpu_percent"]
        elif label.startswith("busy mem") and memory(value) > 0:
            found["busy_mem"] = memory(value)
    # A start that says 0 ms read a realtime clock that was set back meanwhile, and is left out.
    colds = [ms for ms in found["colds"] if ms > 0]
    if colds:
        warm = [ms for _, ms in found["starts"] if ms > 0]
        found["first_cold"] = statistics.median(colds)
    else:
        warm = [ms for nth, ms in found["starts"] if nth > 1 and ms > 0]
        found["first_cold"] = next((ms for nth, ms in found["starts"] if nth == 1 and ms > 0), None)
    found["first_warm"] = statistics.median(warm) if warm else None
    return found


def main() -> int:
    run = Path(sys.argv[1])
    print("| Toolkit | Binary MB | First frame ms (warm / cold) | Memory idle 2 / 10 min MiB | "
          "Processes | Tray-only MiB | Idle CPU % | Busy CPU % |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for name in sys.argv[2:]:
        n = numbers(run / name / "results.txt", name)
        get = lambda key, form="{:.1f}": form.format(n[key]) if n.get(key) is not None else "–"
        print(f"| {name} | {get('binary_mb')} | {get('first_warm', '{:.0f}')} / {get('first_cold', '{:.0f}')} | "
              f"{get('idle2')} / {get('idle10')} | {get('processes', '{}')} | {get('tray')} | "
              f"{get('idle_cpu', '{:.2f}')} | {get('busy_cpu', '{:.2f}')} |")
    return 0


if __name__ == "__main__":
    sys.exit(main())
