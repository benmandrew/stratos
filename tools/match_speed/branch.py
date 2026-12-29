"""How much of each outcome is settled by minute T, whatever the forecast.

Reads the sweeps in data/PAIRING/ and data/heldout/PAIRING/, and the same
seeds as data/PAIRING/ played with fresh randomness from minute T on, in
data/reseed/tT/PAIRING/. Those come from a binary built with reseed.patch,
which is for this experiment only, and run with RESEED_AT=TICK. The two
endings of a match are independent given its state at T, so the mean of the
product of their scores, over the variance, is the share r of the variance
that a perfect forecast at T could explain."""
import os
from pred import *
rng=np.random.default_rng(1)
for p in ('bastion,brood','brood,lattice','lattice,bastion'):
    A=load_dir(p,f'data/{p}'); H=load_dir(p,f'data/heldout/{p}'); cost_model(A+H); K=sum(m['c'].sum() for m in A+H)
    allm=A+H; W=np.mean([m['y']==1 for m in allm]); L=np.mean([m['y']==-1 for m in allm]); pw=W/(W+L)
    z=lambda M:np.array([(m['y']==1)*(1-pw)-(m['y']==-1)*pw for m in M]); V=z(allm).var()
    pts=[(0,0)]; print(p,'share',round(pw,3))
    for t in (0,20,30,40,50):
        d=f'data/reseed/t{t}/{p}'
        if not os.path.exists(d+'/results.csv'): continue
        B={(m['seed'],m['swap']):m for m in load_dir(p,d)}
        a=z(A); b=z([B[m['seed'],m['swap']] for m in A]); seeds=np.array([m['seed'] for m in A])
        r=(a*b).mean()/V                      # E Z = 0 by construction
        u=np.unique(seeds); by=np.array([(a*b)[seeds==s].sum() for s in u]); bs=[by[rng.integers(0,len(u),len(u))].sum()/len(a)/V for _ in range(2000)]
        C=sum(m['c'][:t].sum() for m in allm)/K
        dec=[(m['y'],B[m['seed'],m['swap']]['y']) for m in A]
        print(f"  T={t:2} cost spent {C:.2f}  settled r={r:.2f} [{np.percentile(bs,5):.2f},{np.percentile(bs,95):.2f}]  same winner {sum(x==y!=0 for x,y in dec)}, both decided {sum(x*y!=0 for x,y in dec)}, one decided {sum((x!=0)!=(y!=0) for x,y in dec)}")
        pts.append((C,np.clip(r,0,1)))
    pts.append((1,1)); pts=np.array(sorted(pts)); pts[:,1]=np.maximum.accumulate(pts[:,1]); d=np.diff(pts,axis=0)
    print('  best variance x cost over all checkpoint plans, forecast perfect, same plan for every state:',round(np.sqrt(d[:,0]*d[:,1]).sum()**2,3))
