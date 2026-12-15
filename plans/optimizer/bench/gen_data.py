#!/usr/bin/env python3
import os, json, sys, hashlib
root=os.path.dirname(os.path.dirname(os.path.abspath(__file__)))  # .probe
bench=os.path.join(root,"bench")
# deterministic ~24MiB text: repeated repo+probe sources with counter banners
chunks=[]; total=0; target=24*1024*1024; idx=0
search=[os.path.join(root,"..","src"), os.path.join(root,"lua","src"), os.path.join(root,"zlib"), os.path.join(root,"bzip2")]
files=[]
for d in search:
    for dp,_,fns in os.walk(d):
        for fn in sorted(fns):
            if fn.endswith((".c",".h",".rs")): files.append(os.path.join(dp,fn))
files.sort()
with open(os.path.join(bench,"big.txt"),"wb") as out:
    while total<target:
        for p in files:
            try: data=open(p,"rb").read()
            except OSError: continue
            banner=f"\n/* ==== {p} iter={idx} ==== */\n".encode()
            out.write(banner); out.write(data); total+=len(banner)+len(data)
            if total>=target: break
        idx+=1
# ~4MiB JSON: array of objects, deterministic pseudo-random via hashlib chain
objs=[]; h=b"seed"
for i in range(20000):
    h=hashlib.sha256(h).digest()
    objs.append({"id":i,"name":f"item-{i}-{h.hex()[:8]}","value":i*37%100000,"price":(i%1000)/7.0,"ok":i%3==0,"tags":[f"t{j}" for j in range(i%5)],"nested":{"a":i,"b":[i,i+1,i+2]}})
with open(os.path.join(bench,"big.json"),"w") as f: json.dump(objs,f,separators=(",",":"))
print("big.txt",os.path.getsize(os.path.join(bench,"big.txt")),"big.json",os.path.getsize(os.path.join(bench,"big.json")))
