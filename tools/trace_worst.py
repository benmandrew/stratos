#!/usr/bin/env python3
"""Lists the slowest frames in a Chrome trace from the client's `trace`
feature, after the frame bench's marker, with the longest spans on any
thread that overlap each.

Usage: tools/trace_worst.py TRACE.json [FRAMES] [SPANS]
"""

import json
import sys
from collections import defaultdict


def load(path):
    with open(path) as f:
        for line in f:
            line = line.strip().rstrip(",")
            if line.startswith("{"):
                try:
                    yield json.loads(line)
                except json.JSONDecodeError:
                    pass


def label(e):
    name = e.get("name", "")
    arg = e.get("args", {}).get("name")
    return f"{name}: {arg}" if arg and name != "thread_name" else name


def main():
    path = sys.argv[1]
    nframes = int(sys.argv[2]) if len(sys.argv) > 2 else 5
    nspans = int(sys.argv[3]) if len(sys.argv) > 3 else 12
    start = None
    names = {}
    spans = []  # (t0, t1, tid, label)
    stacks = defaultdict(list)
    for e in load(path):
        ph = e.get("ph")
        if ph == "M" and e.get("name") == "thread_name":
            names[e["tid"]] = e["args"]["name"]
        if start is None and ph not in ("B", "E", "X") and "frame_bench.rs" in e.get("name", ""):
            start = e["ts"]
        if ph == "X":
            spans.append((e["ts"], e["ts"] + e.get("dur", 0), e.get("tid"), label(e)))
        elif ph == "B":
            stacks[e.get("tid")].append((label(e), e["ts"]))
        elif ph == "E" and stacks[e.get("tid")]:
            name, t0 = stacks[e.get("tid")].pop()
            spans.append((t0, e["ts"], e.get("tid"), name))
    spans = [s for s in spans if s[0] >= start]
    frames = sorted((s for s in spans if s[3].strip(": ") == "update"), key=lambda s: s[0])
    gaps = [(b[0] - a[0], a[0], b[0]) for a, b in zip(frames, frames[1:])]
    gaps.sort(reverse=True)
    print(f"{len(frames)} frames; mean {sum(g[0] for g in gaps) / max(len(gaps), 1) / 1e3:.2f} ms")
    for dur, t0, t1 in gaps[:nframes]:
        print(f"\n== frame of {dur / 1e3:.1f} ms at +{(t0 - start) / 1e3:.0f} ms")
        inside = [s for s in spans if s[0] < t1 and s[1] > t0 and s[1] - s[0] > 300]
        inside.sort(key=lambda s: -(min(s[1], t1) - max(s[0], t0)))
        for a, b, tid, name in inside[:nspans]:
            print(f"  {(b - a) / 1e3:7.2f} ms  {names.get(tid, tid)}  {name[:110]}")


main()
