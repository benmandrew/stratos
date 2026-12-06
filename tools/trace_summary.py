#!/usr/bin/env python3
"""Summarises a Chrome trace written by the client's `trace` feature.

Usage: tools/trace_summary.py TRACE.json [TOP]

Only the part after the frame bench's "measuring" marker counts. Prints,
per thread, the spans with the most total time (inclusive of children),
with their count and mean, and the number of frames measured.
"""

import json
import sys
from collections import defaultdict


def load(path):
    """Streams events: the trace holds one event per line."""
    with open(path) as f:
        for line in f:
            line = line.strip().rstrip(",")
            if line.startswith("{"):
                try:
                    yield json.loads(line)
                except json.JSONDecodeError:
                    pass


def label(e):
    """A span's name, with its system or node name when it has one."""
    name = e.get("name", "")
    arg = e.get("args", {}).get("name")
    return f"{name}: {arg}" if arg and name != "thread_name" else name


def main():
    path = sys.argv[1]
    top = int(sys.argv[2]) if len(sys.argv) > 2 else 25
    start = None
    names = {}
    for e in load(path):
        if e.get("ph") == "M" and e.get("name") == "thread_name":
            names[e["tid"]] = e["args"]["name"]
        if start is None and e.get("ph") not in ("B", "E", "X") and "frame_bench.rs" in e.get("name", ""):
            start = e["ts"]
    if start is None:
        sys.exit("no 'measuring' marker: was the trace taken with --frame-bench?")
    stacks = defaultdict(list)
    total = defaultdict(float)
    count = defaultdict(int)
    end = start
    for e in load(path):
        ph, ts = e.get("ph"), e.get("ts", 0)
        tid = e.get("tid")
        if ph == "X":
            if ts >= start:
                key = (tid, label(e))
                total[key] += e.get("dur", 0)
                count[key] += 1
                end = max(end, ts + e.get("dur", 0))
        elif ph == "B":
            stacks[tid].append((label(e), ts))
        elif ph == "E":
            if not stacks[tid]:
                continue
            name, t0 = stacks[tid].pop()
            if t0 >= start:
                key = (tid, name)
                total[key] += ts - t0
                count[key] += 1
                end = max(end, ts)
    span = (end - start) / 1e3
    frames = max((c for (_, n), c in count.items() if n.strip(": ") == "update"), default=0)
    print(f"window {span:.0f} ms, {frames} frames ({span / max(frames, 1):.2f} ms each)")
    # Systems wherever they ran, by wall time per frame.
    systems = defaultdict(float)
    for (_, name), us in total.items():
        if name.startswith(("system: ", "schedule: ")):
            systems[name] += us
    print("\n== systems and schedules, all threads")
    for name, us in sorted(systems.items(), key=lambda kv: -kv[1])[: top * 2]:
        print(f"{us / 1e3 / max(frames, 1):8.3f} ms/frame  {name[:150]}")
    by_thread = defaultdict(list)
    for (tid, name), us in total.items():
        by_thread[tid].append((us, name, count[(tid, name)]))
    for tid, rows in sorted(by_thread.items(), key=lambda kv: -sum(r[0] for r in kv[1])):
        rows.sort(reverse=True)
        print(f"\n== thread {names.get(tid, tid)}")
        for us, name, n in rows[:top]:
            per_frame = us / 1e3 / max(frames, 1)
            print(f"{per_frame:8.3f} ms/frame  {us / 1e3:9.1f} ms  {n:7d}x  {name}")


main()
