#!/usr/bin/env bash
# Run the overnight fuzzing on another machine: send it the source, let it
# build the fuzz kit itself, run it there, and fetch the findings later.
#
#   fuzz/remote.sh HOST push   [--dirty]
#   fuzz/remote.sh HOST start  [--hours H] [--jobs J] [--mem-max 10G] [--force-systemd]
#   fuzz/remote.sh HOST status
#   fuzz/remote.sh HOST stop
#   fuzz/remote.sh HOST pull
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
#   detached so it outlives the ssh session: as the systemd user service
#   `chellsey-fuzz` with MemoryMax, MemorySwapMax=0 and KillMode=mixed (stop
#   sends SIGTERM to the driver, which stops its current slice and writes
#   its summary) when HOST's user manager lingers (`loginctl enable-linger
#   USER`: without it the manager, and the run, end at logout), else with
#   setsid/nohup and a warning (no total memory cap then). --force-systemd
#   uses the service even without lingering. Refuses while a run is active.
# status: whether a run is active, its last summary line, the log's tail.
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
hours= jobs= mem_max=10G dir=chellsey-fuzz
dry= local= dirty= force_systemd=
while [ $# -gt 0 ]; do
    case "$1" in
        push|start|status|stop|pull) cmd=$1; shift ;;
        --hours) hours=$2; shift 2 ;;
        --jobs|-j) jobs=$2; shift 2 ;;
        --mem-max) mem_max=$2; shift 2 ;;
        --dir) dir=$2; shift 2 ;;
        --dirty) dirty=1; shift ;;
        --force-systemd) force_systemd=1; shift ;;
        --dry-run) dry=1; shift ;;
        --local) local=1; shift ;;
        -h|--help) usage ;;
        *) die "unknown argument $1 (see --help)" ;;
    esac
done
[ -n "$cmd" ] || die "which step? push, start, status, stop or pull (see --help)"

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
echo \"kit: \$dir/kit, chellsey $rev\"" || die "the build on $HOST failed"
}

# -- start / status / stop ----------------------------------------------------
# shared by the remote scripts: is a run active? (sets how=systemd|pid|)
ACTIVE='how=
if command -v systemctl >/dev/null && systemctl --user is-active --quiet '$UNIT' 2>/dev/null; then how=systemd
elif [ -f "$dir/run.pid" ] && kill -0 "$(cat "$dir/run.pid")" 2>/dev/null; then how=pid
fi'

start() {
    local args=()
    [ -n "$hours" ] && args+=(--hours "$hours")
    [ -n "$jobs" ] && args+=(--jobs "$jobs")
    args+=(--mem-max "$mem_max")
    rsh "$ACTIVE
kit=\"\$dir/kit/bin/chellsey-fuzz-overnight\"
[ -x \"\$kit\" ] || { echo \"no kit in \$dir: run push first\" >&2; exit 1; }
[ -z \"\$how\" ] || { echo \"a run is already active ($UNIT, \$how): status or stop it first\" >&2; exit 3; }
mkdir -p \"\$dir/out\"
echo \"== start \$(date '+%Y-%m-%d %H:%M')\" >>\"\$dir/log\"
args=(--out \"\$dir/out\" $(printf '%q ' "${args[@]}"))
linger=\$(loginctl show-user \"\$(id -un)\" -p Linger --value 2>/dev/null || true)
if command -v systemd-run >/dev/null && systemctl --user show-environment >/dev/null 2>&1 &&
    { [ \"\$linger\" = yes ] || [ -n $(q "$force_systemd") ]; }; then
    [ \"\$linger\" = yes ] || echo \"WARNING: this user's systemd manager does not linger, so the run ends\" \\
        \"at logout; \\\`loginctl enable-linger \$(id -un)\\\` keeps it\" >&2
    systemctl --user reset-failed $UNIT 2>/dev/null
    systemd-run --user --unit $UNIT --collect --quiet \\
        -p MemoryMax=$(q "$mem_max") -p MemorySwapMax=0 -p KillMode=mixed -p TimeoutStopSec=600 \\
        -p StandardOutput=append:\"\$dir/log\" -p StandardError=append:\"\$dir/log\" \\
        --setenv=CHELLSEY_OVERNIGHT_SCOPE=1 \"\$kit\" \"\${args[@]}\" || exit 1
    echo \"started: systemd user service $UNIT (MemoryMax=$mem_max), log \$dir/log, summary \$dir/out/SUMMARY.txt\"
else
    echo \"WARNING: no lingering systemd user manager (\\\`loginctl enable-linger \$(id -un)\\\` would\" \\
        \"give one that survives logout): starting with setsid/nohup, without a total memory cap\" \\
        \"(the per-process caps still apply)\" >&2
    CHELLSEY_OVERNIGHT_SCOPE=1 setsid nohup \"\$kit\" \"\${args[@]}\" >>\"\$dir/log\" 2>&1 </dev/null &
    echo \$! >\"\$dir/run.pid\"
    echo \"started: pid \$(cat \"\$dir/run.pid\"), log \$dir/log, summary \$dir/out/SUMMARY.txt\"
fi"
}

status() {
    rsh "$ACTIVE
case \"\$how\" in
    systemd) echo \"active: systemd user service $UNIT\"
             systemctl --user show $UNIT -p MemoryCurrent -p MemoryPeak -p MemoryMax 2>/dev/null | tr '\n' ' '; echo ;;
    pid) echo \"active: pid \$(cat \"\$dir/run.pid\")\" ;;
    *) echo 'not running' ;;
esac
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
