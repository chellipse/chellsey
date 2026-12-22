#!/usr/bin/env bash
# Unattended fuzzing: one command for a night on a spare machine.
#
#   fuzz/overnight.sh [--hours H] [--jobs J] [--mem-max 10G] [--cycle-minutes 60]
#                     [--disk-max 5G] [--out DIR]
#   fuzz/overnight.sh --self-test
#
# In a checkout it builds chellsey's fuzz profile and fuzz/gen's generator;
# from the prebuilt kit (`nix build .#fuzz-kit`, then
# `result/bin/chellsey-fuzz-overnight ...`, see fuzz/remote.sh) everything is
# already built and nothing needs nix develop, cargo or cabal. Then it
# rotates until H hours (default 8) are up through cycles of three slices:
#
#   70%  fuzz.py csmith    Csmith differential campaign (resumes its own state)
#   15%  fuzz.py crash     tree-crasher-c crash fuzzing
#   15%  fuzz-gen chellsey the Haskell generator, a fresh seed range each slice
#
# A cycle is --cycle-minutes long (shorter if less time is left). The run
# first fetches the pinned corpora tree-crasher seeds from (once; offline,
# it seeds from the kit's c_test_files alone, and says so).
#
# Everything runs inside ONE `systemd-run --user --scope -p MemoryMax=<mem-max>
# -p MemorySwapMax=0 -p OOMPolicy=continue`, so whatever leaks, the kernel's
# OOM killer stops it inside the scope rather than taking the machine down,
# and the scope (with this driver) lives on: systemd's default OOMPolicy=stop
# would end the whole run at the first kill. Without systemd-run it warns and
# runs unscoped (CHELLSEY_OVERNIGHT_SCOPE=1 skips the scope, for a caller
# that already provides one, as fuzz/remote.sh's service does). On top of
# that each tool caps its own children: fuzz.py runs every compiler and every
# binary under a 4 GiB address-space limit, and the generator runs under
# `ulimit -v` of the same size. --jobs defaults to half the CPUs, capped so
# that jobs x 1.5 GiB < mem-max. Everything runs under `nice -n 19` and,
# where available, `ionice -c3`, so a desktop stays usable.
#
# After every slice the driver counts the scope's OOM kills (cgroup
# memory.events), notes them in SUMMARY.txt, and kills whatever the slice
# left running in the scope (a tool killed by the OOM killer orphans its
# children); then the next slice starts. Three slices in a row that fail in
# less than half their time end the run, with the reason in SUMMARY.txt,
# rather than spinning. Disk: the out directory (in a checkout fuzz/findings
# and fuzz/cache) is measured after every slice too, and the run stops, with
# a line in SUMMARY.txt, once it holds more than --disk-max (default 5G) or
# its filesystem has less than 1 GiB free. What it holds stays bounded on
# its own: csmith keeps 5 reproducers per bucket and tree-crasher one per
# signature (both count the rest), fuzz-gen's findings are tidied after each
# slice to 5 seeds per bucket without binaries (`fuzz.py gen-findings`),
# temp files live in <cache>/tmp/<pid> and go at exit (or, after a kill, at
# the next start), and only the newest 10 run logs are kept.
# `--self-test` shows the memory cap fires and is contained:
# in a 256 MiB scope of its own, a child touching up to 1 GiB is OOM-killed
# while the driver records it and runs the next slice (it skips where user
# systemd scopes are unavailable).
#
# Safe to Ctrl-C or SIGTERM (the current slice stops its children and saves
# its state; the rotation then ends with the summary) and to re-run: the
# csmith campaign resumes where it stopped, and the generator's seed ranges
# are recorded in <findings>/overnight/gen-seeds.txt so no range is ever
# repeated. To stop a run from elsewhere: `systemctl --user stop <unit>`
# (the unit is printed).
#
# State and findings go to --out DIR (or $CHELLSEY_FUZZ_OUT): DIR/findings
# and DIR/cache. The kit defaults to $PWD/chellsey-fuzz-out; a checkout to
# its own fuzz/findings and fuzz/cache. Where to look in the morning:
#   DIR/SUMMARY.txt (in a checkout fuzz/findings/SUMMARY.txt): plain text,
#       rewritten after every slice: the compiler revision, the time spent,
#       seeds per tool and one line per finding bucket with its path
#   <findings>/csmith/summary.json     csmith buckets, one reproducer each
#   <findings>/<hash>/                 tree-crasher crashes (index.json)
#   <findings>/gen/                    the generator's failing seeds
#   <findings>/overnight/*.log         this script's log, per run

set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
SELF="$ROOT/fuzz/overnight.sh"
KIT=${CHELLSEY_FUZZ_KIT:-}

# The whole tree runs politely, so the machine stays usable: lowest CPU
# priority, and idle-class I/O where ionice exists (-t: run anyway if the
# class cannot be set). Children inherit both.
if [ "${CHELLSEY_FUZZ_NICED:-}" != 1 ]; then
    export CHELLSEY_FUZZ_NICED=1
    polite=(nice -n 19)
    command -v ionice >/dev/null && polite+=(ionice -c3 -t)
    exec "${polite[@]}" bash "$SELF" "$@"
fi

hours=8
jobs=
mem_max=10G
cycle_minutes=60
disk_max=5G
self_test=
args=("$@")
while [ $# -gt 0 ]; do
    case "$1" in
        --self-test) self_test=1; shift ;;
        --hours) hours=$2; shift 2 ;;
        --jobs|-j) jobs=$2; shift 2 ;;
        --mem-max) mem_max=$2; shift 2 ;;
        --cycle-minutes) cycle_minutes=$2; shift 2 ;;
        --disk-max) disk_max=$2; shift 2 ;;
        --out) mkdir -p "$2" && CHELLSEY_FUZZ_OUT=$(cd "$2" && pwd); export CHELLSEY_FUZZ_OUT; shift 2 ;;
        -h|--help) sed -n '2,/^$/s/^# \{0,1\}//p' "$SELF"; exit 0 ;;
        *) echo "overnight.sh: unknown argument $1 (see --help)" >&2; exit 2 ;;
    esac
done
if [ -n "${CHELLSEY_FUZZ_OUT:-}" ]; then
    mkdir -p "$CHELLSEY_FUZZ_OUT"
    FINDINGS="$CHELLSEY_FUZZ_OUT/findings"
else
    FINDINGS="$ROOT/fuzz/findings"
fi
OUT="$FINDINGS/overnight"

mib() {  # 10G or 8000M in MiB, else empty
    case "$1" in
        *[!0-9GgMm]*|[!0-9]*|*[GgMm]?*) ;;
        *[Gg]) echo $(( ${1%[Gg]} * 1024 )) ;;
        *[Mm]) echo "${1%[Mm]}" ;;
    esac
}
mem_mib=$(mib "$mem_max")
[ -n "$mem_mib" ] || { echo "overnight.sh: --mem-max wants e.g. 10G or 8000M" >&2; exit 2; }
disk_mib=$(mib "$disk_max")
[ -n "$disk_mib" ] || { echo "overnight.sh: --disk-max wants e.g. 5G or 800M" >&2; exit 2; }
if [ -z "$jobs" ]; then
    jobs=$(( $(nproc) / 2 ))
    cap=$(( (mem_mib * 2 - 1) / 3072 ))  # largest J with J * 1.5 GiB < mem-max
    [ "$jobs" -gt "$cap" ] && jobs=$cap
    [ "$jobs" -lt 1 ] && jobs=1
fi

# -- slices -------------------------------------------------------------------
# A slice: the command under `timeout --foreground -s INT` (every tool here
# stops its children on SIGINT) at the slice's end plus a grace period for
# its in-flight work. It runs as a background job so that a SIGINT or
# SIGTERM to this script is forwarded at once (bash runs traps while it
# waits for a job, not while a foreground command runs).
stop=
stop_reason=
child=
on_stop() {
    stop=1
    [ -n "$child" ] && kill -INT "$child" 2>/dev/null
}
slice() {
    local secs=$1 grace=$2 code
    shift 2
    timeout --foreground -s INT -k 60 $(( secs + grace )) "$@" &
    child=$!
    while :; do
        wait "$child"
        code=$?
        kill -0 "$child" 2>/dev/null || break  # still running: a trap ended the wait
    done
    child=
    return "$code"
}

# The cgroup this driver runs in (cgroup v2), its OOM kills so far, and
# whether it is ours alone (a scope or service this kit made), so that what
# a slice leaves behind in it may be killed.
CG=$(sed -n 's/^0:://p' /proc/self/cgroup 2>/dev/null)
CG=${CG:+/sys/fs/cgroup$CG}
[ -n "$CG" ] && [ -f "$CG/memory.events" ] || CG=
case "${CG##*/}" in
    chellsey-fuzz-*.scope|chellsey-fuzz.service) own_cg=1 ;;
    *) own_cg= ;;
esac
oom_kills() {
    [ -n "$CG" ] && awk '$1 == "oom_kill" { n = $2 } END { print n + 0 }' "$CG/memory.events" || echo 0
}
oom_seen=$(oom_kills) oom_lines= slice_fails= quick_fails=0
oom_base=$oom_seen
# the processes in the cgroup before the first slice: this driver and its
# tee (read with builtins, so no reader of its own shows up in the list)
baseline=
take_baseline() {
    local pid
    [ -n "$own_cg" ] || return 0
    baseline=
    while read -r pid; do baseline+=" $pid"; done <"$CG/cgroup.procs"
    baseline+=" "
}
# The disk the run's state takes (MiB), and what its filesystem has free;
# past --disk-max, or under 1 GiB free, the run stops after this slice.
if [ -n "${CHELLSEY_FUZZ_OUT:-}" ]; then
    out_dirs=("$CHELLSEY_FUZZ_OUT")
else
    out_dirs=("$FINDINGS" "$ROOT/fuzz/cache")
fi
disk_used= disk_free=
disk_check() {
    disk_used=$(du -smc "${out_dirs[@]}" 2>/dev/null | tail -n 1 | cut -f 1)
    disk_free=$(df -Pm "${out_dirs[0]}" 2>/dev/null | awk 'NR == 2 { print $4 }')
    if [ "${disk_used:-0}" -gt "$disk_mib" ]; then
        stop=1 stop_reason="stopped: the out directory holds $disk_used MiB, more than --disk-max $disk_max"
    elif [ -n "$disk_free" ] && [ "$disk_free" -lt 1024 ]; then
        stop=1 stop_reason="stopped: only $disk_free MiB left free on the out directory's filesystem"
    fi
    [ -z "$stop_reason" ] || echo "overnight: $stop_reason"
}
# After each slice: note OOM kills, kill its leftovers, check the disk, and stop the run
# after three slices in a row that failed in less than half their time
# (`ok` lists the exit codes that are no failure).
after_slice() {
    local name=$1 secs=$2 code=$3 t0=$4 ok=${5:-0} n pid strays=
    n=$(oom_kills)
    if [ "$n" -gt "$oom_seen" ]; then
        local line
        line="$(date '+%Y-%m-%d %H:%M') ${cycle:+cycle $cycle }$name: $(( n - oom_seen )) process(es) OOM-killed by the scope's MemoryMax (slice exit $code)"
        echo "overnight: $line"
        oom_lines+="  $line"$'\n'
        oom_seen=$n
    fi
    if [ -n "$own_cg" ] && [ -n "$baseline" ]; then
        while read -r pid; do
            case "$baseline" in *" $pid "*) ;; *) strays+=" $pid" ;; esac
        done <"$CG/cgroup.procs"
        if [ -n "$strays" ]; then
            echo "overnight: killing what the $name slice left running:$(for pid in $strays; do
                printf ' %s(%s)' "$pid" "$(cat /proc/"$pid"/comm 2>/dev/null)"; done)"
            kill -KILL $strays 2>/dev/null
        fi
    fi
    [ -n "$self_test" ] || disk_check
    case " $ok " in *" $code "*) quick_fails=0; return ;; esac
    if [ -z "$stop" ] && [ $(( $(date +%s) - t0 )) -lt $(( secs / 2 )) ]; then
        quick_fails=$(( quick_fails + 1 ))
        local fline
        fline="$(date '+%Y-%m-%d %H:%M') ${cycle:+cycle $cycle }$name: failed (exit $code) after $(( $(date +%s) - t0 ))s of ${secs}s"
        echo "overnight: $fline"
        slice_fails+="  $fline"$'\n'
        if [ "$quick_fails" -ge 3 ]; then
            stop=1 stop_reason="stopped: three slices in a row failed early (last: $name, exit $code); see the log"
        fi
    else
        quick_fails=0
    fi
}

# -- self-test: the total cap fires, and is contained ---------------------------
# A child touching up to 1 GiB (16 MiB at a time; at most 1.5 GiB of address
# space and 60 s, so a missing cap cannot hurt the machine) in a 256 MiB scope
# of its own: it must be OOM-killed, and this driver must see the kill, note
# it and run its next slice, exactly as between the slices of a real run.
HOG='import time
chunks = []
for i in range(64):
    chunks.append(bytearray(16 << 20))
    for j in range(0, 16 << 20, 4096):
        chunks[-1][j] = 1
    print(f"hog: {(i + 1) * 16} MiB touched", flush=True)
print("hog: touched 1 GiB without being killed", flush=True)'
if [ -n "$self_test" ] && [ "${CHELLSEY_OVERNIGHT_SELFTEST:-}" != inner ]; then
    scope=(systemd-run --user --scope --quiet -p MemoryMax=256M -p MemorySwapMax=0 -p OOMPolicy=continue)
    if ! command -v systemd-run >/dev/null || ! "${scope[@]}" true 2>/dev/null; then
        echo "self-test: SKIP: no user systemd scopes here (systemd-run --user --scope -p OOMPolicy=continue failed)"
        exit 0
    fi
    command -v python3 >/dev/null || { echo "self-test: SKIP: no python3 for the memory hog"; exit 0; }
    unit=chellsey-fuzz-selftest-$$
    echo "self-test: scope $unit.scope: MemoryMax=256M, no swap, OOMPolicy=continue"
    env CHELLSEY_OVERNIGHT_SELFTEST=inner "${scope[@]}" --unit="$unit" "$SELF" --self-test
    code=$?
    case $code in
        0) echo "self-test passed" ;;
        137|143) echo "self-test FAILED: the scope was stopped (exit $code): the driver died with its child" ;;
        *) echo "self-test FAILED (exit $code)" ;;
    esac
    exit "$code"
fi
if [ -n "$self_test" ]; then
    trap on_stop INT TERM HUP
    fail() { echo "FAIL: $*"; exit 1; }
    [ -n "$CG" ] || fail "no cgroup v2 memory.events for this process"
    [ -n "$own_cg" ] || fail "cgroup ${CG##*/} is not recognised as ours"
    echo "driver $$ in ${CG##*/}: memory.max $(cat "$CG/memory.max"), memory.swap.max $(cat "$CG/memory.swap.max" 2>/dev/null), oom kills $oom_seen"
    take_baseline
    t0=$(date +%s) before=$oom_seen
    hog_out=$(slice 60 0 prlimit --as=$(( 1536 << 20 )) -- python3 -c "$HOG")
    code=$?
    hog_last=$(printf '%s\n' "$hog_out" | tail -n 1)
    after_slice hog 60 "$code" "$t0"
    echo "hog: exit $code; its last line: $hog_last"
    [ "$code" -eq 137 ] || fail "the hog was not SIGKILLed (exit $code)"
    [ "$oom_seen" -gt "$before" ] || fail "memory.events counted no OOM kill"
    case "$hog_last" in *"without being killed"*) fail "the hog was not stopped by the cap" ;; esac
    [ -n "$oom_lines" ] || fail "the driver did not note the kill"
    printf 'noted for SUMMARY.txt:\n%s' "$oom_lines"
    echo "PASS: the hog was OOM-killed at the scope's cap; the driver survived and noted it"
    # the next slice leaves a process behind, as a tool the OOM killer took would
    t0=$(date +%s)
    stray=$(slice 10 0 bash -c 'setsid sleep 120 </dev/null >/dev/null 2>&1 & echo $!')
    code=$?
    after_slice next 10 "$code" "$t0"
    [ "$code" -eq 0 ] || fail "the next slice failed (exit $code)"
    sleep 0.5
    ! kill -0 "$stray" 2>/dev/null || { kill "$stray"; fail "the slice's leftover $stray survived it"; }
    echo "PASS: the next slice ran, and what it left running (pid $stray) was killed after it"
    for i in 1 2 3; do
        t0=$(date +%s)
        slice 10 0 false
        after_slice failing 10 $? "$t0"
    done
    [ -n "$stop" ] && [ -n "$stop_reason" ] || fail "three slices failing at once did not stop the run"
    echo "PASS: three slices failing at once stop the run: $stop_reason"
    exit 0
fi

# -- the memory-capped scope ------------------------------------------------
if [ "${CHELLSEY_OVERNIGHT_SCOPE:-}" != 1 ]; then
    unit="chellsey-fuzz-$(date +%Y%m%d-%H%M%S)"
    scope=(systemd-run --user --scope --quiet --unit="$unit" -p MemoryMax="$mem_mib"M -p MemorySwapMax=0)
    if command -v systemd-run >/dev/null &&
        systemd-run --user --scope --quiet -p MemoryMax=1G true 2>/dev/null; then
        # an OOM kill must not stop the scope, and this driver with it
        if systemd-run --user --scope --quiet -p MemoryMax=1G -p OOMPolicy=continue true 2>/dev/null; then
            scope+=(-p OOMPolicy=continue)
        else
            echo "overnight: WARNING: this systemd has no OOMPolicy for scopes, so the first OOM kill" \
                "in the scope ends the whole run" >&2
        fi
        echo "overnight: scope $unit (MemoryMax=$mem_max, no swap); stop it with: systemctl --user stop $unit.scope"
        exec env CHELLSEY_OVERNIGHT_SCOPE=1 "${scope[@]}" "$SELF" "${args[@]}"
    fi
    echo "overnight: WARNING: systemd-run --user --scope is unavailable here, so nothing caps" \
        "the run's total memory; only the per-process caps apply" >&2
fi

mkdir -p "$OUT"
# the newest 9 earlier run logs stay, with this run's
ls -1t "$OUT"/run-*.log 2>/dev/null | tail -n +10 | while read -r old; do rm -f -- "$old"; done
log="$OUT/run-$(date +%Y%m%d-%H%M%S).log"
# tee runs in a session of its own, out of Ctrl-C's reach (bash's `trap ''`
# does not carry SIGINT into a process substitution), so the summary after
# an interrupt still reaches the log; -p keeps the log going if the
# terminal goes away
detach=$(command -v setsid || true)
exec > >(exec $detach tee -p -a "$log") 2>&1

if [ -n "$KIT" ]; then
    REV=${CHELLSEY_REV:-unknown}
else
    REV=$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo unknown)
    git -C "$ROOT" diff --quiet HEAD -- 2>/dev/null || REV="$REV-dirty"
fi
SUMMARY="${CHELLSEY_FUZZ_OUT:-$FINDINGS}/SUMMARY.txt"
t_start=$(date +%s)
echo "overnight: chellsey $REV, $hours h, $jobs jobs, MemoryMax $mem_max, ${KIT:+kit $ROOT, }findings $FINDINGS, log $log"

# -- tools ------------------------------------------------------------------
if [ -n "$KIT" ]; then
    CHELLSEY=$CHELLSEY_BIN
    PY=(python3 "$ROOT/fuzz/fuzz.py")
    GEN=(bash -c 'ulimit -v 4194304 && exec "$@"' fuzz-gen "$FUZZ_GEN_BIN")
else
    echo "== build"
    nix develop "$ROOT#fuzz" --command bash -c "cd '$ROOT' && cargo build --quiet --profile fuzz" ||
        { echo "chellsey build failed"; exit 1; }
    gen=$(nix develop "$ROOT#fuzzgen" --command bash -c \
        "cd '$ROOT/fuzz/gen' && cabal build -v0 exe:fuzz-gen >&2 && cabal list-bin exe:fuzz-gen") ||
        { echo "fuzz-gen build failed"; exit 1; }
    CHELLSEY="$ROOT/target/fuzz/chellsey"
    PY=(nix develop "$ROOT#fuzz" --command python3 "$ROOT/fuzz/fuzz.py")
    GEN=(nix develop "$ROOT#fuzzgen" --command bash -c 'ulimit -v 4194304 && exec "$@"' fuzz-gen "$gen")
fi
echo "chellsey: $CHELLSEY"
echo "fuzz-gen: ${GEN[*]: -1}"

trap on_stop INT TERM HUP

GEN_SEEDS="$OUT/gen-seeds.txt"  # one line per slice: start count date seconds exit

# The plain-text state of the run, rewritten after every slice (so a pull
# mid-run, or after a crash, shows where things stand) and at the end.
sec_csmith=0 sec_crash=0 sec_gen=0
tool() { "$@" 2>&1 | grep -v '^evaluation warning'; }  # nix develop's eval noise
write_summary() {
    local state=$1 now
    now=$(date +%s)
    # paths relative to SUMMARY.txt's directory, so they still hold in a
    # copy pulled elsewhere (fuzz/remote.sh pull)
    {
        echo "chellsey fuzzing: $state; updated $(date '+%Y-%m-%d %H:%M:%S'); paths relative to this file"
        echo "revision:     $REV"
        echo "started:      $(date -d "@$t_start" '+%Y-%m-%d %H:%M'), $hours h planned, $(( (now - t_start) / 60 )) min so far"
        echo "time spent:   csmith $(( sec_csmith / 60 )) min, tree-crasher $(( sec_crash / 60 )) min, fuzz-gen $(( sec_gen / 60 )) min"
        echo "fuzz-gen:     $(awk '{ n += $2 } END { print n + 0 }' "$GEN_SEEDS" 2>/dev/null || echo 0) seeds" \
            "(ranges in $GEN_SEEDS)"
        echo "log:          $log"
        echo "disk:         ${disk_used:-?} MiB in the out directory (--disk-max $disk_max)," \
            "${disk_free:-?} MiB free on its filesystem"
        if [ -z "$CG" ]; then
            echo "OOM kills:    unknown (no cgroup v2 memory.events here)"
        else
            echo "OOM kills:    $(( oom_seen - oom_base )) this run, by the scope's MemoryMax $mem_max" \
                "(the run carries on with the next slice)"
            printf '%s' "$oom_lines"
        fi
        if [ -n "$slice_fails" ]; then
            echo "slice errors:"
            printf '%s' "$slice_fails"
        fi
        echo
        echo "== csmith: the line below counts seeds; one line per bucket, with a reproducer"
        tool "${PY[@]}" csmith --status
        echo
        echo "== tree-crasher: one line per crash signature"
        tool "${PY[@]}" crash --status
        echo
        echo "== fuzz-gen: one line per bucket, with a seed's directory (its report-*.txt)"
        tool "${PY[@]}" gen-findings  # also tidies: between slices only
    } | sed "s|${SUMMARY%/*}/||g" >"$SUMMARY.tmp" && mv "$SUMMARY.tmp" "$SUMMARY"
}
disk_check  # a run already past the disk cap does not start
if [ -z "$stop" ]; then
    echo "== preflight"
    if ! "${PY[@]}" csmith --preflight; then
        stop_reason="stopped: reference toolchain preflight failed; see the log"
        echo "overnight: $stop_reason"
        write_summary "$stop_reason"
        exit 1
    fi
fi
write_summary "running (fetching corpora)"

take_baseline
if [ -z "$stop" ]; then
    echo "== corpora (tree-crasher's seeds)"
    t=$(date +%s)
    slice 1800 0 "${PY[@]}" corpora ||
        echo "overnight: could not fetch the corpora (offline?); tree-crasher seeds from c_test_files only"
    after_slice corpora 1800 0 "$t"
fi

# the hours count from here, after the builds and the fetch
total=$(awk -v h="$hours" 'BEGIN { printf "%d", h * 3600 }')
deadline=$(( $(date +%s) + total ))
echo "overnight: fuzzing until $(date -d "@$deadline" '+%H:%M')"

gen_slice() {
    # seeds/minute until measured (M0 programs measured ~600/min per job)
    local secs=$1 next=1000000 rate=$(( 300 * jobs ))
    if [ -s "$GEN_SEEDS" ]; then
        read -r s c _ el ex < <(tail -n 1 "$GEN_SEEDS")
        next=$(( s + c ))
        # calibrate from the last slice that finished its range in time
        # (exit 1 means it has findings; 124 is the slice's timeout)
        case "$ex" in 0|1) [ "$el" -gt 0 ] && rate=$(( c * 60 / el )) ;; esac
    fi
    [ "$rate" -lt 1 ] && rate=1
    local count=$(( rate * secs * 8 / 600 ))  # 80% of the slice at that rate
    [ "$count" -lt 1 ] && count=1
    # recorded before it runs: an interrupted range counts as used, never re-run
    echo "$next $count $(date +%Y-%m-%dT%H:%M:%S) 0 running" >>"$GEN_SEEDS"
    echo "== fuzz-gen chellsey: seeds $next..$(( next + count - 1 )) (${secs}s)"
    local t0 code
    t0=$(date +%s)
    slice "$secs" 120 "${GEN[@]}" chellsey \
        --seed "$next" --count "$count" --jobs "$jobs" --out "$FINDINGS/gen" --cc "$CHELLSEY"
    code=$?
    # rewrite the last line with how it went (sed -i is the script's own state, not source)
    sed -i '$d' "$GEN_SEEDS"
    echo "$next $count $(date -d "@$t0" +%Y-%m-%dT%H:%M:%S) $(( $(date +%s) - t0 )) $code" >>"$GEN_SEEDS"
    return "$code"
}

# -- rotate -------------------------------------------------------------------
cycle=0
while [ -z "$stop" ]; do
    left=$(( deadline - $(date +%s) ))
    [ "$left" -lt 60 ] && break
    len=$(( cycle_minutes * 60 ))
    [ "$len" -gt "$left" ] && len=$left
    cycle=$(( cycle + 1 ))
    cs=$(( len * 70 / 100 )) cr=$(( len * 15 / 100 ))
    gs=$(( len - cs - cr ))
    echo "== cycle $cycle: csmith ${cs}s, crash ${cr}s, fuzz-gen ${gs}s ($(( left / 60 )) min left)"

    echo "== fuzz.py csmith (${cs}s)"
    t=$(date +%s)
    slice "$cs" 300 "${PY[@]}" csmith \
        --minutes "$(awk -v s="$cs" 'BEGIN { print s / 60 }')" -j "$jobs" --binary "$CHELLSEY" \
        --min-free-gb 1  # the driver's own disk check decides when to stop
    after_slice csmith "$cs" $? "$t"
    sec_csmith=$(( sec_csmith + $(date +%s) - t ))
    write_summary "running (cycle $cycle)"
    [ -n "$stop" ] && break

    echo "== fuzz.py crash (${cr}s)"
    t=$(date +%s)
    slice "$cr" 120 "${PY[@]}" crash --minutes "$(awk -v s="$cr" 'BEGIN { print s / 60 }')" -j "$jobs"
    after_slice tree-crasher "$cr" $? "$t"
    sec_crash=$(( sec_crash + $(date +%s) - t ))
    write_summary "running (cycle $cycle)"
    [ -n "$stop" ] && break

    t=$(date +%s)
    gen_slice "$gs"
    after_slice fuzz-gen "$gs" $? "$t" "0 1"  # 1: it has findings
    sec_gen=$(( sec_gen + $(date +%s) - t ))
    write_summary "running (cycle $cycle)"
done
trap - INT TERM HUP

# -- summary ------------------------------------------------------------------
write_summary "${stop_reason:-$([ -n "$stop" ] && echo "stopped early (signal)" || echo finished)}"
echo
echo "================ overnight summary: $SUMMARY"
cat "$SUMMARY"
