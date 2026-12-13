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
"""

import difflib
import os
import re
import shlex
import signal
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
with (ROOT / "Cargo.toml").open("rb") as manifest:
    CRATE_NAME = tomllib.load(manifest)["package"]["name"]

TIMEOUT = 5  # seconds each compiled binary gets to run
STAGE_TIMEOUT = 10  # seconds each compile/link gets: a hung compiler fails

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


def run_bounded(cmd: list[str], **pipes) -> subprocess.CompletedProcess:
    """`subprocess.run` with STAGE_TIMEOUT. On a timeout the whole process
    group is killed — the compiler may sit under `cargo run`, which a plain
    kill would orphan still spinning — and `returncode` is None."""
    p = subprocess.Popen(cmd, start_new_session=True, **pipes)
    try:
        out, err = p.communicate(timeout=STAGE_TIMEOUT)
        return subprocess.CompletedProcess(cmd, p.returncode, out, err)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        out, err = p.communicate()
        return subprocess.CompletedProcess(cmd, None, out, err)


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


def run_binary(name: str, path: Path, env=None):
    """Run a compiled binary; report and return (status, stdout, stderr).
    `status` is an exit code, or a descriptive string for signals/timeouts."""
    try:
        p = subprocess.run(
            [str(path)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=TIMEOUT, env=env
        )
        st = p.returncode if p.returncode >= 0 else f"signal {-p.returncode}"
        out, err = p.stdout, p.stderr
    except subprocess.TimeoutExpired as e:
        st = f"timeout after {TIMEOUT}s"
        out, err = e.stdout or b"", e.stderr or b""
    print(f"  {name}: exit={st}")
    if out:
        print(f"  {name} stdout:")
        show(out, "    ")
    if err:
        print(f"  {name} stderr:")
        show(err, "    ")
    return st, out, err


def show_diff(label: str, ref: bytes, ours: bytes):
    bad(f"{label} differs:")
    lines = difflib.unified_diff(
        ref.decode(errors="replace").splitlines(),
        ours.decode(errors="replace").splitlines(),
        fromfile=f"ref {label}",
        tofile=f"{CRATE_NAME} {label}",
        lineterm="",
    )
    for line in lines:
        print("  " + line)


def exit_desc(code: int) -> str:
    """A process's return code, phrased for a report."""
    return f"signal {-code}" if code < 0 else f"exit {code}"


CASE_HEADER = re.compile(r"// (error|tbd): (.+)")
STD_HEADER = re.compile(r"// std: (\S+)[ \t]*$")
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


def check_diagnostics(src: Path, cases, our_cmd, refcc, refcc_flags) -> int:
    """Check every case of a diagnostic file; report each, then a summary."""
    failures = 0
    with tempfile.TemporaryDirectory() as tmp:
        for i, (kind, want, program) in enumerate(cases, 1):
            case = Path(tmp) / f"case{i}.c"
            case.write_text(program)
            first = next(
                ln for ln in program.splitlines()[1:] if ln.strip() and not STD_HEADER.match(ln)
            )
            std = std_flags(program)
            hdr(f"case {i} ({kind}: {want})" + (f" [{std[0]}]" if std else ""))
            print(f"  {first}")
            problems = []

            ours = run_bounded(
                [*our_cmd, *std, str(case), "-o", str(Path(tmp) / "case.o")],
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
            if kind == "error":
                flags = [*(std or ["-std=c23"]), "-pedantic-errors"]
            else:
                flags = std
            ref = subprocess.run(
                [refcc, *refcc_flags, *flags, "-fsyntax-only", str(case)],
                stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
            )
            if ref.returncode not in (0, 1):
                problems.append(f"gcc crashed ({exit_desc(ref.returncode)})")
            elif kind == "error" and ref.returncode == 0:
                problems.append("gcc -pedantic-errors accepts it: not an `error:` case")
            elif kind == "tbd" and ref.returncode == 1:
                problems.append("gcc rejects it: not a `tbd:` case")

            if problems:
                failures += 1
                for p in problems:
                    bad(p)
                show(diag.encode(), "    ")
                if ref.returncode != 0 and kind == "tbd" or ref.returncode not in (0, 1):
                    show(ref.stderr, "    gcc: ")
            else:
                ok(diag.splitlines()[0] if diag else "rejected")

    hdr("summary")
    if failures:
        bad(f"{failures} of {len(cases)} cases failed in {src}")
        return 6
    ok(f"all {len(cases)} cases rejected as expected")
    return 0


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} <file.c>", file=sys.stderr)
        return 1
    src = Path(sys.argv[1])
    if not src.is_file():
        print(f"no such file: {src}", file=sys.stderr)
        return 1

    refcc = os.environ["REFCC"]
    refcc_flags = shlex.split(os.environ["REFCC_FLAGS"])
    # The suite hands workers a prebuilt binary via CC_BIN so parallel runs don't
    # each race `cargo run` on the shared build lock; standalone use falls back to
    # building on demand with cargo.
    cc = os.environ.get("CC_BIN")

    text = src.read_text()
    try:
        cases = diagnostic_cases(text)
    except ValueError as e:
        print(f"{src}: {e}", file=sys.stderr)
        return 1
    if cases is not None:
        our_cmd = [cc] if cc else ["cargo", "run", "--quiet", "--"]
        return check_diagnostics(src, cases, our_cmd, refcc, refcc_flags)

    with tempfile.TemporaryDirectory() as tmp:
        ref_bin = Path(tmp) / "ref"
        screen_bin = Path(tmp) / "ref-screen"
        our_bin = Path(tmp) / "ours"
        # Our compiler drops the object here (via -o) in a fresh temp dir, so a
        # run can never accidentally link a stale `.o` left by a prior compile.
        obj = Path(tmp) / "ours.o"
        std = std_flags(text)

        # fmt: off
        stage(2, "reference compile", [
            refcc, *refcc_flags, *std, "-fuse-ld=mold", "-O0", "-g", str(src), "-o", str(ref_bin),
        ])
        # The UB screen: a test is only a reference if its behavior is
        # defined, so the sanitizers must find nothing, and the reference
        # must behave identically when gcc may exploit UB (-O2). Not a proof
        # — e.g. arithmetic past an object can slip through — but automatic.
        stage(2, "reference UB screen compile", [
            refcc, *refcc_flags, *std, "-fuse-ld=mold", "-O2", "-g",
            "-fsanitize=undefined,address", "-fno-sanitize-recover=all",
            str(src), "-o", str(screen_bin),
        ])
        our_compile = (
            [cc, *std, str(src), "-o", str(obj)] if cc
            else ["cargo", "run", "--quiet", "--", *std, str(src), "-o", str(obj)]
        )
        stage(3, f"{CRATE_NAME} compile", our_compile)
        # The temp dir is empty, so a compiler that exits 0 without writing the
        # object can't slip through by linking something else — make it explicit.
        if not obj.is_file():
            bad(f"{CRATE_NAME} compile succeeded but produced no object")
            return 3
        stage(4, f"link {obj}", [
            refcc, *refcc_flags, "-fuse-ld=mold", "-z", "noexecstack", str(obj), "-o", str(our_bin),
        ])
        # fmt: on

        hdr("run both binaries")
        ref_st, ref_out, ref_err = run_binary("ref", ref_bin)
        # The screened run's sanitizer settings are ours alone: inherited
        # options (verbosity, leak checks, ...) could add output or failures
        # of their own. A leak is not undefined behavior.
        screen_env = {k: v for k, v in os.environ.items() if not k.endswith("SAN_OPTIONS")}
        screen_env["ASAN_OPTIONS"] = "detect_leaks=0"
        screen = run_binary("ref-screen", screen_bin, screen_env)
        our_st, our_out, our_err = run_binary(CRATE_NAME, our_bin)

    hdr("screen the reference for undefined behavior")
    # Reports go to stderr (the combined ASan+UBSan runtime ignores
    # `log_path`), in fixed formats a test's own output won't mimic.
    if SANITIZER_REPORT.search(screen[2].decode(errors="replace")):
        bad("a sanitizer reported the reference: the test has undefined behavior")
        return 7
    if screen != (ref_st, ref_out, ref_err):
        # no sanitizer finding, so this isn't established UB — but a
        # reference whose behavior depends on optimization isn't one either
        bad("the -O0 and -O2 references disagree: undefined or unstable behavior")
        return 8
    ok("no sanitizer findings; -O0 and -O2 references agree")

    hdr("compare behaviour")
    match = True
    if ref_st != our_st:
        bad(f"exit status: ref={ref_st} {CRATE_NAME}={our_st}")
        match = False
    if ref_out != our_out:
        show_diff("stdout", ref_out, our_out)
        match = False
    if ref_err != our_err:
        show_diff("stderr", ref_err, our_err)
        match = False

    if not match:
        return 5
    ok("behaviour matches (exit status, stdout, stderr)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
