import re, sys
def load(p, total, norm):
    d={}
    for line in open(p):
        parts=line.split()
        if len(parts)<2: continue
        v=float(parts[0].rstrip('%'))/100*total
        n=norm(parts[1]); d[n]=d.get(n,0)+v
    return d
def nsc(n):
    n=re.sub(r'\.i32$|\.scrunit\..*$','',n)
    m=re.search(r'_m\d+_(.*)$',n)
    if m: n=m.group(1)
    n=n.replace('_x25_0_','$').replace('_x25_','')
    return n.replace('_','.') if n.startswith(('Scanner','Parser','Binder','NameResolver','IdentifierTable','LinkTable','Checker')) else n
# cmp.py <scriptc profile> <scriptc instructions> <our profile> <our instructions> [rows]
sc=load(sys.argv[1],float(sys.argv[2]),nsc); us=load(sys.argv[3],float(sys.argv[4]),lambda n: re.sub(r'^ts\.','',n))
rows=sorted(((us.get(k,0)-sc.get(k,0),k,us.get(k,0),sc.get(k,0)) for k in set(sc)|set(us)), reverse=True)
print("excess(M)  ours(M)  scriptc(M)  name")
for d,k,u,s in rows[:int(sys.argv[5]) if len(sys.argv)>5 else 30]: print(f"{d/1e6:8.0f} {u/1e6:8.0f} {s/1e6:8.0f}  {k}")
