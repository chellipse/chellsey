#!/usr/bin/env bash
# Unattended fuzzing: one command for a night on a spare machine.
#
#   fuzz/overnight.sh [--hours H] [--jobs J] [--mem-max 10G] [--cycle-minutes 60]
#
# Builds chellsey's fuzz profile and fuzz/gen's generator, then rotates until
# H hours (default 8) are up through cycles of three time slices:
#
#   70%  fuzz.py csmith    Csmith differential campaign (resumes its own state)
#   15%  fuzz.py crash     tree-crasher-c crash fuzzing
#   15%  fuzz-gen chellsey the Haskell generator, a fresh seed range each slice
#
# A cycle is --cycle-minutes long (shorter if less time is left). Everything
# runs inside ONE `systemd-run --user --scope -p MemoryMax=<mem-max>
# -p MemorySwapMax=0`, so whatever leaks, the kernel's OOM killer stops it
# inside the scope rather than taking the machine down; without systemd-run
# it warns and runs unscoped. On top of that each tool caps its own children:
# fuzz.py runs every chellsey and every binary under a 4 GiB address-space
# limit, and the generator runs under `ulimit -v` of the same size. --jobs
# defaults to half the CPUs, capped so that jobs x 1.5 GiB < mem-max.
#
# Safe to Ctrl-C (the current slice stops its children and saves its state;
# the rotation then ends with the summary) and to re-run: the csmith campaign
# resumes where it stopped, and the generator's seed ranges are recorded in
# fuzz/findings/overnight/gen-seeds.txt so no range is ever repeated. To stop
# a run from elsewhere: `systemctl --user stop <unit>` (the unit is printed).
#
# Where to look in the morning (all gitignored):
#   fuzz/findings/csmith/summary.json     csmith buckets, one reproducer each
#   fuzz/findings/<hash>/                 tree-crasher crashes (index.json)
#   fuzz/findings/gen/                    the generator's failing seeds
#   fuzz/findings/overnight/*.log         this script's log, per run

set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
SELF="$ROOT/fuzz/overnight.sh"
OUT="$ROOT/fuzz/findings/overnight"
cd "$ROOT"

hours=8
jobs=
mem_max=10G
cycle_minutes=60
args=("$@")
while [ $# -gt 0 ]; do
    case "$1" in
        --hours) hours=$2; shift 2 ;;
        --jobs|-j) jobs=$2; shift 2 ;;
        --mem-max) mem_max=$2; shift 2 ;;
        --cycle-minutes) cycle_minutes=$2; shift 2 ;;
        -h|--help) sed -n '2,/^$/s/^# \{0,1\}//p' "$SELF"; exit 0 ;;
        *) echo "overnight.sh: unknown argument $1 (see --help)" >&2; exit 2 ;;
    esac
done

case "$mem_max" in
    *[Gg]) mem_mib=$(( ${mem_max%[Gg]} * 1024 )) ;;
    *[Mm]) mem_mib=${mem_max%[Mm]} ;;
    *) echo "overnight.sh: --mem-max wants e.g. 10G or 8000M" >&2; exit 2 ;;
esac
if [ -z "$jobs" ]; then
    jobs=$(( $(nproc) / 2 ))
    cap=$(( (mem_mib * 2 - 1) / 3072 ))  # largest J with J * 1.5 GiB < mem-max
    [ "$jobs" -gt "$cap" ] && jobs=$cap
    [ "$jobs" -lt 1 ] && jobs=1
fi

# -- the memory-capped scope ------------------------------------------------
if [ "${CHELLSEY_OVERNIGHT_SCOPE:-}" != 1 ]; then
    unit="chellsey-fuzz-$(date +%Y%m%d-%H%M%S)"
    if command -v systemd-run >/dev/null &&
        systemd-run --user --scope --quiet -p MemoryMax=1G true 2>/dev/null; then
        echo "overnight: scope $unit (MemoryMax=$mem_max, no swap); stop it with: systemctl --user stop $unit.scope"
        exec env CHELLSEY_OVERNIGHT_SCOPE=1 systemd-run --user --scope --quiet --unit="$unit" \
            -p MemoryMax="$mem_mib"M -p MemorySwapMax=0 "$SELF" "${args[@]}"
    fi
    echo "overnight: WARNING: systemd-run --user --scope is unavailable here, so nothing caps" \
        "the run's total memory; only the per-process caps apply" >&2
fi

mkdir -p "$OUT"
log="$OUT/run-$(date +%Y%m%d-%H%M%S).log"
# tee runs in a session of its own, out of Ctrl-C's reach (bash's `trap ''`
# does not carry SIGINT into a process substitution), so the summary after
# an interrupt still reaches the log; -p keeps the log going if the
# terminal goes away
detach=$(command -v setsid || true)
exec > >(exec $detach tee -p -a "$log") 2>&1

stop=
trap 'stop=1' INT TERM

total=$(awk -v h="$hours" 'BEGIN { printf "%d", h * 3600 }')
deadline=$(( $(date +%s) + total ))
echo "overnight: $hours h until $(date -d "@$deadline" '+%H:%M'), $jobs jobs, MemoryMax $mem_max, log $log"

# -- build --------------------------------------------------------------------
echo "== build"
nix develop .#fuzz --command cargo build --quiet --profile fuzz || { echo "chellsey build failed"; exit 1; }
gen=$(nix develop .#fuzzgen --command bash -c 'cd fuzz/gen && cabal build -v0 exe:fuzz-gen >&2 && cabal list-bin exe:fuzz-gen') ||
    { echo "fuzz-gen build failed"; exit 1; }
CHELLSEY="$ROOT/target/fuzz/chellsey"
echo "chellsey: $CHELLSEY"
echo "fuzz-gen: $gen"

# A slice: the command under `timeout --foreground`, which keeps it in the
# terminal's process group (so Ctrl-C reaches it) and sends SIGINT, which
# every tool here handles by stopping its children, at the slice's end plus
# a grace period for its in-flight work.
slice() {
    local secs=$1 grace=$2
    shift 2
    timeout --foreground -s INT -k 60 $(( secs + grace )) "$@"
}

GEN_SEEDS="$OUT/gen-seeds.txt"  # one line per slice: start count date seconds exit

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
    slice "$secs" 120 nix develop .#fuzzgen --command bash -c \
        'cd fuzz/gen && ulimit -v 4194304 && exec "$@"' fuzz-gen "$gen" chellsey \
        --seed "$next" --count "$count" --jobs "$jobs" --out ../findings/gen --cc "$CHELLSEY"
    code=$?
    # rewrite the last line with how it went (sed -i is the script's own state, not source)
    sed -i '$d' "$GEN_SEEDS"
    echo "$next $count $(date -d "@$t0" +%Y-%m-%dT%H:%M:%S) $(( $(date +%s) - t0 )) $code" >>"$GEN_SEEDS"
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
    slice "$cs" 300 nix develop .#fuzz --command python3 fuzz/fuzz.py csmith \
        --minutes "$(awk -v s="$cs" 'BEGIN { print s / 60 }')" -j "$jobs" --binary "$CHELLSEY"
    [ -n "$stop" ] && break

    echo "== fuzz.py crash (${cr}s)"
    slice "$cr" 120 nix develop .#fuzz --command python3 fuzz/fuzz.py crash \
        --minutes "$(awk -v s="$cr" 'BEGIN { print s / 60 }')" -j "$jobs"
    [ -n "$stop" ] && break

    gen_slice "$gs"
done
trap - INT TERM

# -- summary ------------------------------------------------------------------
echo
echo "================ overnight summary ($(date '+%Y-%m-%d %H:%M'))"
echo "== csmith (fuzz/findings/csmith/)"
nix develop .#fuzz --command python3 fuzz/fuzz.py csmith --status
echo "== tree-crasher (fuzz/findings/<hash>/input.c; re-filed against this build)"
nix develop .#fuzz --command python3 fuzz/fuzz.py crash --minutes 0
echo "== fuzz-gen (fuzz/findings/gen/; seed ranges in ${GEN_SEEDS#"$ROOT"/})"
reports=$(find fuzz/findings/gen -name 'report-*.txt' 2>/dev/null | sort)
echo "$(printf '%s' "$reports" | grep -c . || true) failing seeds"
for r in $reports; do
    echo "  $(dirname "$r"): $(head -n 1 "$r")"
done | head -n 40
echo "log: $log"
