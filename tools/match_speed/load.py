"""Loads sweeps: per match, series [minute][player] of 8 values, outcome for the first faction of the pairing."""
import csv,sys,os,glob,collections
import numpy as np
COL=['standing','army','base','mass_income','army_lost','base_lost','threat','commander']
def load(pair,root='data'):
    """Every sweep of a pairing: `root/PAIR/` and `root/*/PAIR/`, so that machines can write to a directory each."""
    dirs=[os.path.dirname(f) for g in (f'{root}/{pair}/results.csv',f'{root}/*/{pair}/results.csv') for f in sorted(glob.glob(g))]
    if not dirs: sys.exit(f'no sweeps of {pair} under {root}/')
    return [m for d in dirs for m in load_dir(pair,d)]
def load_dir(pair,d):
    first=pair.split(',')[0]
    S=collections.defaultdict(list)
    for r in csv.DictReader(open(d+'/series.csv')):
        k=(int(r['seed']),r['factions'])
        if r['player']=='0': S[k].append([None,None])
        S[k][-1][int(r['player'])]=[float(r[c]) for c in COL]
    out=[]
    for r in csv.DictReader(open(d+'/results.csv')):
        k=(int(r['seed']),r['factions']); f=r['factions'].split(); a=f.index(first)
        x=np.array(S[k]); x=x[:,[a,1-a]]        # first faction is side 0
        w=int(r['winner']); y=0 if w<0 else (1 if w==a else -1)
        out.append(dict(seed=k[0],swap=a,x=x,y=y,stop=r['stop'],tick=int(r['tick']),wall=float(r['wall_s']),pair=pair))
    return out
