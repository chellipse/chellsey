#!/usr/bin/env python3
"""Compile time + peak RSS per program: chellsey (release) vs gcc -O0/-O2, via GNU time."""
import subprocess, time, sys, os, shutil
CH=os.path.abspath("target/release/chellsey")
TIME="/usr/bin/time" if os.path.exists("/usr/bin/time") else shutil.which("time")
FEAT=["-D_POSIX_C_SOURCE=200809L","-D_DEFAULT_SOURCE"]
def measure(label, cmd):
    t0=time.time()
    if TIME:
        r=subprocess.run([TIME,"-f","%e %M",*cmd],capture_output=True,text=True)
        lines=r.stderr.strip().splitlines()
        el,rss=(lines[-1].split() if lines else ["?","?"])
        print(f"{label}\trc={r.returncode}\twall={time.time()-t0:.2f}s\tGNUtime_elapsed={el}s\tpeakRSS={int(rss)/1024:.1f}MiB")
    else:
        r=subprocess.run(cmd,capture_output=True,text=True)
        print(f"{label}\trc={r.returncode}\twall={time.time()-t0:.2f}s\t(no GNU time; RSS unavailable)")
    if r.returncode: print("  err:",r.stderr[:300])
B=".probe/build/work"; os.makedirs(B,exist_ok=True)
lua_srcs=[p for p in sorted(f".probe/lua/src/{f}" for f in os.listdir(".probe/lua/src") if f.endswith(".c")) if "luac.c" not in p]
def jobs():
    bz=[f".probe/bzip2/{f}.c" for f in "bzip2 blocksort huffman crctable randtable compress decompress bzlib".split()]
    z=[".probe/zlib/test/minigzip.c"]+[f".probe/zlib/{f}.c" for f in "adler32 crc32 deflate infback inffast inflate inftrees trees uncompr zutil gzclose gzlib gzread gzwrite compress".split()]
    yield "cJSON bench(2 TU)", ["-I.probe/cJSON",".probe/cJSON/cJSON.c",".probe/bench/cjson_bench.c","-lm"], ["-I.probe/cJSON",".probe/cJSON/cJSON.c",".probe/bench/cjson_bench.c","-lm"]
    yield "bzip2(8 TU)", ["-I.probe/bzip2"]+FEAT+["-D_FILE_OFFSET_BITS=64"]+bz, ["-I.probe/bzip2"]+FEAT+["-D_FILE_OFFSET_BITS=64"]+bz
    yield "zlib-minigzip(16 TU)", ["-I.probe/zlib"]+FEAT+["-DHAVE_UNISTD_H"]+z, ["-I.probe/zlib"]+FEAT+["-DHAVE_UNISTD_H"]+z
    yield "lua(33 TU)", ["-I.probe/lua/src"]+FEAT+["-DLUA_COMPAT_5_3","-DLUA_USE_LINUX","-DLUA_USE_JUMPTABLE=0"]+lua_srcs+["-lm","-ldl","-pthread"], ["-I.probe/lua/src"]+FEAT+["-DLUA_COMPAT_5_3","-DLUA_USE_LINUX","-DLUA_USE_JUMPTABLE=0"]+lua_srcs+["-lm","-ldl","-pthread"]
for name,ch_args,gcc_args in jobs():
    measure(f"chellsey {name}", [CH,"--std","c17","-O2"]+ch_args+["-o",f"{B}/ct_ch"])
    measure(f"gcc-O0 {name}", ["gcc","-std=c17","-O0"]+gcc_args+["-o",f"{B}/ct_g0"])
    measure(f"gcc-O2 {name}", ["gcc","-std=c17","-O2"]+gcc_args+["-o",f"{B}/ct_g2"])
