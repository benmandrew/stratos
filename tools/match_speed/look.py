from load import *
from collections import Counter
for p in sys.argv[1:]:
    M=load(p); n=len(M); print(p,n,Counter(m['stop'] for m in M), 'W',sum(m['y']==1 for m in M),'L',sum(m['y']==-1 for m in M))
    T=sum(m['wall'] for m in M); print(' wall share by stop',{k:round(sum(m['wall'] for m in M if m['stop']==k)/T,2) for k in ('result','stalled','time')})
    print(' stall minutes',Counter(m['tick']//600 for m in M if m['stop']=='stalled').most_common(8))
    print(' decided minutes',np.percentile([m['tick']/600 for m in M if m['y']],[0,10,25,50,75,90,100]).round())
    # game minutes, cost proxy: sum over minutes of total mass standing
    # both-orders correlation
    d={}
    for m in M: d.setdefault(m['seed'],{})[m['swap']]=m['y']
    y=np.array([[v[0],v[1]] for v in d.values()]); print(' order corr y',np.corrcoef(y.T)[0,1].round(2),' decided',np.corrcoef(abs(y).T)[0,1].round(2))
