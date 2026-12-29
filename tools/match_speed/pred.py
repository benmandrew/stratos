import sys,warnings; warnings.filterwarnings('ignore')
from load import *
from scipy.optimize import nnls
from sklearn.linear_model import LogisticRegression
from sklearn.ensemble import HistGradientBoostingClassifier, RandomForestClassifier
from sklearn.model_selection import cross_val_predict, GroupKFold
from sklearn.preprocessing import StandardScaler
from sklearn.pipeline import make_pipeline
def feats(x,t):
    """x: minutes x 2 x 8; state at minute t (1-based), only the past."""
    s=x[t-1]; h=x[max(t-6,0)]; e=1e2
    lr=lambda a:np.log((a[0]+e)/(a[1]+e))
    f=[lr(s[:,1]),lr(s[:,2]),np.log((s[0,3]+1)/(s[1,3]+1)),lr(s[:,4]),lr(s[:,5]),lr(s[:,6]),s[0,7]-s[1,7]]
    f+=[f[0]-lr(h[:,1]),f[1]-lr(h[:,2])]
    g=[abs(f[0]),abs(f[1]),abs(f[2]),np.log(s[:,1].sum()+e),np.log(s[:,2].sum()+e),np.log(s[:,3].sum()+1),np.log(s[:,4].sum()+e),np.log(s[:,5].sum()+e),np.log(s[:,6].sum()+e),s[:,7].min()]
    return np.array(f+g)
def cost_model(M):
    A=np.array([[len(m['x']),m['x'][:,:,1].sum(),m['x'][:,:,2].sum()] for m in M]); y=np.array([m['wall'] for m in M])
    w,_=nnls(A/A.mean(0),y); w=w/A.mean(0); print('cost model R2',1-((A@w-y)**2).sum()/((y-y.mean())**2).sum(),w*A.mean(0))
    for m in M: m['c']=m['x'][:,:,1].sum(1)*w[1]+m['x'][:,:,2].sum(1)*w[2]+w[0]
    return w
if __name__=='__main__':
    for p in sys.argv[1:]:
        M=load(p); cost_model(M); C=sum(m['c'].sum() for m in M); n=len(M)
        W=np.mean([m['y']==1 for m in M]); L=np.mean([m['y']==-1 for m in M]); pw=W/(W+L)
        Z=np.array([(m['y']==1)*(1-pw)-(m['y']==-1)*pw for m in M])
        print(p,'var Z',Z.var(),' p',pw)
        for t in (5,10,15,20,25,30,35,40,45,50,55,59):
            I=[i for i,m in enumerate(M) if len(m['x'])>=t]; 
            X=np.array([feats(M[i]['x'],t) for i in I]); y=np.array([M[i]['y'] for i in I]); g=[M[i]['seed'] for i in I]
            early=sum(m['c'][:t].sum() for m in M)/C
            r=[]
            for mod in (make_pipeline(StandardScaler(),LogisticRegression(C=.05,max_iter=500)),RandomForestClassifier(400,min_samples_leaf=8,n_jobs=4)):
                P=cross_val_predict(mod,X,y,cv=GroupKFold(8),groups=g,method='predict_proba')
                P=np.column_stack([P[:,list(np.unique(y)).index(k)] if k in y else np.zeros(len(y)) for k in (-1,0,1)])  # late on, an outcome may be gone
                f=P[:,2]*(1-pw)-P[:,0]*pw; res=((Z[I]-f)**2).sum()/n
                v=P[:,2]*(1-pw)**2+P[:,0]*pw**2-f**2   # model's own residual variance
                rest=np.array([M[i]['c'][t:].sum() for i in I]); 
                # optimal q ~ sqrt(v/rest_hat): use mean rest cost
                q=np.sqrt(np.maximum(v,1e-4)/max(rest.mean(),1e-9)); best=9
                for k in np.geomspace(.05,50,60):
                    Q=np.clip(k*q,.02,1); var=Z.var()+(((Z[I]-f)**2)*(1/Q-1)).sum()/n
                    cost=early+(Q*rest).sum()/C; best=min(best,var*cost/Z.var())
                r.append((round(1-res/Z.var(),2),round(best,2)))
            print(f' t={t:2} alive {len(I):3} early cost {early:.2f}  R2,var*cost: LR {r[0]}  RF {r[1]}')
