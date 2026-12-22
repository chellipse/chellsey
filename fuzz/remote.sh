#!/usr/bin/env bash
# Run the overnight fuzzing on another machine: send it the source, let it
# build the fuzz kit itself, run it there, and fetch the findings later.
#
#   fuzz/remote.sh HOST push   [--dirty]
#   fuzz/remote.sh HOST start  [--hours H] [--jobs J] [--mem-max 10G] [--disk-max 5G] [--force]
#                              [--no-mem-cap | --force-systemd]
#   fuzz/remote.sh HOST status
#   fuzz/remote.sh HOST stop
#   fuzz/remote.sh HOST pull
#   fuzz/remote.sh HOST linger
#
# Common options: --dir REMOTE_DIR (default chellsey-fuzz, relative to the
# remote home), --dry-run (print every command and remote script, run
# nothing), --local (HOST is this machine: the remote scripts run under bash
# here instead of over ssh, and rsync copies locally; for testing).
#
# HOST needs nix (with or without flakes enabled) and ssh access; nothing
# else, no checkout. On HOST, REMOTE_DIR holds: src (the pushed source, with
# PUSHED_REV), kit (the built `nix build .#fuzz-kit`, also its GC root), out
# (the run's state and findings, with out/SUMMARY.txt), log (the run's
# output) and run.pid when the run was started without systemd.
#
# push: rsync exactly the files git tracks here (`git ls-files`, so never
#   target/, .git/, fuzz/cache, fuzz/findings or anything ignored or
#   untracked) into a fresh REMOTE_DIR/src.new, which then replaces
#   REMOTE_DIR/src whole (so files deleted here are gone there too), write
#   the commit there as PUSHED_REV, and run `nix build
#   path:REMOTE_DIR/src#fuzz-kit -o REMOTE_DIR/kit` on HOST. flake.lock
#   travels, so the build is pinned exactly as here; without .git, nix reads
#   the copy as a path flake, and the kit takes its revision from PUSHED_REV
#   (every summary prints it). Refuses if tracked files have uncommitted
#   changes, unless --dirty (then the working-tree contents travel, and the
#   revision says `-dirty`). If HOST lacks rsync, nix provides one.
# start: start the kit's overnight driver with --out REMOTE_DIR/out,
#   detached so it outlives the ssh session, and never without a total
#   memory cap by accident: as the systemd user service `chellsey-fuzz`
#   with MemoryMax=--mem-max, MemorySwapMax=0, OOMPolicy=continue (an OOM
#   kill inside ends only that process) and KillMode=mixed (stop sends
#   SIGTERM to the driver, which stops its current slice and writes its
#   summary). That needs HOST's user manager to linger (else it, and the
#   run, end at logout): run `linger` once. Without lingering, start
#   refuses, unless --no-mem-cap accepts a setsid/nohup run with no total
#   cap, whose jobs are then capped so that jobs x 4 GiB (the per-process
#   address-space cap) stays within 75% of HOST's RAM; or --force-systemd
#   uses the service anyway (it dies at logout). --mem-max (default 10G)
#   above 80% of HOST's RAM is refused unless --force. Jobs default to half
#   HOST's CPUs, capped so jobs x 1.5 GiB < mem-max. --disk-max (default
#   overnight.sh's, 5G) stops the run once out/ holds more. Refuses while a
#   run is active. The caps go to REMOTE_DIR/run.conf. A log grown past
#   64 MiB is moved to log.old first (one generation).
# linger: `loginctl enable-linger` for the ssh user on HOST (may need an
#   administrator; then it prints the command to run there).
# status: whether a run is active, its caps (total, per-process, jobs; the
#   service's MemoryCurrent/MemoryPeak), HOST's MemAvailable, how much out/
#   holds and its filesystem's free space, the last summary line and the
#   log's tail.
# stop: SIGTERM and wait for the summary (up to 10 minutes, then SIGKILL).
# pull: rsync REMOTE_DIR/out's SUMMARY.txt and findings, and the log, into
#   fuzz/findings/remote/HOST/ (gitignored); the cache stays on HOST.
#   SUMMARY.txt is rewritten after every slice, so a pull mid-run (or after
#   a crash) shows the state so far.

set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
UNIT=chellsey-fuzz
NIX_FLAGS="--extra-experimental-features 'nix-command flakes'"

usage() { sed -n '2,/^$/s/^# \{0,1\}//p' "$0"; exit "${1:-0}"; }
die() { echo "remote.sh: $*" >&2; exit 1; }
say() { echo "remote.sh: $*" >&2; }

[ $# -ge 1 ] || usage 2
case "$1" in -h|--help) usage ;; esac
HOST=$1
shift
cmd=
hours= jobs= mem_max=10G disk_max= dir=chellsey-fuzz
dry= local= dirty= force_systemd= no_mem_cap= force=
while [ $# -gt 0 ]; do
    case "$1" in
        push|start|status|stop|pull|linger) cmd=$1; shift ;;
        --hours) hours=$2; shift 2 ;;
        --jobs|-j) jobs=$2; shift 2 ;;
        --mem-max) mem_max=$2; shift 2 ;;
        --disk-max) disk_max=$2; shift 2 ;;
        --dir) dir=$2; shift 2 ;;
        --dirty) dirty=1; shift ;;
        --force-systemd) force_systemd=1; shift ;;
        --no-mem-cap) no_mem_cap=1; shift ;;
        --force) force=1; shift ;;
        --dry-run) dry=1; shift ;;
        --local) local=1; shift ;;
        -h|--help) usage ;;
        *) die "unknown argument $1 (see --help)" ;;
    esac
done
[ -n "$cmd" ] || die "which step? push, start, status, stop, pull or linger (see --help)"
case "$mem_max" in
    *[!0-9GgMm]*|[!0-9]*|*[GgMm]?*) die "--mem-max wants a whole number of G or M, e.g. 10G or 8000M" ;;
    *[Gg]) mem_mib=$(( ${mem_max%[Gg]} * 1024 )) ;;
    *[Mm]) mem_mib=${mem_max%[Mm]} ;;
    *) die "--mem-max wants e.g. 10G or 8000M" ;;
esac
case "$disk_max" in
    "") ;;
    *[!0-9GgMm]*|[!0-9]*|*[GgMm]?*|*[0-9]) die "--disk-max wants a whole number of G or M, e.g. 5G or 800M" ;;
esac

# -- transport ------------------------------------------------------------------
# A local command, echoed first; --dry-run only echoes it.
run() {
    echo "+ $(printf '%q ' "$@")" >&2
    [ -n "$dry" ] || "$@"
}
# A bash script on HOST (on stdin, so the remote login shell's syntax does
# not matter); every script starts by resolving REMOTE_DIR to $dir.
rsh() {
    local script
    script="set -u
dir=\$(cd ~ && mkdir -p $(printf %q "$dir") && cd $(printf %q "$dir") && pwd) || exit 1
$1"
    if [ -n "$dry" ]; then
        printf '+ %s bash -s <<'\''EOF'\''\n%s\nEOF\n' "$([ -n "$local" ] && echo "(local)" || echo "ssh $HOST")" "$script" >&2
        return 0
    fi
    if [ -n "$local" ]; then
        bash -s <<<"$script"
    else
        ssh "$HOST" bash -s <<<"$script"
    fi
}
q() { printf %q "$1"; }
# REMOTE_DIR as an absolute path on HOST, and as an rsync destination
remote_dir() {
    local d
    d=$(rsh 'echo "$dir"')
    [ -n "$dry" ] && d="~/$dir"
    [ -n "$d" ] || die "cannot reach $HOST"
    echo "$d"
}
rsync_target() { if [ -n "$local" ]; then echo "$1"; else echo "$HOST:$1"; fi; }

# where nix is on HOST (a non-interactive ssh shell may not have it on PATH)
FIND_NIX='nix=
for p in "$(command -v nix)" ~/.nix-profile/bin/nix /nix/var/nix/profiles/default/bin/nix \
        /run/current-system/sw/bin/nix; do
    [ -n "$p" ] && [ -x "$p" ] && { nix=$p; break; }
done'

# -- push ---------------------------------------------------------------------
push() {
    cd "$ROOT" || exit 1
    local rev rdir rsync_path=()
    rev=$(git rev-parse HEAD) || die "not a git checkout"
    if ! git diff --quiet HEAD --; then
        [ -n "$dirty" ] || die "tracked files have uncommitted changes: commit them, or pass --dirty to push them as they are"
        rev="$rev-dirty"
        say "--dirty: pushing the working tree's tracked files"
    fi
    say "pushing $rev ($(git ls-files | wc -l) tracked files) to $HOST"
    # nix and rsync on HOST, and a fresh directory to receive the source
    local probe
    probe=$(rsh "$FIND_NIX
[ -n \"\$nix\" ] || { echo 'no-nix'; exit 0; }
rm -rf \"\$dir/src.new\" && mkdir -p \"\$dir/src.new\" || exit 1
echo \"\$nix \$(command -v rsync || echo no-rsync)\"")
    [ -n "$dry" ] && probe="/path/to/nix /path/to/rsync"
    case "$probe" in
        no-nix) die "$HOST has no nix (looked on PATH, ~/.nix-profile, the default profile, NixOS): install it first" ;;
        "") die "cannot reach $HOST" ;;
    esac
    local rnix=${probe%% *}
    say "$HOST has nix at $rnix"
    if [ "${probe##* }" = no-rsync ]; then
        say "$HOST has no rsync: its nix provides one"
        rsync_path=(--rsync-path="$rnix $NIX_FLAGS shell nixpkgs#rsync -c rsync")
    fi
    rdir=$(remote_dir)
    # exactly the tracked files, into the fresh directory
    echo "+ git ls-files -z | rsync -a --from0 --files-from=- --ignore-missing-args ${rsync_path[*]} ./ $(rsync_target "$rdir/src.new/")" >&2
    if [ -z "$dry" ]; then
        git ls-files -z | rsync -a --from0 --files-from=- --ignore-missing-args "${rsync_path[@]}" \
            ./ "$(rsync_target "$rdir/src.new/")" || die "rsync failed"
    fi
    rsh "printf '%s\n' $(q "$rev") >\"\$dir/src.new/PUSHED_REV\" &&
rm -rf \"\$dir/src\" && mv \"\$dir/src.new\" \"\$dir/src\" || exit 1
echo \"building the kit on $HOST (nix build path:\$dir/src#fuzz-kit)\" >&2
$(q "$rnix") $NIX_FLAGS build \"path:\$dir/src#fuzz-kit\" -o \"\$dir/kit\" --print-out-paths || exit 1
echo \"checking the kit's reference toolchain on $HOST\" >&2
probe_out=\$(mktemp -d)
env -i PATH=/nonexistent CHELLSEY_FUZZ_OUT=\"\$probe_out\" \"\$dir/kit/bin/chellsey-fuzz\" csmith --preflight
probe_rc=\$?
rm -rf \"\$probe_out\"
[ \"\$probe_rc\" -eq 0 ] || exit \"\$probe_rc\"
echo \"kit: \$dir/kit, chellsey $rev\"" || die "the build on $HOST failed"
}

# -- start / status / stop ----------------------------------------------------
# shared by the remote scripts: is a run active? (sets how=systemd|pid|)
ACTIVE='how=
if command -v systemctl >/dev/null && systemctl --user is-active --quiet '$UNIT' 2>/dev/null; then how=systemd
elif [ -f "$dir/run.pid" ] && kill -0 "$(cat "$dir/run.pid")" 2>/dev/null; then how=pid
fi'

# this script's settings, as assignments for a remote script to start with
remote_vars() {
    printf '%s=%q\n' UNIT "$UNIT" host "$HOST" hours "$hours" jobs "$jobs" mem_max "$mem_max" \
        mem_mib "$mem_mib" disk_max "$disk_max" force_systemd "$force_systemd" no_mem_cap "$no_mem_cap" \
        force "$force"
}

# The memory policy: a run never starts without a total memory cap by
# accident. The cap is the systemd service's MemoryMax (no swap), which only
# a lingering user manager keeps alive past logout; without one, start
# refuses unless --no-mem-cap, and then caps the jobs from RAM instead.
START='
kit="$dir/kit/bin/chellsey-fuzz-overnight"
[ -x "$kit" ] || { echo "no kit in $dir: run push first" >&2; exit 1; }
[ -z "$how" ] || { echo "a run is already active ($UNIT, $how): status or stop it first" >&2; exit 3; }
user=$(id -un)
mem_kb=$(awk "/^MemTotal:/ { print \$2 }" /proc/meminfo)
if [ $(( mem_mib * 1024 )) -gt $(( mem_kb * 8 / 10 )) ] && [ -z "$force" ]; then
    echo "refusing: --mem-max $mem_max is more than 80% of this machine'"'"'s $(( mem_kb / 1024 )) MiB of RAM;" \
        "pick a lower one, or pass --force" >&2
    exit 4
fi
linger=$(loginctl show-user "$user" -p Linger --value 2>/dev/null || true)
service=
if command -v systemd-run >/dev/null && systemctl --user show-environment >/dev/null 2>&1 &&
    { [ "$linger" = yes ] || [ -n "$force_systemd" ]; }; then
    service=1
fi
# jobs: overnight.sh'"'"'s default unless given (half the CPUs, jobs x 1.5 GiB < mem-max)
if [ -z "$jobs" ]; then
    jobs=$(( $(nproc) / 2 )) cap=$(( (mem_mib * 2 - 1) / 3072 ))
    [ "$jobs" -gt "$cap" ] && jobs=$cap
fi
if [ -z "$service" ]; then
    if [ -z "$no_mem_cap" ]; then
        echo "refusing to start: $user'"'"'s systemd user manager on $(hostname) does not linger, so a run" \
            "under it (the only way to cap its total memory) would end at logout. Either:" >&2
        echo "  - enable lingering once: fuzz/remote.sh $host linger (or on $(hostname):" \
            "loginctl enable-linger $user); runs then get MemoryMax=$mem_max, no swap, and survive logout" >&2
        echo "  - or run without a total memory cap: start --no-mem-cap (jobs are then capped from RAM)" >&2
        exit 4
    fi
    cap=$(( mem_kb * 3 / 4 / 4194304 ))  # jobs x 4 GiB (the per-process cap) within 75% of RAM
    [ "$cap" -ge 1 ] || cap=1
    if [ "$jobs" -gt "$cap" ]; then
        echo "--no-mem-cap: $jobs jobs x 4 GiB would pass 75% of $(( mem_kb / 1024 )) MiB of RAM; running $cap" >&2
        jobs=$cap
    fi
fi
[ "$jobs" -ge 1 ] || jobs=1
mkdir -p "$dir/out"
args=(--out "$dir/out" --jobs "$jobs" --mem-max "$mem_max")
[ -n "$hours" ] && args+=(--hours "$hours")
[ -n "$disk_max" ] && args+=(--disk-max "$disk_max")
if [ -f "$dir/log" ] && [ "$(stat -c %s "$dir/log")" -gt $(( 64 << 20 )) ]; then
    mv -f "$dir/log" "$dir/log.old"
fi
echo "== start $(date "+%Y-%m-%d %H:%M")" >>"$dir/log"
if [ -n "$service" ]; then
    [ "$linger" = yes ] || echo "WARNING (--force-systemd): no lingering, so the run ends at logout" >&2
    systemctl --user reset-failed "$UNIT" 2>/dev/null
    # OOMPolicy=continue: an OOM kill inside must not stop the service (the
    # default, stop, would end the run); the driver notes it and carries on
    systemd-run --user --unit "$UNIT" --collect --quiet \
        -p MemoryMax="$mem_max" -p MemorySwapMax=0 -p OOMPolicy=continue \
        -p KillMode=mixed -p TimeoutStopSec=600 \
        -p StandardOutput=append:"$dir/log" -p StandardError=append:"$dir/log" \
        --setenv=CHELLSEY_OVERNIGHT_SCOPE=1 "$kit" "${args[@]}" || exit 1
    rm -f "$dir/run.pid"
    mode="systemd user service $UNIT" total="MemoryMax=$mem_max, no swap"
else
    echo "WARNING (--no-mem-cap): setsid/nohup, without a total memory cap" >&2
    CHELLSEY_OVERNIGHT_SCOPE=1 setsid nohup "$kit" "${args[@]}" >>"$dir/log" 2>&1 </dev/null &
    echo $! >"$dir/run.pid"
    mode="pid $(cat "$dir/run.pid") (setsid/nohup)" total="none (--no-mem-cap)"
fi
printf "mode: %s\ntotal cap: %s\nper-process cap: 4 GiB address space (each chellsey and each binary it builds)\ndisk cap: %s in out/\njobs: %s\nstarted: %s\n" \
    "$mode" "$total" "${disk_max:-5G}" "$jobs" "$(date "+%Y-%m-%d %H:%M")" >"$dir/run.conf"
echo "started: log $dir/log, summary $dir/out/SUMMARY.txt"
cat "$dir/run.conf"
'

start() {
    rsh "$(remote_vars)
$ACTIVE
$START"
}

LINGER='
user=$(id -un)
if out=$(loginctl enable-linger "$user" 2>&1); then
    echo "lingering for $user on $(hostname): $(loginctl show-user "$user" -p Linger --value)"
else
    echo "loginctl enable-linger failed: $out" >&2
    echo "run it on $(hostname) as an administrator: sudo loginctl enable-linger $user" >&2
    exit 1
fi
'

linger() {
    rsh "$LINGER"
}

STATUS='
case "$how" in
    systemd) echo "active: systemd user service $UNIT" ;;
    pid) echo "active: pid $(cat "$dir/run.pid")" ;;
    *) echo "not running" ;;
esac
if [ -f "$dir/run.conf" ]; then
    [ -n "$how" ] && echo "caps:" || echo "caps of the last run:"
    sed "s/^/  /" "$dir/run.conf"
else
    echo "caps: no run started yet"
fi
if [ "$how" = systemd ]; then
    systemctl --user show "$UNIT" -p MemoryMax -p MemoryCurrent -p MemoryPeak 2>/dev/null |
        awk -F= "{ printf \"  %s: %s\n\", \$1, \$2 ~ /^[0-9]+\$/ ? int(\$2 / 1048576) \" MiB\" : \$2 }"
fi
awk "/^MemTotal:|^MemAvailable:/ { printf \"  machine %s %d MiB\n\", \$1, \$2 / 1024 }" /proc/meminfo
if [ -d "$dir/out" ]; then
    echo "disk: out holds $(du -sh "$dir/out" 2>/dev/null | cut -f 1);" \
        "$(df -Ph "$dir/out" | awk "NR == 2 { print \$4 \" free of \" \$2 \" on \" \$6 }")"
else
    echo "disk: no out directory yet; $(df -Ph "$dir" | awk "NR == 2 { print \$4 \" free of \" \$2 \" on \" \$6 }")"
fi
'

status() {
    rsh "$(remote_vars)
$ACTIVE
$STATUS
[ -f \"\$dir/src/PUSHED_REV\" ] && echo \"pushed: \$(cat \"\$dir/src/PUSHED_REV\")\"
[ -f \"\$dir/out/SUMMARY.txt\" ] && head -n 3 \"\$dir/out/SUMMARY.txt\"
[ -f \"\$dir/log\" ] || { echo \"no log yet in \$dir\"; exit 0; }
echo \"last summary line: \$(grep -E '^\[[0-9:]{8}\] seeds' \"\$dir/log\" | tail -n 1)\"
echo \"== tail of \$dir/log\"
tail -n 15 \"\$dir/log\""
}

stop() {
    rsh "$ACTIVE
case \"\$how\" in
    systemd) echo \"stopping $UNIT (SIGTERM to the driver; waiting for its summary)\"
             systemctl --user stop $UNIT ;;
    pid) pid=\$(cat \"\$dir/run.pid\")
         echo \"stopping pid \$pid (SIGTERM; waiting up to 10 minutes for its summary)\"
         kill -TERM \"\$pid\"
         for _ in \$(seq 600); do kill -0 \"\$pid\" 2>/dev/null || break; sleep 1; done
         kill -0 \"\$pid\" 2>/dev/null && { echo 'still running: SIGKILL'; kill -KILL -- -\"\$pid\"; }
         rm -f \"\$dir/run.pid\" ;;
    *) echo 'not running' ;;
esac
[ -f \"\$dir/out/SUMMARY.txt\" ] && head -n 3 \"\$dir/out/SUMMARY.txt\""
}

# -- pull -----------------------------------------------------------------------
pull() {
    local dest="$ROOT/fuzz/findings/remote/$HOST" rdir rsync_path=()
    rdir=$(remote_dir)
    # the kit brings an rsync, in case HOST has none
    [ -n "$local" ] || rsync_path=(--rsync-path="$rdir/kit/bin/rsync")
    [ -n "$dry" ] || mkdir -p "$dest"
    run rsync -a "${rsync_path[@]}" --exclude '*.tmp' --exclude '.*.tmp' \
        "$(rsync_target "$rdir/out/SUMMARY.txt")" "$(rsync_target "$rdir/out/findings")" \
        "$(rsync_target "$rdir/log")" "$dest/" || die "rsync failed"
    say "pulled into $dest: start with SUMMARY.txt"
}

"$cmd"
