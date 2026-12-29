#!/usr/bin/env python3
"""golden.py BINARY: replays the 48 matches of golden.csv, and checks each result and state hash.

The six pairings run at once, with the cores shared out between them."""
import csv, os, subprocess, sys, tempfile
here = os.path.dirname(os.path.abspath(__file__))
want = [r for r in csv.DictReader(open(here + "/golden.csv"))]
tmp = tempfile.mkdtemp(prefix="golden"); bad = 0
pairings = ["bastion", "brood", "lattice", "bastion,brood", "brood,lattice", "lattice,bastion"]
jobs = str(max(1, len(os.sched_getaffinity(0) if hasattr(os, "sched_getaffinity") else range(os.cpu_count())) // len(pairings)))
runs = [subprocess.Popen([os.path.abspath(sys.argv[1]), "sweep", "--seeds", "1-8", "--minutes", "90", "--factions", f,
                          "--jobs", jobs, "--out", f"{tmp}/{f}"], stdout=subprocess.DEVNULL) for f in pairings]
if any([p.wait() for p in runs]): sys.exit("a sweep failed")
for f in pairings:
    names = " ".join((f.split(",") * 2)[:2])
    got = {r["seed"]: r for r in csv.DictReader(open(f"{tmp}/{f}/results.csv"))}
    rows = [w for w in want if w["factions"] == names]
    wrong = [w["seed"] for w in rows if any(got[w["seed"]][k] != w[k] for k in w)]
    bad += len(wrong)
    print(f"{f:16} {len(rows)} matches, " + (f"DIFFERENT on seeds {','.join(wrong)}" if wrong else "same"), flush=True)
sys.exit(bad > 0)
