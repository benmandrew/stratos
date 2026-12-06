#!/usr/bin/env python3
"""Summarises a `samply record --save-only --unstable-presymbolicate`
profile: per thread, the functions with the most self time and the most
total (inclusive) time.

Usage: tools/samply_summary.py PROFILE.json.gz [TOP] [THREAD-SUBSTRING]
"""

import bisect
import gzip
import json
import sys
from collections import Counter


def load(path):
    opener = gzip.open if path.endswith(".gz") else open
    with opener(path, "rt") as f:
        return json.load(f)


def symbolicator(path, profile):
    side = path.removesuffix(".gz") + ".syms.json"
    try:
        syms = json.load(open(side))
    except FileNotFoundError:
        return lambda lib, addr: None
    strings = syms["string_table"]
    tables = {}
    for d in syms["data"]:
        rows = sorted((s["rva"], s["size"], s["symbol"]) for s in d["symbol_table"])
        tables[d["code_id"].upper()] = ([r[0] for r in rows], rows)
    libs = profile["libs"]

    def lookup(lib, addr):
        if lib is None or lib >= len(libs):
            return None
        info = libs[lib]
        t = tables.get((info.get("codeId") or "").upper())
        if t is None:
            return None
        starts, rows = t
        i = bisect.bisect_right(starts, addr) - 1
        if i < 0:
            return None
        rva, size, sym = rows[i]
        return strings[sym] if addr < rva + max(size, 1) else None

    return lookup


def short(name):
    # Trim generic arguments and hashes, which make Rust names unreadable.
    out, depth = [], 0
    for ch in name:
        if ch == "<":
            depth += 1
            if depth == 1:
                out.append("<…>")
            continue
        if ch == ">":
            depth -= 1
            continue
        if depth == 0:
            out.append(ch)
    s = "".join(out)
    if "::h" in s:
        s = s[: s.rindex("::h")]
    return s[:140]


def main():
    """Prints each thread's hot functions, weighted by CPU time."""
    path = sys.argv[1]
    top = int(sys.argv[2]) if len(sys.argv) > 2 else 30
    want = sys.argv[3] if len(sys.argv) > 3 else None
    p = load(path)
    lookup = symbolicator(path, p)
    shared = p.get("shared", {})
    for th in p["threads"]:
        name = th.get("name", "?")
        if want and want not in name:
            continue
        strings = th.get("stringArray") or shared.get("stringArray") or []
        ft, fn, rt = th["frameTable"], th["funcTable"], th.get("resourceTable", {})
        st, samples = th["stackTable"], th["samples"]
        # Weight each sample by the CPU time since the last, so waiting
        # threads count for nothing.
        weights = samples.get("threadCPUDelta") or [1] * len(samples["stack"])
        weights = [w or 0 for w in weights]
        n = sum(weights)
        if n <= 0 or len(samples["stack"]) < 50:
            continue

        def frame_name(fr):
            func = ft["func"][fr]
            res = fn["resource"][func]
            lib = rt["lib"][res] if res is not None and res >= 0 and "lib" in rt else None
            addr = ft["address"][fr]
            s = lookup(lib, addr) if addr is not None and addr >= 0 else None
            return short(s or strings[fn["name"][func]])

        names = [frame_name(i) for i in range(len(ft["func"]))]
        self_c, total_c = Counter(), Counter()
        for s, w in zip(samples["stack"], weights):
            if s is None or w == 0:
                continue
            self_c[names[st["frame"][s]]] += w
            seen = set()
            while s is not None:
                f = names[st["frame"][s]]
                if f not in seen:
                    total_c[f] += w
                    seen.add(f)
                s = st["prefix"][s]
        print(f"\n== {name}: {n / 1e3:.0f} ms of CPU")
        print("  self:")
        for f, c in self_c.most_common(top):
            print(f"  {100 * c / n:5.1f}%  {f}")
        print("  total:")
        for f, c in total_c.most_common(top):
            print(f"  {100 * c / n:5.1f}%  {f}")


main()
