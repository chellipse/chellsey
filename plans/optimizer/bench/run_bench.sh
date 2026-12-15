#!/bin/bash
# Baseline bench: chellsey vs gcc -O0/-O1/-O2. Run inside: nix develop --command bash .probe/bench/run_bench.sh
# Safety: every test-program run wrapped (ulimit -v 4194304; ulimit -s 262144; timeout 60 ...), sequential only.
# Env knobs: RUNS (default 5), SKIP_BUILD=1 to reuse .probe/build
set -u
cd "$(dirname "$0")/../.."   # worktree root
RUNS=${RUNS:-5}
CH=${CHELLSEY:-$PWD/target/release/chellsey}
B=.probe/build; W=$B/work; mkdir -p $B $W
FEAT="-D_POSIX_C_SOURCE=200809L -D_DEFAULT_SOURCE"
[ -x "$CH" ] || { echo "no release chellsey at $CH (nix develop --command cargo build --release)"; exit 1; }
command -v gcc >/dev/null || { echo "run inside nix develop"; exit 1; }
mkdir -p .probe/bench
[ -f .probe/bench/big.txt ] || python3 .probe/bench/gen_data.py

safe() { ( ulimit -v 4194304; ulimit -s 262144; timeout 60 "$@" ) > /dev/null 2>&1; }
# timed median: timed NAME PROG-and-args...   (stdout discarded; correctness checked separately)
timed() {
  local name=$1; shift; local times="" i t0 t1
  for i in $(seq 1 $RUNS); do
    t0=$(date +%s.%N); safe "$@"; local rc=$?; t1=$(date +%s.%N)
    [ $rc -ne 0 ] && echo "WARN $name rc=$rc run=$i"
    times="$times $(python3 -c "print(f'{$t1-$t0:.3f}')")"
  done
  python3 -c "
import statistics,sys
v=[float(x) for x in '''$times'''.split()]
print(f'TIME $name median={statistics.median(v):.3f}s runs={v}')"
}

build_all() {
  echo "== builds (sequential) =="
  local BZ="blocksort huffman crctable randtable compress decompress bzlib bzip2"
  local Z="adler32 crc32 deflate infback inffast inflate inftrees trees uncompr zutil gzclose gzlib gzread gzwrite compress"
  # ---- chellsey objects then link with chellsey (per honest_all.sh) ----
  local objs=""; for f in $BZ; do $CH --std c17 -O2 $FEAT -D_FILE_OFFSET_BITS=64 -I.probe/bzip2 -c .probe/bzip2/$f.c -o $B/bz_$f.ch.o || echo "FAIL bz $f"; objs="$objs $B/bz_$f.ch.o"; done
  $CH --std c17 $objs -lm -o $B/bzip2_ch || echo FAIL-bzip2_ch
  objs=""; for f in $Z; do $CH --std c17 -O2 $FEAT -DHAVE_UNISTD_H -I.probe/zlib -c .probe/zlib/$f.c -o $B/z_$f.ch.o || echo "FAIL z $f"; objs="$objs $B/z_$f.ch.o"; done
  $CH --std c17 -O2 $FEAT -DHAVE_UNISTD_H -I.probe/zlib .probe/zlib/test/minigzip.c $objs -lm -o $B/minigzip_ch || echo FAIL-minigzip_ch
  local lua_srcs=$(ls .probe/lua/src/*.c | grep -v luac.c)
  $CH --std c17 -O2 $FEAT -DLUA_COMPAT_5_3 -DLUA_USE_LINUX -DLUA_USE_JUMPTABLE=0 -I.probe/lua/src $lua_srcs -lm -ldl -pthread -o $B/lua_ch || echo FAIL-lua_ch
  $CH --std c17 -O2 -I.probe/cJSON .probe/bench/cjson_bench.c .probe/cJSON/cJSON.c -lm -o $B/cjson_ch || echo FAIL-cjson_ch
  # ---- gcc variants ----
  for O in 0 1 2; do
    gcc -std=c17 -O$O $FEAT -D_FILE_OFFSET_BITS=64 -I.probe/bzip2 .probe/bzip2/bzip2.c .probe/bzip2/blocksort.c .probe/bzip2/huffman.c .probe/bzip2/crctable.c .probe/bzip2/randtable.c .probe/bzip2/compress.c .probe/bzip2/decompress.c .probe/bzip2/bzlib.c -lm -o $B/bzip2_gccO$O || echo FAIL-bzip2_gccO$O
    gcc -std=c17 -O$O $FEAT -DHAVE_UNISTD_H -I.probe/zlib .probe/zlib/test/minigzip.c .probe/zlib/adler32.c .probe/zlib/crc32.c .probe/zlib/deflate.c .probe/zlib/infback.c .probe/zlib/inffast.c .probe/zlib/inflate.c .probe/zlib/inftrees.c .probe/zlib/trees.c .probe/zlib/uncompr.c .probe/zlib/zutil.c .probe/zlib/gzclose.c .probe/zlib/gzlib.c .probe/zlib/gzread.c .probe/zlib/gzwrite.c .probe/zlib/compress.c -lm -o $B/minigzip_gccO$O || echo FAIL-minigzip_gccO$O
    gcc -std=c17 -O$O $FEAT -DLUA_COMPAT_5_3 -DLUA_USE_LINUX -DLUA_USE_JUMPTABLE=0 -I.probe/lua/src $lua_srcs -lm -ldl -pthread -o $B/lua_gccO$O || echo FAIL-lua_gccO$O
    gcc -std=c17 -O$O -I.probe/cJSON .probe/bench/cjson_bench.c .probe/cJSON/cJSON.c -lm -o $B/cjson_gccO$O || echo FAIL-cjson_gccO$O
  done
  # extra reference: gcc -O2 with Lua jumptable ON (computed-goto dispatch)
  gcc -std=c17 -O2 $FEAT -DLUA_COMPAT_5_3 -DLUA_USE_LINUX -DLUA_USE_JUMPTABLE=1 -I.probe/lua/src $lua_srcs -lm -ldl -pthread -o $B/lua_gccO2_jt || echo FAIL-lua_jt
}
[ "${SKIP_BUILD:-0}" = 1 ] || build_all

echo "== correctness spot-checks =="
for v in ch gccO0 gccO1 gccO2; do
  p=$B/bzip2_$v; [ -x $p ] && { ( ulimit -v 4194304; ulimit -s 262144; timeout 60 $p -1 -c .probe/bench/big.txt > $W/t.bz2 ) 2>/dev/null; ( ulimit -v 4194304; ulimit -s 262144; timeout 60 $p -d -c $W/t.bz2 | cmp -s - .probe/bench/big.txt ) && echo "bzip2_$v roundtrip OK" || echo "bzip2_$v roundtrip FAIL"; }
  p=$B/minigzip_$v; [ -x $p ] && { ( ulimit -v 4194304; ulimit -s 262144; timeout 60 $p -c .probe/bench/big.txt > $W/t.gz ) 2>/dev/null; ( ulimit -v 4194304; ulimit -s 262144; timeout 60 $p -d -c $W/t.gz | cmp -s - .probe/bench/big.txt ) && echo "minigzip_$v roundtrip OK" || echo "minigzip_$v roundtrip FAIL"; }
done

echo "== runtime (medians of $RUNS, sequential) =="
for v in ch gccO0 gccO1 gccO2; do
  timed "bzip2-$v-compress1+decompress" sh -c "( ulimit -v 4194304; ulimit -s 262144; timeout 60 $B/bzip2_$v -1 -c .probe/bench/big.txt > $W/t.bz2 && timeout 60 $B/bzip2_$v -d -c $W/t.bz2 > $W/t.out )"
  timed "minigzip-$v-gz+gunzip" sh -c "( ulimit -v 4194304; ulimit -s 262144; timeout 60 $B/minigzip_$v -c .probe/bench/big.txt > $W/t.gz && timeout 60 $B/minigzip_$v -d -c $W/t.gz > $W/t.out )"
  # cjson driver takes iters+path; binary name encodes variant
  timed "cjson-$v" $B/cjson_$v 20 .probe/bench/big.json
  for s in fib numeric churn sort; do timed "lua-$v-$s" $B/lua_$v .probe/bench/$s.lua; done
done
timed "lua-gccO2_jt-all" $B/lua_gccO2_jt .probe/bench/numeric.lua
for s in fib numeric churn sort; do timed "lua-gccO2_jt-$s" $B/lua_gccO2_jt .probe/bench/$s.lua; done

echo "== code size / frames / hot-fn analysis =="
python3 .probe/bench/analyze.py $B
echo "== compile time + RSS =="
python3 .probe/bench/compile_time.py
echo DONE
