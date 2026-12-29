#!/usr/bin/env python3
"""compare.py BASE NEW [--minutes M] [--seeds L] [--max-ratio R]

Runs two `balance` binaries on three pairings, checks that every match has
the same state hash and series, and prints the ratio of their CPU times.
All six runs go at once, one thread each, so both binaries see the same load.
On a machine with fast and slow cores, pin them to one thread of each fast
core, for example with `taskset -c 0,2,4,6,8,10,12,14`."""
import argparse, os, subprocess, sys, tempfile
ap = argparse.ArgumentParser()
ap.add_argument("base"); ap.add_argument("new")
ap.add_argument("--minutes", default="40"); ap.add_argument("--seeds", default="1")
ap.add_argument("--max-ratio", type=float)
a = ap.parse_args()
tmp = tempfile.mkdtemp(prefix="cmp"); tot = [0.0, 0.0]; ok = True
pairings, runs = ["bastion", "brood,lattice", "lattice,bastion"], {}
for f in pairings:
    ps = runs[f] = []
    for k, b in enumerate([a.base, a.new]):
        out = f"{tmp}/{f}-{k}"
        ps.append((out, subprocess.Popen([os.path.abspath(b), "sweep", "--no-stop", "--jobs", "1",
            "--seeds", a.seeds, "--minutes", a.minutes, "--factions", f, "--out", out],
            stdout=subprocess.DEVNULL)))
for f in pairings:
    ps = runs[f]
    cpu, res = [0.0, 0.0], []
    for k, (out, p) in enumerate(ps):
        _, status, use = os.wait4(p.pid, 0)
        p.returncode = os.waitstatus_to_exitcode(status)
        if p.returncode: sys.exit(f"{f}: exit {p.returncode}")
        cpu[k] = use.ru_utime + use.ru_stime; tot[k] += cpu[k]
        # Every column of results.csv but the wall time.
        rows = [l.strip().split(",") for l in open(out + "/results.csv")]
        res.append(([r[:4] + r[5:] for r in rows], open(out + "/series.csv").read()))
    same = res[0] == res[1]; ok &= same
    print(f"{f:16} CPU {cpu[0]:.1f} s -> {cpu[1]:.1f} s  {'same' if same else 'DIFFERENT'}", flush=True)
r = tot[1] / tot[0]
print(f"CPU ratio {r:.3f}; results {'identical' if ok else 'DIFFER'}")
sys.exit(0 if ok and (a.max_ratio is None or r <= a.max_ratio) else 1)
