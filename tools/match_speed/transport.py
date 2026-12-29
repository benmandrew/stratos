"""Stops every match at minute T and averages the forecasts: the bias of that win share, with a forecast fitted on the other two pairings."""
from pred import *
P=('bastion,brood','brood,lattice','lattice,bastion')
A={p:load_dir(p,f'data/{p}')+load_dir(p,f'data/heldout/{p}') for p in P}
truth={}
for p in P:
    M=A[p]+load_dir(p,f'data/reseed/t0/{p}'); w=sum(m['y']==1 for m in M); d=sum(m['y']!=0 for m in M); truth[p]=(w/d,(w*(d-w)/d**3)**.5); cost_model(A[p])
print('true share', {p:f'{a:.3f} +- {b:.3f}' for p,(a,b) in truth.items()})
def both(M,t):  # each match from both sides, so that no faction is built in
    X,y=[],[]
    for m in M:
        for s in (1,-1): X.append(feats(m['x'][:,::s],t)); y.append(s*m['y'])
    return np.array(X),np.array(y)
for t in (20,25,30,35,40,45,50):
    line=[]
    for p in P:
        tr=[m for q in P if q!=p for m in A[q] if len(m['x'])>=t]; X,y=both(tr,t)
        C=sum(m['c'][:t].sum() for m in A[p])/sum(m['c'].sum() for m in A[p])
        al=[m for m in A[p] if len(m['x'])>=t]; done=[m for m in A[p] if len(m['x'])<t]
        r=[]
        for mod in (make_pipeline(StandardScaler(),LogisticRegression(C=.05,max_iter=500)),RandomForestClassifier(300,min_samples_leaf=16,n_jobs=4,random_state=0)):
            q=mod.fit(X,y).predict_proba(np.array([feats(m['x'],t) for m in al])); c=list(mod.classes_)
            W=np.r_[q[:,c.index(1)],[m['y']==1 for m in done]]; L=np.r_[q[:,c.index(-1)],[m['y']==-1 for m in done]]
            sh=W.sum()/(W.sum()+L.sum()); z=(W*(1-sh)-L*sh)/(W+L).mean(); r.append(f'{sh:.2f} (bias {100*(sh-truth[p][0]):+.0f}, se {100*z.std()/len(z)**.5:.1f})')
        line.append(f'{p}: cost {C:.2f}  LR {r[0]}  RF {r[1]}')
    print(f'T={t}\n   '+'\n   '.join(line),flush=True)
