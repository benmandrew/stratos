"""policy.py PAIRING: early stopping at ten checkpoints, with a chance of going on that depends on the match.

Fits the forecast and the policy on data/PAIRING/ and scores them on
data/heldout/PAIRING/, then the other way round. Every match in the data ran
to its end, so the variance and cost of the estimator are exact sums, with no
simulated coin flips. Prints variance x cost against a full sweep."""
import sys; from pred import *
p=sys.argv[1]; TS=(15,20,25,30,35,40,45,50,55,59)
D=[load_dir(p,f'data/{p}'),load_dir(p,f'data/heldout/{p}')]; cost_model(D[0]+D[1])
LR=lambda:make_pipeline(StandardScaler(),LogisticRegression(C=.05,max_iter=500)); RF=lambda:RandomForestClassifier(300,min_samples_leaf=8,n_jobs=2,random_state=0)
def proba(m,X):
    P=m.predict_proba(X); c=list(m.classes_); return np.column_stack([P[:,c.index(k)] if k in c else np.zeros(len(X)) for k in (-1,1)])
def forecasts(tr,te,mod):
    """[checkpoint] -> (indices alive in te, P(loss),P(win)) ; te is tr: out of fold by seed"""
    out=[]
    for t in TS:
        I=[i for i,m in enumerate(tr) if len(m['x'])>=t]; X=np.array([feats(tr[i]['x'],t) for i in I]); y=np.array([tr[i]['y'] for i in I])
        J=[i for i,m in enumerate(te) if len(m['x'])>=t]
        P=np.zeros((len(te),2))
        if te is tr:
            for a,b in GroupKFold(8).split(X,y,[tr[i]['seed'] for i in I]):
                P[np.array(J)[b]]=proba(mod().fit(X[a],y[a]),X[b]) if len(set(y[a]))>1 else 0
        else: P[J]=proba(mod().fit(X,y),np.array([feats(te[i]['x'],t) for i in J]))
        out.append((np.isin(np.arange(len(te)),J),P))
    return out
def share(M): return sum(m['y']==1 for m in M)/sum(m['y']!=0 for m in M)
def score(M,F,kap,pw,h,floor=.02):
    """Per match: exact second moment and expected cost of the telescoped estimator."""
    out=[]
    for i,m in enumerate(M):
        z=(m['y']==1)*(1-pw)-(m['y']==-1)*pw; Q=1.; m2=0.; cost=m['c'][:TS[0]].sum(); s=0.; f=None
        for k,t in enumerate(TS):
            alive,P=F[k]
            if not alive[i]: break
            g=P[i,1]*(1-pw)-P[i,0]*pw; v=P[i,1]*(1-pw)**2+P[i,0]*pw**2-g*g
            s=g if f is None else s+(g-f)/Q; f=g
            q=min(1.,max(floor,min(1.,kap*np.sqrt(max(v,0)/h[k])))/Q) if kap else 1.
            m2+=Q*(1-q)*s*s; Q*=q
            nxt=TS[k+1] if k+1<len(TS) else None; cost+=Q*m['c'][t:nxt].sum()
        s=z if f is None else s+(z-f)/Q
        out.append((m2+Q*s*s,cost))
    return np.array(out)
rng=np.random.default_rng(0)
for name,mod in (('logistic',LR),('forest',RF)):
    tot=[]
    for a,b in ((0,1),(1,0)):
        tr,te=D[a],D[b]; pw=share(tr); h=[np.mean([m['c'][t:].sum() for m in tr if len(m['x'])>=t]) for t in TS]
        F=forecasts(tr,tr,mod); base=score(tr,F,0,pw,h).mean(0).prod()
        ks=np.geomspace(.02,50,50)*np.sqrt(h[0]); r=[score(tr,F,k,pw,h).mean(0).prod()/base for k in ks]; k=ks[int(np.argmin(r))]
        pt=share(te); G=forecasts(tr,te,mod); full,got=score(te,G,0,pt,h),score(te,G,k,pt,h)
        tot.append((te,full,got)); print(f'{p:16} {name:8} fit on set {a}: {min(r):.2f} there, {got.mean(0).prod()/full.mean(0).prod():.2f} on held-out set {b}  (variance x{got[:,0].mean()/full[:,0].mean():.2f}, cost x{got[:,1].mean()/full[:,1].mean():.2f})',flush=True)
    full=np.concatenate([x[1] for x in tot]); got=np.concatenate([x[2] for x in tot]); n=len(full)//2; bs=[]
    for _ in range(2000):
        s=rng.integers(0,n,n); i=np.concatenate([2*s,2*s+1]); bs.append(got[i].mean(0).prod()/full[i].mean(0).prod())
    print(f'{p:16} {name:8} held-out, pooled: {got.mean(0).prod()/full.mean(0).prod():.2f}  90% interval {np.percentile(bs,5):.2f} to {np.percentile(bs,95):.2f}  -> speedup {full.mean(0).prod()/got.mean(0).prod():.2f}x',flush=True)
