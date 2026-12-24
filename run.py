#!/usr/bin/env python3
"""Differential test runner: compile <file.c> both with gcc (the reference)
and with this compiler, run both, and compare exit status + stdout + stderr.

Every stage echoes the exact command it runs and streams that command's
output, followed by a green SUCCESS / red FAILURE status line — so when a
stage breaks (especially our own compiler), its diagnostics are right there.

The reference is *unwrapped* gcc — no NixOS cc-wrapper flag injection. The
dev shell exports REFCC / REFCC_FLAGS (see flake.nix): REFCC_FLAGS only
teaches the unwrapped compiler where glibc and mold live; every other
setting the reference runs with is chosen right here.

A file whose first line is a `// error: <text>` or `// tbd: <text>` header is
a *diagnostic* file instead: one or more programs our compiler must reject,
separated by `// ---` lines, each headed by its own expectation. Every case
must be rejected with a diagnostic containing <text> (a panic or internal
error never counts), and gcc cross-checks the label:
  error:  ISO C rejects it — so must `gcc -std=c23 -pedantic-errors`
  tbd:    valid GNU C we don't support yet — so plain gcc must accept it
A `tbd:` case that starts compiling has graduated: move it to a positive test.

A `// std: <mode>` line among a test's leading `//` comment lines (a whole
file's, or one diagnostic case's) passes `-std=<mode>` to gcc and to our
compiler alike; an `error:` case is then cross-checked with
`gcc -std=<mode> -pedantic-errors`, a `tbd:` case with `gcc -std=<mode>`.
Without one, both compilers run at their default (gnu23).
A runnable file may also use `// flags: <flags>` to pass flags to both compilers.

`run.py --matrix <file.c>` is the worker behind `run_tests.py --matrix`: it
prints one JSON record of the file's verdicts under every `-std=` mode with
gcc, clang (REFCLANG / REFCLANG_FLAGS, set up like gcc) and our compiler —
see `matrix()` — and passes judgement on none of them; it exits 0 unless
misused.

`run.py --self-diff=<flags> <file.c>` compares a plain build and a build
with the supplied flags, skipping diagnostic files. Only chellsey compiles
the source, and both binaries use the ordinary run timeout.

Exit codes are distinct per failure stage so callers can tell what broke:
  0  OK (match)
  1  usage error
  2  reference (gcc) failed to compile the source
  3  our compiler failed to produce the .o
  4  linking our .o failed
  5  behavioural mismatch (status/stdout/stderr differ)
  6  a diagnostic case's expectation failed
  7  the test itself has undefined behavior: UBSan/ASan reported the
     reference (built at -O2 with them, run with only our sanitizer options)
  8  the -O0 and the -O2 sanitized references behave differently without a
     sanitizer report — undefined or unstable behavior, not a usable reference
  9  diagnostic file skipped by --self-diff
  10 reference (gcc) timed out even after retry
"""

import base64
import difflib
import hashlib
import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
with (ROOT / "Cargo.toml").open("rb") as manifest:
    CRATE_NAME = tomllib.load(manifest)["package"]["name"]

# TIMEOUT_SCALE stretches both limits for runs on a loaded machine
TIMEOUT_SCALE = float(os.environ.get("TIMEOUT_SCALE", "1"))
TIMEOUT = 5 * TIMEOUT_SCALE  # seconds each compiled binary gets to run
STAGE_TIMEOUT = 10 * TIMEOUT_SCALE  # seconds each compile/link gets: a hung compiler fails
REF_RETRY_TIMEOUT = 3 * STAGE_TIMEOUT  # longer limit when retrying a timed-out reference stage
REF_RUN_RETRY_TIMEOUT = 3 * TIMEOUT  # longer limit when retrying a timed-out reference run

# Bump when the reference compile/run/screen recipe changes.
REF_CACHE_VERSION = "1"
REF_CACHE_DIR = Path(os.environ.get("REF_CACHE_DIR") or (ROOT / "target" / "ref-cache"))
REF_TIMEOUT_EXIT = 10

# Appended to every link that gcc or clang drives: an atomic object whose
# size is not 1, 2, 4 or 8 bytes calls libatomic (ours links it itself
# when it drives the link). As-needed, so other programs don't depend on it.
LIBATOMIC = ["-Wl,--push-state,--as-needed", "-latomic", "-Wl,--pop-state"]

# Likewise libm, for the tests that call <math.h>/<fenv.h> library
# functions (the fenv exception flags live there, not in libc).
LIBM = ["-Wl,--push-state,--as-needed", "-lm", "-Wl,--pop-state"]

# Invoked outside the dev shell (no REFCC in the environment)? Re-enter it.
if "REFCC" not in os.environ:
    me = Path(__file__).resolve()
    os.execvp("nix", ["nix", "develop", str(me.parent), "--command", str(me), *sys.argv[1:]])

COLOR = sys.stdout.isatty() and "NO_COLOR" not in os.environ
C_HDR, C_OK, C_BAD, C_OFF = (
    ("\033[1;34m", "\033[1;32m", "\033[1;31m", "\033[0m") if COLOR else ("",) * 4
)


def hdr(msg):
    print(f"{C_HDR}==> {msg}{C_OFF}")


def ok(msg):
    print(f"{C_OK}SUCCESS{C_OFF} {msg}")


def bad(msg):
    print(f"{C_BAD}FAILURE{C_OFF} {msg}")


def show(data: bytes, indent: str = "  "):
    """Print captured output, indented, if non-empty."""
    if data:
        for line in data.decode(errors="replace").splitlines():
            print(indent + line)


def run_bounded(cmd: list[str], timeout: float = STAGE_TIMEOUT, **pipes) -> subprocess.CompletedProcess:
    """`subprocess.run` with `timeout`. On a timeout the whole process
    group is killed — the compiler may sit under `cargo run`, which a plain
    kill would orphan still spinning — and `returncode` is None."""
    p = subprocess.Popen(cmd, start_new_session=True, **pipes)
    try:
        out, err = p.communicate(timeout=timeout)
        return subprocess.CompletedProcess(cmd, p.returncode, out, err)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        out, err = p.communicate()
        return subprocess.CompletedProcess(cmd, None, out, err)


def run_ref_bounded(cmd: list[str], desc: str | None = None, **pipes) -> subprocess.CompletedProcess:
    """Run a reference-compiler command with STAGE_TIMEOUT, retrying once with
    REF_RETRY_TIMEOUT if it times out under machine load."""
    p = run_bounded(cmd, timeout=STAGE_TIMEOUT, **pipes)
    if p.returncode is None:
        if desc is not None:
            print(f"  {desc} timed out after {STAGE_TIMEOUT}s; retrying with {REF_RETRY_TIMEOUT}s limit")
        p = run_bounded(cmd, timeout=REF_RETRY_TIMEOUT, **pipes)
    return p


def ref_cache_enabled(bypass: bool = False) -> bool:
    return (
        not bypass
        and not os.environ.get("CHELLSEY_FUZZ_KIT")
        and os.environ.get("NO_REF_CACHE", "") in ("", "0")
    )


def toolchain_fingerprint(cc: str, version_env: str | None = None) -> dict:
    real = os.path.realpath(cc)
    st = os.stat(real) if os.path.exists(real) else None
    version = os.environ.get(version_env) if version_env else None
    if version is None:
        version = subprocess.run([cc, "--version"], capture_output=True, text=True).stdout
    return {"cc": cc, "real": real, "stat": [st.st_size, st.st_mtime_ns] if st else None, "version": version}


LOCAL_REF_RE = re.compile(r'"([^"\n]+)"|<([^>\n]+)>')


def collect_local_deps(src: Path) -> list[tuple[str, bytes | None]]:
    """Collect local headers and `#embed` resources `src` may depend on,
    sorted by normalized path, so editing any local input invalidates cache."""
    src_real, cwd, tests_dir = src.resolve(), Path.cwd().resolve(), (ROOT / "c_test_files").resolve()
    deps: dict[Path, bytes | None] = {}
    missing, visited, queue = set(), {src_real}, [src_real]

    def add_dep(p: Path):
        if p not in visited:
            visited.add(p)
            queue.append(p)
            deps[p] = p.read_bytes() if p.is_file() else None

    if src_real.is_relative_to(tests_dir):
        for root, dirs, files in os.walk(src_real.parent):
            dirs.sort()
            for fname in sorted(files):
                if not fname.endswith(".c"):
                    add_dep((Path(root) / fname).resolve())

    while queue:
        cur = queue.pop()
        raw = cur.read_bytes() if cur.is_file() else b"\x00"
        if b"\x00" in raw:
            continue
        for m in LOCAL_REF_RE.finditer(raw.decode("utf-8", errors="ignore")):
            ref = m.group(1) or m.group(2)
            if not ref or ref.startswith("/"):
                continue
            found = next(((b / ref).resolve() for b in (cur.parent, cwd) if (b / ref).is_file()), None)
            if found is not None:
                add_dep(found)
            elif m.group(1) is not None and ("/" in ref or "." in ref):
                missing.add(ref)

    norm = lambda p: p.relative_to(ROOT).as_posix() if p.is_relative_to(ROOT) else p.as_posix()
    return [(norm(p), deps[p]) for p in sorted(deps)] + [(f"missing:{r}", None) for r in sorted(missing)]


def ref_cache_key(kind: str, src: Path, src_bytes: bytes, meta: dict) -> str:
    h, src_r = hashlib.sha256(), src.resolve()
    norm_src = src_r.relative_to(ROOT).as_posix() if src_r.is_relative_to(ROOT) else src_r.as_posix()
    h.update(json.dumps({"v": REF_CACHE_VERSION, "kind": kind, "src": norm_src, "meta": meta}, sort_keys=True).encode())
    h.update(b"\x00" + src_bytes)
    for label, data in collect_local_deps(src):
        h.update(b"\x00dep:" + label.encode() + b"\x00")
        if data is not None:
            h.update(f"{len(data)}:".encode() + data)
    return h.hexdigest()


def cache_get(key: str, enabled: bool) -> dict | None:
    if not enabled:
        return None
    try:
        return json.loads((REF_CACHE_DIR / key[:2] / f"{key}.json").read_text())
    except (OSError, json.JSONDecodeError):
        return None


def cache_put(key: str, data: dict, enabled: bool) -> None:
    if not enabled:
        return
    sub = REF_CACHE_DIR / key[:2]
    try:
        sub.mkdir(parents=True, exist_ok=True)
        tmp = sub / f".tmp.{key}.{os.getpid()}.{time.monotonic_ns()}"
        tmp.write_text(json.dumps(data))
        os.replace(tmp, sub / f"{key}.json")
    except OSError:
        pass


b64e = lambda data: base64.b64encode(data).decode("ascii")
b64d = lambda text: base64.b64decode(text.encode("ascii"))


def stage(fail_code: int, desc: str, cmd: list[str]):
    """Run one stage: echo the command, show its interleaved stdout+stderr,
    then a status line. Exits the script with `fail_code` on failure."""
    hdr(desc)
    print("  $ " + shlex.join(cmd))
    p = run_bounded(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    show(p.stdout)
    if p.returncode is None:
        bad(f"{desc} (timeout after {STAGE_TIMEOUT}s)")
        sys.exit(fail_code)
    if p.returncode != 0:
        bad(desc)
        sys.exit(fail_code)
    ok(desc)


def ref_stage(desc: str, cmd: list[str]) -> tuple[str, bytes]:
    """Run one reference compile stage with a retry on timeout. Returns
    ("ok", out), ("fail", out), or ("timeout", out)."""
    hdr(desc)
    print("  $ " + shlex.join(cmd))
    p = run_ref_bounded(cmd, desc=desc, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    show(p.stdout)
    if p.returncode is None:
        bad(f"{desc} (reference timeout after {STAGE_TIMEOUT}s + {REF_RETRY_TIMEOUT}s)")
        return "timeout", p.stdout
    if p.returncode != 0:
        bad(desc)
        return "fail", p.stdout
    ok(desc)
    return "ok", p.stdout


def execute(path: Path, env=None, *, limit_memory=False, timeout: float = TIMEOUT):
    """Run a compiled binary silently; return (status, stdout, stderr).
    `status` is an exit code, or a descriptive string for signals/timeouts."""
    cmd = [str(path)]
    if limit_memory:
        cmd = ["sh", "-c", 'ulimit -v 4194304 && exec "$1"', "run-binary", str(path)]
    try:
        p = subprocess.run(
            cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout, env=env
        )
        st = p.returncode if p.returncode >= 0 else f"signal {-p.returncode}"
        return st, p.stdout, p.stderr
    except subprocess.TimeoutExpired as e:
        return f"timeout after {timeout}s", e.stdout or b"", e.stderr or b""


def run_binary(name: str, path: Path, env=None, *, limit_memory=False, retry_timeout: float | None = None):
    """Run a compiled binary; report and return (status, stdout, stderr)."""
    st, out, err = execute(path, env, limit_memory=limit_memory)
    if retry_timeout is not None and isinstance(st, str) and st.startswith("timeout after "):
        print(f"  {name} timed out after {TIMEOUT}s; retrying with {retry_timeout}s limit")
        st, out, err = execute(path, env, limit_memory=limit_memory, timeout=retry_timeout)
    print(f"  {name}: exit={st}")
    if out:
        print(f"  {name} stdout:")
        show(out, "    ")
    if err:
        print(f"  {name} stderr:")
        show(err, "    ")
    return st, out, err


def show_diff(label: str, ref: bytes, ours: bytes, ref_name: str, our_name: str):
    bad(f"{label} differs:")
    lines = difflib.unified_diff(
        ref.decode(errors="replace").splitlines(),
        ours.decode(errors="replace").splitlines(),
        fromfile=f"{ref_name} {label}",
        tofile=f"{our_name} {label}",
        lineterm="",
    )
    for line in lines:
        print("  " + line)


def compare_runs(ref, ours, ref_name="ref", our_name=CRATE_NAME) -> int:
    hdr("compare behaviour")
    match = True
    if ref[0] != ours[0]:
        bad(f"exit status: {ref_name}={ref[0]} {our_name}={ours[0]}")
        match = False
    for label, left, right in zip(("stdout", "stderr"), ref[1:], ours[1:]):
        if left != right:
            show_diff(label, left, right, ref_name, our_name)
            match = False
    if not match:
        return 5
    ok("behaviour matches (exit status, stdout, stderr)")
    return 0


def self_diff(src: Path, std: list[str], compiler: list[str], flags: list[str]) -> int:
    with tempfile.TemporaryDirectory() as tmp:
        plain, flagged = Path(tmp) / "plain", Path(tmp) / "flagged"
        for name, extra, binary in (("plain", [], plain), ("flagged", flags, flagged)):
            stage(3, f"{name} build", [*compiler, *extra, *std, str(src), "-lm", "-o", str(binary)])
            if not binary.is_file():
                bad(f"{name} build succeeded but produced no executable")
                return 3
        hdr("run both binaries")
        baseline = run_binary("plain", plain, limit_memory=True)
        result = run_binary("flagged", flagged, limit_memory=True)
    return compare_runs(baseline, result, "plain", "flagged")


def screen_env() -> dict[str, str]:
    """The environment a sanitized reference runs in. Its sanitizer settings
    are ours alone: inherited options (verbosity, leak checks, ...) could add
    output or failures of their own. A leak is not undefined behavior."""
    env = {k: v for k, v in os.environ.items() if not k.endswith("SAN_OPTIONS")}
    env["ASAN_OPTIONS"] = "detect_leaks=0"
    return env


def exit_desc(code: int) -> str:
    """A process's return code, phrased for a report."""
    return f"signal {-code}" if code < 0 else f"exit {code}"


CASE_HEADER = re.compile(r"// (error|tbd): (.+)")
STD_HEADER = re.compile(r"// std: (\S+)[ \t]*$")
FLAGS_HEADER = re.compile(r"// flags: (.+)")
LINKER_HEADER = re.compile(r"// linker: (bfd|mold)")
# A UBSan report line, or an ASan (and kin) error banner.
SANITIZER_REPORT = re.compile(r"^\S+:\d+:\d+: runtime error: |^==\d+==ERROR: \w+Sanitizer", re.M)
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def std_flags(text: str) -> list[str]:
    """`-std=<mode>` from a `// std: <mode>` line among the leading `//`
    comment lines of `text`, or [] to keep both compilers' defaults."""
    for line in text.lstrip("\n").splitlines():
        if not line.startswith("//"):
            break
        if m := STD_HEADER.match(line):
            return [f"-std={m[1]}"]
    return []


def program_flags(text: str) -> list[str]:
    """Extra flags shared by both compilers for a runnable program."""
    for line in text.lstrip("\n").splitlines():
        if not line.startswith("//"):
            break
        if m := FLAGS_HEADER.fullmatch(line):
            return shlex.split(m[1])
    return []


def program_linker(text: str) -> str:
    for line in text.lstrip("\n").splitlines():
        if not line.startswith("//"):
            break
        if m := LINKER_HEADER.fullmatch(line):
            return f"-fuse-ld={m[1]}"
    return "-fuse-ld=mold"


def diagnostic_cases(text: str):
    """Split a diagnostic file into (kind, expected text, program) cases, or
    return None if `text` isn't one (its first line is no case header)."""
    if not CASE_HEADER.match(text.split("\n", 1)[0]):
        return None
    cases = []
    for chunk in re.split(r"^// ---[ \t]*\n", text, flags=re.M):
        m = CASE_HEADER.match(chunk.lstrip("\n").split("\n", 1)[0])
        if m is None:
            raise ValueError(f"case {len(cases) + 1} has no `// error:`/`// tbd:` header")
        cases.append((m[1], m[2].strip(), chunk))
    return cases


def first_code_line(program: str) -> str:
    """A diagnostic case's first line past its headers, to name it by."""
    lines = program.lstrip("\n").splitlines()[1:]
    return next((ln for ln in lines if ln.strip() and not STD_HEADER.match(ln)), "")


def check_diagnostics(
    src: Path, src_bytes: bytes, cases, our_cmd, refcc, refcc_flags, use_cache: bool
) -> int:
    """Check every case of a diagnostic file; report each, then a summary."""
    cache_key = ref_cache_key(
        "diagnostics",
        src,
        src_bytes,
        {
            "toolchain": toolchain_fingerprint(refcc, "REFCC_VERSION"),
            "refcc_flags": refcc_flags,
        },
    )
    cached = cache_get(cache_key, use_cache)
    cached_refs = cached.get("refs") if isinstance(cached, dict) else None
    if not isinstance(cached_refs, list) or len(cached_refs) != len(cases):
        cached_refs = None

    failures = 0
    fresh_refs = []
    with tempfile.TemporaryDirectory() as tmp:
        for i, (kind, want, program) in enumerate(cases, 1):
            case = Path(tmp) / f"case{i}.c"
            case.write_text(program)
            std = std_flags(program)
            extra = program_flags(program)
            hdr(f"case {i} ({kind}: {want})" + (f" [{std[0]}]" if std else ""))
            print(f"  {first_code_line(program)}")
            problems = []

            ours = run_bounded(
                [*our_cmd, *std, *extra, str(case), "-o", str(Path(tmp) / "case.o")],
                stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
            )
            # A rejection is exactly exit status 1 — what the driver returns
            # after reporting a diagnostic. Anything else (a panic's 101, a
            # signal) is a crash, whatever its stderr happens to contain.
            diag = ANSI.sub("", ours.stderr.decode(errors="replace"))
            if ours.returncode is None:
                problems.append(f"{CRATE_NAME} hung (timeout after {STAGE_TIMEOUT}s)")
            elif ours.returncode == 0:
                problems.append(f"{CRATE_NAME} accepted it")
            elif ours.returncode != 1:
                problems.append(f"{CRATE_NAME} crashed ({exit_desc(ours.returncode)})")
            elif re.search(r"panicked|internal:|internal compiler error", diag):
                problems.append(f"{CRATE_NAME} failed internally")
            elif want not in diag:
                problems.append(f"{CRATE_NAME}'s diagnostic lacks the expected text")

            # the label's cross-check: an `error:` is invalid ISO C, a `tbd:`
            # valid GNU C (the dialect the differential suite runs), each in
            # the case's mode. gcc too rejects with exactly 1; e.g. its ICEs
            # exit 4.
            if cached_refs is not None:
                ref_rc, ref_err = cached_refs[i - 1]["rc"], b64d(cached_refs[i - 1]["err"])
            else:
                flags = [*(std or ["-std=c23"]), "-pedantic-errors"] if kind == "error" else std
                ref = run_ref_bounded(
                    [refcc, *refcc_flags, *flags, *extra, "-fsyntax-only", str(case)],
                    desc=f"gcc cross-check case {i}",
                    stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                )
                ref_rc, ref_err = ref.returncode, ref.stderr
                if ref_rc is None:
                    bad(f"gcc cross-check timed out after {STAGE_TIMEOUT}s + {REF_RETRY_TIMEOUT}s")
                    return REF_TIMEOUT_EXIT
                fresh_refs.append({"rc": ref_rc, "err": b64e(ref_err)})

            if ref_rc not in (0, 1):
                problems.append(f"gcc crashed ({exit_desc(ref_rc)})")
            elif kind == "error" and ref_rc == 0:
                problems.append("gcc -pedantic-errors accepts it: not an `error:` case")
            elif kind == "tbd" and ref_rc == 1:
                problems.append("gcc rejects it: not a `tbd:` case")

            if problems:
                failures += 1
                for p in problems:
                    bad(p)
                show(diag.encode(), "    ")
                if ref_rc != 0 and kind == "tbd" or ref_rc not in (0, 1):
                    show(ref_err, "    gcc: ")
            else:
                ok(diag.splitlines()[0] if diag else "rejected")

    if cached_refs is None and len(fresh_refs) == len(cases):
        cache_put(cache_key, {"refs": fresh_refs}, use_cache)

    hdr("summary")
    if failures:
        bad(f"{failures} of {len(cases)} cases failed in {src}")
        return 6
    ok(f"all {len(cases)} cases rejected as expected")
    return 0


MODES = ("c11", "c17", "c23", "gnu11", "gnu17", "gnu23")
OUTPUT_CAP = 4096  # bytes of a run's stdout/stderr kept in a matrix record
# Exit 1 with one of these in the diagnostics is a compiler failing
# internally, not rejecting the program.
CRASH_TEXT = re.compile(
    r"panicked|internal:|internal compiler error|PLEASE submit a bug report|"
    r"frontend command failed"
)


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def compile_outcome(p: subprocess.CompletedProcess) -> tuple[str, str | None]:
    """A compile as accept / reject / crash / timeout, plus its first error
    line. Like a diagnostic case, a rejection is exactly exit status 1."""
    diag = ANSI.sub("", p.stderr.decode(errors="replace"))
    lines = diag.splitlines()
    first = next((ln for ln in lines if "error" in ln), lines[0] if lines else None)
    if p.returncode is None:
        return "timeout", first
    if p.returncode == 0:
        return "accept", None
    if p.returncode == 1 and not CRASH_TEXT.search(diag):
        return "reject", first
    return "crash", first or exit_desc(p.returncode)


def run_cell(run) -> dict:
    """A matrix cell for a program that compiled and ran. Its verdict, the
    string compared across compilers, is the status plus a hash of each
    non-empty output stream; the (capped) streams themselves ride along."""
    st, out, err = run
    verdict = f"exit {st}" if isinstance(st, int) else st
    for tag, data in (("out", out), ("err", err)):
        if data:
            verdict += f" {tag}#{hashlib.sha256(data).hexdigest()[:8]}"
    return {
        "verdict": verdict,
        "status": st,
        "stdout": out[:OUTPUT_CAP].decode(errors="replace"),
        "stderr": err[:OUTPUT_CAP].decode(errors="replace"),
    }


class Matrix:
    """One file's cells for `--matrix`: per mode, per compiler (gcc, clang,
    ours), a verdict plus details. Work is reused across modes: most tests
    compile to the same bytes in every mode (no -g, so the -std= flag leaves
    no trace), so a binary identical to one already run isn't run again,
    a reference whose -O0 binary that compiler already screened in another
    mode shares that screen verdict instead of a fresh sanitized build, and
    an object of ours identical to an earlier one isn't relinked."""

    def __init__(self, tmp: Path, src: Path, our_cmd: list[str]):
        self.tmp = tmp
        self.our_cmd = our_cmd
        # diagnostics name files by bare name: no temp or checkout paths
        self.prefixes = [f"{d}/".encode() for d in (tmp, src.resolve().parent)]
        self.refs = {
            "gcc": (os.environ["REFCC"], shlex.split(os.environ["REFCC_FLAGS"])),
            "clang": (os.environ["REFCLANG"], shlex.split(os.environ["REFCLANG_FLAGS"])),
        }
        self.runs = {}  # (binary digest, sanitized?) -> (status, stdout, stderr)
        self.screens = {}  # (compiler, -O0 binary digest) -> screen verdict
        self.linked = {}  # our object's digest and linker -> its cell
        self.dirs = 0

    def fresh(self, name: str) -> Path:
        self.dirs += 1
        d = self.tmp / f"{self.dirs}-{name}"
        d.mkdir()
        return d

    def compile(self, cmd: list[str], *, retry_ref: bool = False):
        p = (
            run_ref_bounded(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
            if retry_ref
            else run_bounded(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        )
        for prefix in self.prefixes:
            p.stderr = p.stderr.replace(prefix, b"")
        return p

    def run(self, binary: Path, sanitized: bool = False, limit_memory: bool = False):
        key = (digest(binary), sanitized, limit_memory)
        if key not in self.runs:
            self.runs[key] = execute(binary, screen_env() if sanitized else None, limit_memory=limit_memory)
        return self.runs[key]

    def program(self, src: Path, mode: str) -> dict:
        """Compile and run `src` in `mode` with every compiler. The references
        build and run as in the default run, minus -g; ours links as there."""
        std = f"-std={mode}"
        text = src.read_text(errors="replace")
        extra = program_flags(text)
        linker = program_linker(text)
        cells = {}
        for name, (cc, flags) in self.refs.items():
            d = self.fresh(name)
            built = [cc, *flags, std, linker, str(src), *LIBATOMIC, *LIBM]
            outcome, diag = compile_outcome(
                self.compile([*built, "-O0", *extra, "-o", str(d / "prog")], retry_ref=True)
            )
            if outcome != "accept":
                cells[name] = {"verdict": outcome, "diag": diag}
                continue
            run = self.run(d / "prog")
            key = (name, digest(d / "prog"))
            if key not in self.screens:
                self.screens[key] = self.screen([*built, "-O2", *extra], d / "screen", run)
            cells[name] = {**run_cell(run), "screen": self.screens[key]}

        d = self.fresh(CRATE_NAME)
        obj = d / "prog.o"
        outcome, diag = compile_outcome(self.compile([*self.our_cmd, std, *extra, str(src), "-o", str(obj)]))
        if outcome != "accept":
            cells[CRATE_NAME] = {"verdict": outcome, "diag": diag}
        elif not obj.is_file():
            cells[CRATE_NAME] = {"verdict": "no object", "diag": None}
        else:
            key = (digest(obj), linker)
            if key not in self.linked:
                refcc, flags = self.refs["gcc"]
                link = [refcc, *flags, linker, str(obj), *LIBATOMIC, *LIBM]
                p = self.compile([*link, "-o", str(d / "prog")])
                self.linked[key] = (
                    run_cell(self.run(d / "prog", limit_memory=True)) if p.returncode == 0
                    else {"verdict": "link failure", "diag": compile_outcome(p)[1]}
                )
            cells[CRATE_NAME] = self.linked[key]
        return cells

    def screen(self, build: list[str], out: Path, run) -> str:
        """The default run's UB screen for one reference: "clean", or "ub:
        <report>" (UBSan/ASan fired), "unstable" (-O2 sanitized and -O0
        behave differently), "unscreened" (no sanitized build)."""
        sanitize = ["-fsanitize=undefined,address", "-fno-sanitize-recover=all"]
        p = self.compile([*build, *sanitize, "-o", str(out)], retry_ref=True)
        if p.returncode != 0:
            return f"unscreened: sanitized build {compile_outcome(p)[0]}"
        screened = self.run(out, sanitized=True)
        stderr = screened[2].decode(errors="replace")
        if m := SANITIZER_REPORT.search(stderr):
            return "ub: " + stderr[m.start():].split("\n", 1)[0]
        return "clean" if screened == run else "unstable"

    def case(self, path: Path, kind: str, want: str, mode: str) -> dict:
        """Accept/reject one diagnostic case in `mode` with every compiler.
        The references check its label as the default run does with gcc: an
        `error:` case under -pedantic-errors, a `tbd:` case plain."""
        std = f"-std={mode}"
        pedantic = ["-pedantic-errors"] if kind == "error" else []
        extra = program_flags(path.read_text())
        cells = {}
        for name, (cc, flags) in self.refs.items():
            p = self.compile(
                [cc, *flags, std, *pedantic, *extra, "-fsyntax-only", str(path)], retry_ref=True
            )
            outcome, diag = compile_outcome(p)
            cells[name] = {"verdict": outcome, "diag": diag}
        obj = self.fresh(CRATE_NAME) / "case.o"
        p = self.compile([*self.our_cmd, std, *extra, str(path), "-o", str(obj)])
        outcome, diag = compile_outcome(p)
        expected = want in ANSI.sub("", p.stderr.decode(errors="replace"))
        cells[CRATE_NAME] = {"verdict": outcome, "diag": diag, "expected_text": expected}
        return cells


def matrix(src: Path, cases, our_cmd: list[str]) -> dict:
    """`--matrix`'s record for one file: a unit per program (the file, or
    each diagnostic case), its cells per applicable mode. A unit pinned by a
    `// std:` header runs in that mode only — the pin is the test's
    contract, and the other modes are its sibling files' job; every other
    unit runs in all of MODES."""

    def modes(text: str) -> tuple[str | None, list[str]]:
        std = std_flags(text)
        pinned = std[0].removeprefix("-std=") if std else None
        return pinned, [pinned] if pinned else list(MODES)

    with tempfile.TemporaryDirectory() as tmp:
        m = Matrix(Path(tmp), src, our_cmd)
        if cases is None:
            pinned, ms = modes(src.read_text())
            units = [{"pinned": pinned, "cells": {mode: m.program(src, mode) for mode in ms}}]
        else:
            units = []
            for i, (kind, want, program) in enumerate(cases, 1):
                path = Path(tmp) / f"case{i}.c"
                path.write_text(program)
                pinned, ms = modes(program)
                units.append({
                    "case": i, "kind": kind, "want": want, "pinned": pinned,
                    "first": first_code_line(program),
                    "cells": {mode: m.case(path, kind, want, mode) for mode in ms},
                })
    return {"file": str(src), "units": units}


def main() -> int:
    args = sys.argv[1:]
    as_matrix = args[:1] == ["--matrix"]
    if as_matrix:
        args = args[1:]
    # `--cflags=<flags>` (or `--cflags <flags>`): extra flags for our
    # compiler only, applied in single, diagnostic and matrix modes alike.
    cflags = ""
    self_flags = None
    no_ref_cache = False
    clear_ref_cache = False
    rest = []
    i = 0
    while i < len(args):
        if args[i].startswith("--cflags="):
            cflags = args[i][len("--cflags="):]
        elif args[i] == "--cflags" and i + 1 < len(args):
            i += 1
            cflags = args[i]
        elif args[i].startswith("--self-diff="):
            self_flags = args[i][len("--self-diff="):]
        elif args[i] == "--self-diff" and i + 1 < len(args):
            i += 1
            self_flags = args[i]
        elif args[i] == "--no-ref-cache":
            no_ref_cache = True
        elif args[i] == "--clear-ref-cache":
            clear_ref_cache = True
        else:
            rest.append(args[i])
        i += 1
    args = rest
    if clear_ref_cache:
        shutil.rmtree(REF_CACHE_DIR, ignore_errors=True)
    if len(args) != 1:
        print(
            f"usage: {sys.argv[0]} [--matrix] [--no-ref-cache] [--clear-ref-cache] "
            "[--cflags=<flags> | --self-diff=<flags>] <file.c>",
            file=sys.stderr,
        )
        return 1
    if self_flags is not None and (as_matrix or cflags or not self_flags.strip()):
        print("--self-diff requires flags and excludes --matrix and --cflags", file=sys.stderr)
        return 1
    if as_matrix and "REFCLANG" not in os.environ:
        print("--matrix needs REFCLANG/REFCLANG_FLAGS: re-enter `nix develop`", file=sys.stderr)
        return 1
    src = Path(args[0])
    if not src.is_file():
        print(f"no such file: {src}", file=sys.stderr)
        return 1

    # The suite hands workers a prebuilt binary via CC_BIN so parallel runs don't
    # each race `cargo run` on the shared build lock; standalone use falls back to
    # building on demand with cargo.
    cc = os.environ.get("CC_BIN")

    src_bytes = src.read_bytes()
    text = src_bytes.decode("utf-8", errors="replace")
    try:
        cases = diagnostic_cases(text)
    except ValueError as e:
        print(f"{src}: {e}", file=sys.stderr)
        return 1
    compiler = [cc] if cc else ["cargo", "run", "--quiet", "--"]
    if self_flags is not None:
        try:
            flags = shlex.split(self_flags)
        except ValueError as e:
            print(f"--self-diff: {e}", file=sys.stderr)
            return 1
        if cases is not None:
            return 9
        return self_diff(src, std_flags(text) + program_flags(text), compiler, flags)

    refcc = os.environ["REFCC"]
    refcc_flags = shlex.split(os.environ["REFCC_FLAGS"])
    our_prefix = compiler + shlex.split(cflags)
    our_cmd = our_prefix
    use_cache = ref_cache_enabled(bypass=no_ref_cache)
    if as_matrix:
        json.dump(matrix(src, cases, our_cmd), sys.stdout)
        return 0
    if cases is not None:
        return check_diagnostics(src, src_bytes, cases, our_cmd, refcc, refcc_flags, use_cache)

    std = std_flags(text)
    extra = program_flags(text)
    linker = program_linker(text)
    ref_flags = [*refcc_flags, *std, linker, "-O0", *extra, "-g", *LIBATOMIC, *LIBM]
    screen_flags = [
        *refcc_flags, *std, linker, "-O2", *extra, "-g",
        "-fsanitize=undefined,address", "-fno-sanitize-recover=all", *LIBATOMIC, *LIBM,
    ]
    san_opts = {k: v for k, v in screen_env().items() if k.endswith("SAN_OPTIONS")}
    cache_key = ref_cache_key("program", src, src_bytes, {
        "toolchain": toolchain_fingerprint(refcc, "REFCC_VERSION"),
        "ref_flags": ref_flags, "screen_flags": screen_flags, "san_opts": san_opts,
    })
    cached = cache_get(cache_key, use_cache)

    with tempfile.TemporaryDirectory() as tmp:
        ref_bin, screen_bin, our_bin = Path(tmp) / "ref", Path(tmp) / "ref-screen", Path(tmp) / "ours"
        # Our compiler drops the object here (via -o) in a fresh temp dir, so a
        # run can never accidentally link a stale `.o` left by a prior compile.
        obj = Path(tmp) / "ours.o"

        if cached is not None:
            hdr("reference (cached)")
            if cached.get("status") == "compile_fail":
                show(b64d(cached["output"]))
                bad(f"{cached['stage']} (cached)")
                return 2
            ok(f"reference cached (exit={cached['ref_st']}, screen={cached['screen']})")
        else:
            # Build the reference and sanitized UB screen; retry on timeout.
            for desc, flags, out_bin in (
                ("reference compile", ref_flags, ref_bin),
                ("reference UB screen compile", screen_flags, screen_bin),
            ):
                status, out = ref_stage(desc, [refcc, *flags, str(src), "-o", str(out_bin)])
                if status == "timeout":
                    return REF_TIMEOUT_EXIT
                if status == "fail":
                    cache_put(cache_key, {"status": "compile_fail", "stage": desc, "output": b64e(out)}, use_cache)
                    return 2

        stage(3, f"{CRATE_NAME} compile", [*our_prefix, *std, *extra, str(src), "-o", str(obj)])
        if not obj.is_file():
            bad(f"{CRATE_NAME} compile succeeded but produced no object")
            return 3
        stage(4, f"link {obj}", [
            refcc, *refcc_flags, linker, str(obj), *LIBATOMIC, *LIBM,
            "-o", str(our_bin),
        ])

        hdr("run binaries" if cached is not None else "run both binaries")
        if cached is not None:
            ref_st, ref_out, ref_err = cached["ref_st"], b64d(cached["ref_out"]), b64d(cached["ref_err"])
            screen_verdict = cached["screen"]
        else:
            ref_st, ref_out, ref_err = run_binary("ref", ref_bin, retry_timeout=REF_RUN_RETRY_TIMEOUT)
            if isinstance(ref_st, str) and ref_st.startswith("timeout after "):
                bad(f"ref binary timed out after {TIMEOUT}s + {REF_RUN_RETRY_TIMEOUT}s")
                return REF_TIMEOUT_EXIT
            screen = run_binary("ref-screen", screen_bin, screen_env(), retry_timeout=REF_RUN_RETRY_TIMEOUT)
            if isinstance(screen[0], str) and screen[0].startswith("timeout after "):
                bad(f"ref-screen binary timed out after {TIMEOUT}s + {REF_RUN_RETRY_TIMEOUT}s")
                return REF_TIMEOUT_EXIT
            if SANITIZER_REPORT.search(screen[2].decode(errors="replace")):
                screen_verdict = "ub"
            elif screen != (ref_st, ref_out, ref_err):
                screen_verdict = "unstable"
            else:
                screen_verdict = "clean"
            cache_put(cache_key, {
                "status": "ok", "ref_st": ref_st, "ref_out": b64e(ref_out),
                "ref_err": b64e(ref_err), "screen": screen_verdict,
            }, use_cache)
        our_st, our_out, our_err = run_binary(CRATE_NAME, our_bin, limit_memory=True)

    hdr("screen the reference for undefined behavior")
    # Reports go to stderr (the combined ASan+UBSan runtime ignores
    # `log_path`), in fixed formats a test's own output won't mimic.
    if screen_verdict == "ub":
        bad("a sanitizer reported the reference: the test has undefined behavior")
        return 7
    if screen_verdict == "unstable":
        # no sanitizer finding, so this isn't established UB — but a
        # reference whose behavior depends on optimization isn't one either
        bad("the -O0 and -O2 references disagree: undefined or unstable behavior")
        return 8
    ok("no sanitizer findings; -O0 and -O2 references agree")

    return compare_runs((ref_st, ref_out, ref_err), (our_st, our_out, our_err))


if __name__ == "__main__":
    sys.exit(main())
