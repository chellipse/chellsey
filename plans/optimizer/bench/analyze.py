#!/usr/bin/env python3
"""Code size (.text), largest stack frames, per-function stack-memop %."""
import subprocess, re, sys, os, json, collections
B=sys.argv[1] if len(sys.argv)>1 else ".probe/build"
progs={}
for name in ["bzip2","minigzip","lua","cjson"]:
    for v in ["ch","gccO0","gccO1","gccO2"]:
        p=f"{B}/{name}_{v}"
        if name=="cjson": p=f"{B}/cjson_{v}"
        if os.path.exists(p): progs[f"{name}_{v}"]=p
if os.path.exists(f"{B}/lua_gccO2_jt"): progs["lua_gccO2_jt"]=f"{B}/lua_gccO2_jt"

def textsize(p):
    out=subprocess.run(["size","-A",p],capture_output=True,text=True).stdout
    for line in out.splitlines():
        parts=line.split()
        if parts and parts[0]==".text": return int(parts[1])
    return None

def functions(p):
    """yield (name, [asm lines incl addr]) for each disassembled function"""
    out=subprocess.run(["objdump","-d",p],capture_output=True,text=True).stdout
    cur=None; lines=[]
    for line in out.splitlines():
        m=re.match(r"^[0-9a-f]+ <(.+)>:",line)
        if m:
            if cur: yield cur,lines
            cur=m.group(1).split("@")[0]; lines=[]
        elif cur: lines.append(line)
    if cur: yield cur,lines

def frames(p):
    res=[]
    for name,lines in functions(p):
        mx=0
        for l in lines:
            m=re.search(r"sub\s+\$0x([0-9a-f]+),%rsp",l)
            if m: mx=max(mx,int(m.group(1),16))
        res.append((mx,name))
    res.sort(reverse=True)
    return res

def memop_stats(p, wanted):
    for name,lines in functions(p):
        if name.split("@")[0] not in wanted: continue
        ins=[l for l in lines if re.search(r":\s+[0-9a-f ]+\t",l)]
        total=len(ins)
        # stack memops: operand mentions (%rsp)/(%rbp) with displacement, or -0x..(%rbp)
        stack=sum(1 for l in ins if re.search(r"-?0x[0-9a-f]+\(%rbp\)|\(%rsp\)|\(%rbp\)",l.split("\t")[-1]))
        loads=sum(1 for l in ins if re.search(r"\b(mov|movz|movs|fld|movss|movsd)\b.*\(%rbp\)|\(%rsp\)",l.split("\t")[-1]))
        cmpimm=len(re.findall(r"cmp.*\$0x", "\n".join(ins)))
        setcc=len(re.findall(r"\bset[a-z]+\b","\n".join(ins)))
        callind=len(re.findall(r"call\s+\*", "\n".join(ins)))
        jmpind=len(re.findall(r"jmp\s+\*", "\n".join(ins)))
        print(f"  {name}: insns={total} stack_mem={stack} ({100*stack/dummy if False else 0:.0f})" if False else f"  {name}: insns={total} stack_mem_ops={stack} ({100*stack/max(total,1):.1f}%) cmp_imm={cmpimm} setcc={setcc} jmp_indirect={jmpind} call_indirect={callind}")

print("=== .text bytes (size -A) ===")
for k,p in progs.items(): print(f"{k}\t{textsize(p)}")
print("total .text (sum of 4 main programs, excl jt):",
      sum(textsize(progs[k]) for k in progs if not k.endswith("_jt")))

for prog in ["bzip2","minigzip","lua","cjson"]:
    print(f"\n=== frames {prog}: chellsey vs gccO0 (top15 chellsey) ===")
    for v in ["ch","gccO0"]:
        k=f"{prog}_{v}"
        if k not in progs: continue
        fr=frames(progs[k])
        hist=collections.Counter()
        for sz,_ in fr:
            hist["0" if sz==0 else "1-64" if sz<=64 else "65-256" if sz<=256 else "257-1k" if sz<=1024 else "1k-8k" if sz<=8192 else ">8k"]+=1
        print(f"[{k}] nfuncs={len(fr)} max={fr[0][0] if fr else 0} hist={dict(hist)}")
        for sz,nm in fr[:15]: print(f"  {sz:7d} {nm}")
    if prog=="lua" and "lua_gccO2_jt" in progs:
        fr=frames(progs["lua_gccO2_jt"]); print(f"[lua_gccO2_jt] luaV_execute frame={[s for s,n in fr if n.startswith('luaV_execute')]}")

print("\n=== hot function memop stats ===")
for k in ["bzip2_ch","bzip2_gccO1","minigzip_ch","minigzip_gccO1","lua_ch","lua_gccO1","lua_gccO2","lua_gccO2_jt","cjson_ch","cjson_gccO1"]:
    if k not in progs: continue
    print(f"[{k}]")
    memop_stats(progs[k], {"mainSort","fallbackSort","longest_match","deflate_fast","deflate_slow","luaV_execute","cJSON_ParseWithLengthOpts"})
