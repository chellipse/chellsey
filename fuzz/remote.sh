#!/usr/bin/env bash
# Run the overnight fuzzing on another machine from the prebuilt kit.
#
#   fuzz/remote.sh HOST push   [--rsync] [--sign-key FILE] [--no-check-sigs]
#   fuzz/remote.sh HOST start  [--hours H] [--jobs J] [--mem-max 10G] [--force-systemd]
#   fuzz/remote.sh HOST status
#   fuzz/remote.sh HOST stop
#   fuzz/remote.sh HOST pull
#
# Common options: --dir REMOTE_DIR (default chellsey-fuzz, relative to the
# remote home), --dry-run (print every command and remote script, run
# nothing), --local (HOST is this machine: remote scripts run under bash
# here instead of over ssh, and push copies nothing; for testing).
#
# On HOST, REMOTE_DIR holds: kit (a GC root for the kit's store path), out/
# (CHELLSEY_FUZZ_OUT: findings/ and cache/), log (the run's output), and
# run.pid when the run was started without systemd.
#
# push: `nix build .#fuzz-kit` here, then copy its closure into HOST's nix
#   store and register REMOTE_DIR/kit as a GC root there. HOST must have nix
#   (any install: the kit's binaries hard-code /nix/store paths, so a
#   store-less HOST cannot run them; copying store paths into a remote
#   /nix/store with plain rsync would bypass nix's database, so its GC would
#   delete them and nothing would register them; this script does neither).
#   By default `nix copy --to ssh://HOST`, which sends only the paths HOST
#   lacks. The store paths built here (chellsey, fuzz-gen, the wrappers,
#   tree-crasher-c) carry no signature HOST trusts, so HOST's nix accepts
#   them only if the ssh user is in its trusted-users, or with --sign-key
#   FILE (a secret key whose public half is in HOST's trusted-public-keys);
#   --no-check-sigs asks HOST to skip the check, which it honours only for a
#   trusted user anyway. --rsync instead exports the paths HOST lacks to one
#   file (`nix-store --export`), rsyncs it (resumable over a flaky link) and
#   imports it there; the export format carries no signatures, so that
#   import, too, needs a trusted user (or a single-user nix install).
# start: start the kit's overnight driver detached, so it outlives the ssh
#   session: as the systemd user service `chellsey-fuzz` with MemoryMax,
#   MemorySwapMax=0, KillMode=mixed (stop sends SIGTERM to the driver, which
#   stops its current slice and writes the summary) when HOST's user manager
#   lingers (`loginctl enable-linger`; without it the manager, and the run,
#   end at logout), else with setsid/nohup and a warning (no total memory
#   cap then). --force-systemd uses the service even without lingering.
#   Refuses to start while a run is active.
# status: whether a run is active, its last summary line, the log's tail.
# stop: SIGTERM and wait for the summary (up to 10 minutes, then SIGKILL).
# pull: rsync REMOTE_DIR/out/findings and the log into
#   fuzz/findings/remote/HOST/ (gitignored); the cache stays on HOST.

set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
UNIT=chellsey-fuzz

usage() { sed -n '2,/^$/s/^# \{0,1\}//p' "$0"; exit "${1:-0}"; }
die() { echo "remote.sh: $*" >&2; exit 1; }
say() { echo "remote.sh: $*" >&2; }

[ $# -ge 1 ] || usage 2
case "$1" in -h|--help) usage ;; esac
HOST=$1
shift
cmd=
hours= jobs= mem_max=10G dir=chellsey-fuzz
dry= local= use_rsync= sign_key= no_check_sigs= force_systemd=
while [ $# -gt 0 ]; do
    case "$1" in
        push|start|status|stop|pull) cmd=$1; shift ;;
        --hours) hours=$2; shift 2 ;;
        --jobs|-j) jobs=$2; shift 2 ;;
        --mem-max) mem_max=$2; shift 2 ;;
        --dir) dir=$2; shift 2 ;;
        --rsync) use_rsync=1; shift ;;
        --sign-key) sign_key=$2; shift 2 ;;
        --no-check-sigs) no_check_sigs=1; shift ;;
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

# -- push ---------------------------------------------------------------------
push() {
    [ -n "$dry" ] || mkdir -p "$ROOT/fuzz/cache/remote"
    local link="$ROOT/fuzz/cache/remote/fuzz-kit" kit
    run nix build "$ROOT#fuzz-kit" --out-link "$link" || die "nix build failed"
    if [ -n "$dry" ]; then
        kit='/nix/store/<hash>-chellsey-fuzz-kit'
    else
        kit=$(readlink -f "$link")
        say "kit: $kit ($(nix path-info -Sh "$kit" | awk '{print $2, $3}') closure)"
    fi
    if [ -n "$local" ]; then
        say "--local: HOST's store is this one, nothing to copy; registering the GC root"
        rsh "nix-store --realise $(q "$kit") --add-root \"\$dir/kit\" >/dev/null && echo \"kit: \$dir/kit\""
        return
    fi
    # where HOST's nix is (a non-interactive ssh shell may not have it on PATH)
    local rns
    rns=$(rsh 'for p in "$(command -v nix-store)" ~/.nix-profile/bin/nix-store \
            /nix/var/nix/profiles/default/bin/nix-store /run/current-system/sw/bin/nix-store; do
        [ -n "$p" ] && [ -x "$p" ] && { echo "$p"; exit 0; }
    done; exit 1')
    if [ -z "$dry" ] && [ -z "$rns" ]; then
        die "$HOST has no nix-store (looked on PATH, ~/.nix-profile, /nix/var/nix/profiles/default," \
            "/run/current-system): install nix there first; the kit's binaries need /nix/store (see --help)"
    fi
    rns=${rns:-/path/to/nix-store}
    say "$HOST has nix: $rns"
    if [ -n "$sign_key" ]; then
        say "signing the closure with $sign_key"
        run nix store sign --key-file "$sign_key" --recursive "$kit" || die "signing failed"
    fi
    if [ -n "$use_rsync" ]; then
        local paths missing
        paths=$([ -n "$dry" ] || nix-store -qR "$kit")
        missing=$(rsh "$(q "$rns") --check-validity --print-invalid $(echo $paths)")
        say "--rsync: $(echo "$missing" | grep -c . || true) of $(echo "$paths" | grep -c . || true) closure paths missing on $HOST; exporting those"
        local file="$ROOT/fuzz/cache/remote/kit.closure"
        if [ -z "$dry" ] && [ -n "$missing" ]; then
            nix-store --export $missing >"$file" || die "export failed"
        else
            echo "+ nix-store --export <missing paths> > $file" >&2
        fi
        rsh 'command -v rsync >/dev/null' || [ -n "$dry" ] || die "$HOST has no rsync on PATH: use plain push (nix copy)"
        if [ -n "$missing" ] || [ -n "$dry" ]; then
            local rdir
            rdir=$(rsh 'echo "$dir"')
            run rsync --partial --progress "$file" "$HOST:${rdir:-$dir}/kit.closure" || die "rsync failed"
            rsh "$(q "$rns") --import <\"\$dir/kit.closure\" >/dev/null && rm \"\$dir/kit.closure\"" ||
                die "import failed on $HOST: the export format has no signatures, so its nix must trust this user"
        fi
    else
        say "copying with nix copy (only the paths $HOST lacks)"
        run nix copy ${no_check_sigs:+--no-check-sigs} --to "ssh://$HOST?remote-program=$rns" "$kit" ||
            die "nix copy failed. If $HOST rejected unsigned paths: add your ssh user to its" \
                "trusted-users, or pass --sign-key FILE with a key it trusts, or try --no-check-sigs"
    fi
    rsh "$(q "$rns") --realise $(q "$kit") --add-root \"\$dir/kit\" >/dev/null && echo \"kit on $HOST: \$dir/kit\"" ||
        die "could not register the GC root on $HOST"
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
linger=\$(loginctl show-user \"\$(id -un)\" -p Linger --value 2>/dev/null || true)
if command -v systemd-run >/dev/null && systemctl --user show-environment >/dev/null 2>&1 &&
    { [ \"\$linger\" = yes ] || [ -n $(q "$force_systemd") ]; }; then
    [ \"\$linger\" = yes ] || echo \"WARNING: this user's systemd manager does not linger: the run ends at logout\" >&2
    systemctl --user reset-failed $UNIT 2>/dev/null
    systemd-run --user --unit $UNIT --collect --quiet \\
        -p MemoryMax=$(q "$mem_max") -p MemorySwapMax=0 -p KillMode=mixed -p TimeoutStopSec=600 \\
        -p StandardOutput=append:\"\$dir/log\" -p StandardError=append:\"\$dir/log\" \\
        --setenv=CHELLSEY_OVERNIGHT_SCOPE=1 --setenv=CHELLSEY_FUZZ_OUT=\"\$dir/out\" \\
        \"\$kit\" $(printf '%q ' "${args[@]}") || exit 1
    echo \"started: systemd user service $UNIT (MemoryMax=$mem_max), log \$dir/log\"
else
    echo \"WARNING: no lingering systemd user manager here (loginctl enable-linger \$(id -un) would give\" \\
        \"one): starting with setsid/nohup, without a total memory cap (per-process caps still apply)\" >&2
    CHELLSEY_OVERNIGHT_SCOPE=1 CHELLSEY_FUZZ_OUT=\"\$dir/out\" setsid nohup \"\$kit\" $(printf '%q ' "${args[@]}") \\
        >>\"\$dir/log\" 2>&1 </dev/null &
    echo \$! >\"\$dir/run.pid\"
    echo \"started: pid \$(cat \"\$dir/run.pid\"), log \$dir/log\"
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
[ -f \"\$dir/log\" ] || { echo \"no log yet in \$dir\"; exit 0; }
echo \"last summary: \$(grep -E '^\[[0-9:]{8}\] seeds' \"\$dir/log\" | tail -n 1)\"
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
[ -f \"\$dir/log\" ] && tail -n 8 \"\$dir/log\""
}

# -- pull -----------------------------------------------------------------------
pull() {
    local dest="$ROOT/fuzz/findings/remote/$HOST" rdir src
    rdir=$(rsh 'echo "$dir"')
    rdir=${rdir:-"~/$dir"}
    [ -n "$dry" ] || mkdir -p "$dest"
    if [ -n "$local" ]; then
        src=$rdir
        run rsync -a --exclude '.*.tmp' "$src/out/findings/" "$dest/findings/"
        run rsync -a "$src/log" "$dest/log"
    else
        # HOST may lack rsync; the kit brings one
        run rsync -a --rsync-path="$rdir/kit/bin/rsync" --exclude '.*.tmp' \
            "$HOST:$rdir/out/findings/" "$dest/findings/"
        run rsync -a --rsync-path="$rdir/kit/bin/rsync" "$HOST:$rdir/log" "$dest/log"
    fi
    say "pulled into $dest (csmith: findings/csmith/summary.json)"
}

"$cmd"
