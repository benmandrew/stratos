#!/usr/bin/env python3
"""spread.py --hosts A,B,... --binary PATH --seeds LIST --factions 'F[;F...]' --out DIR [--both] [--verdict] [--jobs N] [-- SWEEP OPTIONS]

Runs `balance sweep` over several machines through ssh, and joins the
results. Each host needs the binary at PATH, relative to its home directory.
Host K takes every Nth seed of each pairing, from the Kth, and works through
the matches of all pairings in one queue, N at a time (`--jobs`, default 7/8
of its hardware threads). One queue keeps the cores busy: at the end of a
sweep, most of them wait for the last long matches, and this way that
happens once. The host `local` runs here.

DIR/PAIRING/ then holds the results.csv and series.csv that one machine would
have written, but for the wall times: matches do not depend on the machine.
With `--verdict`, the joined matches are read in the order of the queue by the
rule of `ai::balance::Verdict`, and no host stops early."""
import argparse, io, math, os, shlex, subprocess, sys, tarfile, time
from concurrent.futures import ThreadPoolExecutor

def seeds(s):
    out = []
    for part in s.split(","):
        lo, _, hi = part.partition("-")
        out += range(int(lo), int(hi or lo) + 1)
    if len(set(out)) != len(out): sys.exit("a seed is listed twice")
    return out

def verdict(won, decided, error=0.05, fair=(0.45, 0.55)):
    """`Verdict::of`: "over", "under" or None."""
    lost = decided - won
    even = math.lgamma(won + 1) + math.lgamma(lost + 1) - math.lgamma(decided + 2)
    share = won / max(decided, 1)
    for p, name, off in ((fair[1], "over", share > fair[1]), (fair[0], "under", share < fair[0])):
        if off and even - won * math.log(p) - lost * math.log(1 - p) >= -math.log(error): return name

def sweep(host, binary, tasks, jobs, extra):
    """Runs one host's matches, each a (directory, seed, factions), and returns {directory: {name: text}}."""
    one = shlex.join([binary, "sweep", "--jobs", "1", *extra])
    todo = "\n".join(f"{d} {seed} {f}" for d, seed, f in tasks)
    script = f"""set -e; cd; t=$(mktemp -d); trap 'rm -r "$t"' EXIT; export t
xargs -P {jobs or "$(( ($(nproc) * 7 + 7) / 8 ))"} -n 3 sh -c '{one} --seeds "$1" --factions "$2" --out "$t/$0" >/dev/null' <<'EOF'
{todo}
EOF
tar -C "$t" -cz .
"""
    shell = ["bash", "-s"] if host == "local" else ["ssh", "-o", "BatchMode=yes", host, "bash -s"]
    t = time.time()
    p = subprocess.run(shell, input=script.encode(), stdout=subprocess.PIPE)
    if p.returncode: raise RuntimeError(f"a host failed with exit code {p.returncode}")
    with tarfile.open(fileobj=io.BytesIO(p.stdout)) as tar:
        got = {d: {n: tar.extractfile(f"./{d}/{n}").read().decode() for n in ("results.csv", "series.csv")}
               for d, _, _ in tasks}
    return got, time.time() - t

def join(texts):
    """Joins CSV files with one header."""
    lines = [t.splitlines(keepends=True) for t in texts]
    if len({l[0] for l in lines}) != 1: sys.exit("the files have different columns")
    return lines[0][0] + "".join(x for l in lines for x in l[1:])

def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for o in ("--hosts", "--binary", "--seeds", "--factions", "--out"): ap.add_argument(o, required=True)
    ap.add_argument("--jobs", type=int); ap.add_argument("--both", action="store_true")
    ap.add_argument("--verdict", action="store_true"); ap.add_argument("extra", nargs="*")
    a = ap.parse_args()
    hosts, order, pairings = a.hosts.split(","), seeds(a.seeds), a.factions.split(";")
    queue = {(i, s, o): (f"{i}-{s}-{o}", s, ",".join(f.split(",")[::-1]) if o else f)
             for s in order for i, f in enumerate(pairings) for o in range(1 + a.both)}
    n = min(len(hosts), len(order)); place = {s: k % n for k, s in enumerate(order)}
    shares = [(h, [t for (_, s, _), t in queue.items() if place[s] == k]) for k, h in enumerate(hosts[:n])]
    t = time.time()
    with ThreadPoolExecutor(n) as ex:
        got = list(ex.map(lambda x: sweep(x[0], a.binary, x[1], a.jobs, a.extra), shares))
    print(f"wall {time.time() - t:.1f} s; hosts took " + ", ".join(f"{w:.1f}" for _, w in got) + " s")
    files = {d: x for g, _ in got for d, x in g.items()}
    for i, f in enumerate(pairings):
        os.makedirs(f"{a.out}/{f}", exist_ok=True)
        for n in ("results.csv", "series.csv"):
            text = join([files[queue[i, s, o][0]][n] for s in order for o in range(1 + a.both)])
            open(f"{a.out}/{f}/{n}", "w").write(text)
            if n == "results.csv": rows = [l.split(",") for l in text.splitlines()[1:]]
        first, won, decided, settled = f.split(",")[0], 0, 0, None
        for k, r in enumerate(rows):
            if r[1] == "result" and int(r[2]) >= 0:
                decided += 1; won += r[6].split()[int(r[2])] == first
                settled = settled or (verdict(won, decided) and (k + 1, won, decided, verdict(won, decided)))
        say = f"{f}: {len(rows)} matches, {first} won {won} of {decided}, match time {sum(float(r[4]) for r in rows):.0f} s"
        if a.verdict: say += "; verdict: " + (f"{settled[3]} by match {settled[0]} ({settled[1]} of {settled[2]})" if settled else "open")
        print(say)

if __name__ == "__main__": main()
