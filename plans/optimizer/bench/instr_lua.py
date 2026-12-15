#!/usr/bin/env python3
"""Dynamic Lua dispatch cost: copy lua src to .probe/build/work/lua_instr_src,
add g_ops (per vmfetch) + g_cmp (case position index, source order = chellsey chain order).
Build with chellsey and gcc-O2, run bench scripts, report avg compares/opcode."""
import os, re, shutil, subprocess, sys
SRC=".probe/lua/src"; DST=".probe/build/work/lua_instr_src"
if os.path.exists(DST): shutil.rmtree(DST)
shutil.copytree(SRC,DST)
p=os.path.join(DST,"lvm.c"); s=open(p).read()
s=s.replace("#define vmdispatch(o)\tswitch(o)", "long g_ops=0; long g_cmp=0;\n#define vmdispatch(o)\tswitch(o)",1)
# vmfetch ends with i = *(pc++);  -- add counter there (first occurrence in luaV_execute region)
s=s.replace("  i = *(pc++);", "  i = *(pc++); g_ops++;",1)
n=[0]
def repl(m):
    n[0]+=1
    return f"{m.group(1)} {{ g_cmp += {n[0]}; "
s=re.sub(r"(vmcase\(OP_[A-Z_0-9]+\)) \{", repl, s)
open(p,"w").write(s)
print("cases instrumented:",n[0])
p2=os.path.join(DST,"lua.c"); s=open(p2).read()
s=s.replace('return (result && status == LUA_OK) ? EXIT_SUCCESS : EXIT_FAILURE;',
 'fprintf(stderr,"OPS=%ld CMP=%ld AVG=%.2f\\n",g_ops,g_cmp,g_ops?(double)g_cmp/(double)g_ops:0);\n  return (result && status == LUA_OK) ? EXIT_SUCCESS : EXIT_FAILURE;',1)
s=s.replace('#include "lauxlib.h"','extern long g_ops; extern long g_cmp;\n#include "lauxlib.h"',1)
open(p2,"w").write(s)
CH=os.path.abspath("target/release/chellsey"); FEAT=["-D_POSIX_C_SOURCE=200809L","-D_DEFAULT_SOURCE"]
srcs=[os.path.join(DST,f) for f in sorted(os.listdir(DST)) if f.endswith(".c") and f!="luac.c"]
def build(label,cmd,out):
    r=subprocess.run(cmd+["-o",out],capture_output=True,text=True)
    print(label,"rc=",r.returncode, r.stderr[-500:] if r.returncode else "")
    return r.returncode==0
ok1=build("chellsey-instr",[CH,"--std","c17","-O2"]+FEAT+["-DLUA_COMPAT_5_3","-DLUA_USE_LINUX","-DLUA_USE_JUMPTABLE=0",f"-I{DST}"]+srcs+["-lm","-ldl","-pthread"],".probe/build/work/lua_instr_ch")
ok2=build("gccO2-instr",["gcc","-std=c17","-O2"]+FEAT+["-DLUA_COMPAT_5_3","-DLUA_USE_LINUX","-DLUA_USE_JUMPTABLE=0",f"-I{DST}"]+srcs+["-lm","-ldl","-pthread"],".probe/build/work/lua_instr_gcc")
for exe in [".probe/build/work/lua_instr_ch",".probe/build/work/lua_instr_gcc"]:
    if not os.path.exists(exe): continue
    for scr in ["fib","numeric","churn","sort"]:
        r=subprocess.run(["bash","-c",f"( ulimit -v 4194304; ulimit -s 262144; timeout 60 {exe} .probe/bench/{scr}.lua )"],capture_output=True,text=True)
        print(exe,scr,"rc=",r.returncode,"out=",r.stdout.strip(),"err=",r.stderr.strip())
