#!/usr/bin/env python3
"""validate.py BASE NEW [SEEDS] [MINUTES]: real sweeps of all six pairings, base then new; compares every output file."""
import subprocess,sys,time,tempfile,os
base,new=sys.argv[1:3]; seeds=sys.argv[3] if len(sys.argv)>3 else "1-2"; mins=sys.argv[4] if len(sys.argv)>4 else "90"
tmp=tempfile.mkdtemp(prefix="val"); tot=[0,0]; bad=0
for f in ["bastion","brood","lattice","bastion,brood","brood,lattice","lattice,bastion"]:
    rows=[]
    for k,b in enumerate((base,new)):
        out=f"{tmp}/{f}-{k}"; t=time.time()
        subprocess.run([b,"sweep","--seeds",seeds,"--minutes",mins,"--factions",f,"--out",out],check=True,stdout=subprocess.DEVNULL)
        dt=time.time()-t; tot[k]+=dt
        r=[l.strip().split(",") for l in open(out+"/results.csv")]
        rows.append(([x[:4]+x[5:] for x in r],open(out+"/series.csv").read(),dt))
    same=rows[0][:2]==rows[1][:2]; bad+=not same
    print(f"{f:16} {rows[0][2]:.1f} s -> {rows[1][2]:.1f} s  {'same' if same else 'DIFFERENT'}  matches {len(rows[0][0])-1}",flush=True)
print(f"wall {tot[0]:.1f} s -> {tot[1]:.1f} s, ratio {tot[1]/tot[0]:.3f}; {'identical' if not bad else 'DIFFER'}"); sys.exit(bad>0)
