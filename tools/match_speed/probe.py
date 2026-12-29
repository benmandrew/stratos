"""probe.py LOG: where a match's time goes, and what its units are doing.

LOG is the stderr of a sweep whose binary was built with probe.patch, which
is for this experiment only: one PROBE line per match and game minute, with
the time of each phase and counts of units taken every 100 ticks. Prints the
share of units that are still, on the march, or hold a target, weighted by
the time spent, and how each phase grows with the number of units."""
import sys,re,numpy as np
ph="commands spatial intel engineers paths flow targeting movement weapons projectiles events economy hash ai think".split()
ct="units structs shots wrecks still still_noarm march_noarm armed far far_still air".split()
R={}
for l in open(sys.argv[1]):
    if not l.startswith('PROBE'): continue
    f=l.strip().split(',')
    R.setdefault('+'.join(sorted(re.findall('Bastion|Brood|Lattice',f[1]))),[]).append([float(x) for x in f[3:]])
for p,r in R.items():
    a=np.array(r); m=a[:,0]; T=a[:,1:16].copy(); T[:,13]-=T[:,14]; C=a[:,16:]
    tot=T.sum(1); n=C[:,0]+0
    print(f"\n== {p}: {len(a)} minutes, {tot.sum()/1e6:.0f} s, mean units {n.mean():.0f} structs {C[:,1].mean():.0f} shots {C[:,2].mean():.0f} wrecks {C[:,3].mean():.0f}")
    print(" minute  share  units | "+" ".join(f"{c[:7]:>7}" for c in ct[4:]))
    for lo in range(0,90,15):
        k=(m>lo)&(m<=lo+15)
        if k.sum(): print(f" {lo:2}-{lo+15:2}  {tot[k].sum()/tot.sum():5.1%} {n[k].mean():6.0f} | "+" ".join(f"{C[k,i].sum()/C[k,0].sum():7.1%}" for i in range(4,11)))
    # time weighted activity
    w=tot/np.maximum(n,1)
    print(" time-weighted      | "+" ".join(f"{(C[:,i]*w).sum()/(n*w).sum():7.1%}" for i in range(4,11)))
    for i,q in enumerate(ph):
        y=T[:,i]
        ok=(n>100)&(y>0)
        s=np.polyfit(np.log(n[ok]),np.log(y[ok]),1)[0] if ok.sum()>9 else float('nan')
        print(f"   {q:12} {y.sum()/tot.sum():6.1%}  us/tick {y.mean()/600:7.2f}  ns/unit/tick {y.sum()/n.sum()/600*1e3:6.1f}  exponent in units {s:5.2f}")
    s=np.polyfit(np.log(n[n>100]),np.log(tot[n>100]),1)[0]; print(f"   total us/tick {tot.mean()/600:.0f}, exponent {s:.2f}")
# The share of the time that units standing still with no target account for: a least-squares fit, resampled by match.
from scipy.optimize import nnls
M={}
for l in open(sys.argv[1]):
    if l.startswith('PROBE'):
        f=l.strip().split(','); M.setdefault('+'.join(sorted(re.findall('Bastion|Brood|Lattice',f[1]))),{}).setdefault(f[1]+f[2],[]).append([float(x) for x in f[3:]])
def still(ms):
    a=np.vstack(ms); C=a[:,16:]; y=a[:,1:15].sum(1)
    b=nnls(np.c_[C[:,5],C[:,6],C[:,7],C[:,1],np.ones(len(a))],y)[0]
    return b[0]*C[:,5].sum()/y.sum()
g=np.random.default_rng(0); print()
for p,m in M.items():
    m=[np.array(x) for x in m.values()]; bs=[still([m[i] for i in g.integers(0,len(m),len(m))]) for _ in range(1000)]
    print(f'{p}: still units with no target account for {still(m):.0%} of the time, 90% interval {np.percentile(bs,5):.0%} to {np.percentile(bs,95):.0%}')
