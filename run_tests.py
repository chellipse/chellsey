#!/usr/bin/env python3
"""Integration test suite: run `run.py` over every C file under c_test_files/
and print one green PASS / red FAIL per file, plus a summary.

Every file is run the same way — a test passes iff our compiler's output
matches gcc. Programs that use a not-yet-supported feature live under tbd/ and
naturally FAIL (our compiler rejects them); the directory and the one-line
rejection reason make it obvious that's an unimplemented
feature, not a regression. A real regression shows a different reason
("behaviour differs from gcc").

This is the seed of the regression suite: as the compiler grows, cases found to
miscompile (e.g. while fuzzing against gcc) get dropped in here so a fix can't
silently regress later, and tbd/ cases graduate to a feature directory once
they pass.

The compiler is built once up front, then files are tested in parallel (`-j`,
default: CPU count). Positional filters narrow paths relative to c_test_files/
by case-insensitive substring matching: `./run_tests.py arrays bound` selects
paths containing both "arrays" and "bound". Without filters, all C files are
selected.

Files under tbd/ are expected failures: they are reported separately
(`expected failures: N`). A tbd/ file that now passes is loudly listed as an
`unexpected pass - move out of tbd/` and fails the suite. `--failed-only`
prints only non-passing files (failures and unexpected tbd/ passes).

Exit status is 0 iff every file passed (and no tbd/ file unexpectedly
passed); tbd/ failures count exactly as they did before this reporting.
"""

import argparse
import concurrent.futures
import os
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
with (ROOT / "Cargo.toml").open("rb") as manifest:
    CRATE_NAME = tomllib.load(manifest)["package"]["name"]
TESTS = ROOT / "c_test_files"
RUNNER = ROOT / "run.py"
BIN = ROOT / "target" / "debug" / CRATE_NAME

# One-line reason per run.py failure exit code (see run.py's header).
REASONS = {
    1: "runner usage error",
    2: "gcc rejected the reference program",
    3: f"{CRATE_NAME} rejected it",
    4: f"linking {CRATE_NAME} object failed",
    5: "behaviour differs from gcc",
    6: "a diagnostic case failed",
    7: "the test has undefined behavior (sanitizer report)",
    8: "-O0 and -O2 references disagree (UB or unstable)",
}

# Enter the dev shell once for the whole suite; run.py then inherits REFCC and
# won't re-enter per file.
if "REFCC" not in os.environ:
    os.execvp("nix", ["nix", "develop", str(ROOT), "--command", str(__file__), *sys.argv[1:]])

if sys.stdout.isatty() and "NO_COLOR" not in os.environ:
    GREEN, RED, DIM, OFF = "\033[1;32m", "\033[1;31m", "\033[2m", "\033[0m"
else:
    GREEN = RED = DIM = OFF = ""


def run_one(f: Path) -> tuple[Path, int]:
    """Test one file through run.py; return (path-relative-to-TESTS, exit code)."""
    code = subprocess.run(
        [sys.executable, str(RUNNER), str(f)],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    ).returncode
    return f.relative_to(TESTS), code


def main() -> int:
    ap = argparse.ArgumentParser(description="run the C integration suite")
    ap.add_argument(
        "filters", nargs="*",
        help="case-insensitive path substrings; every filter must match (default: all files)",
    )
    ap.add_argument(
        "-j", "--jobs", type=int, default=os.cpu_count() or 1,
        help="number of files to test in parallel (default: CPU count)",
    )
    ap.add_argument(
        "--failed-only", action="store_true",
        help="print only non-passing files (failures and unexpected tbd/ passes)",
    )
    args = ap.parse_args()

    files = sorted(TESTS.rglob("*.c"))
    if not files:
        print(f"no test files under {TESTS}", file=sys.stderr)
        return 1
    for pattern in args.filters:
        files = [f for f in files if pattern.casefold() in f.relative_to(TESTS).as_posix().casefold()]
    if not files:
        print(f"no test files match filters {args.filters!r} under {TESTS}", file=sys.stderr)
        return 1

    # Build the compiler once, up front, so the parallel workers invoke the
    # finished binary directly (via CC_BIN) instead of each racing `cargo run`
    # on the shared target/ build lock.
    print(f"building {CRATE_NAME} ...")
    if subprocess.run(["cargo", "build", "--quiet"]).returncode != 0 or not BIN.is_file():
        print(f"{CRATE_NAME} build failed", file=sys.stderr)
        return 1
    os.environ["CC_BIN"] = str(BIN)

    if args.jobs < 1:
        ap.error("-j/--jobs must be at least 1")

    def is_tbd(rel: Path) -> bool:
        return bool(rel.parts) and rel.parts[0] == "tbd"

    passed, failed = 0, 0
    expected_failures = 0
    unexpected_passes: list[Path] = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
        # Submit in sorted order and read results back in that same order, so
        # output stays stable and streams as the in-order frontier completes.
        # run.py puts every artifact in a fresh TemporaryDirectory, so
        # parallel invocations share no fixed filenames (see run.py).
        for fut in [pool.submit(run_one, f) for f in files]:
            rel, code = fut.result()
            if code == 0:
                passed += 1
                if is_tbd(rel):
                    unexpected_passes.append(rel)
                    print(
                        f"{RED}UNEXPECTED PASS{OFF} {rel}  "
                        f"{RED}unexpected pass - move out of tbd/{OFF}"
                    )
                elif not args.failed_only:
                    print(f"{GREEN}PASS{OFF} {rel}")
            else:
                failed += 1
                if is_tbd(rel):
                    expected_failures += 1
                reason = REASONS.get(code, f"run.py exit {code}")
                print(f"{RED}FAIL{OFF} {rel}  {DIM}{reason}{OFF}")

    print()
    if failed:
        print(f"{passed} passed, {RED}{failed} failed{OFF} of {len(files)}")
    else:
        print(f"{GREEN}all {len(files)} passed{OFF}")
    print(f"expected failures: {expected_failures}")
    if unexpected_passes:
        for rel in unexpected_passes:
            print(f"{RED}unexpected pass - move out of tbd/{OFF} {rel}")
    if failed or unexpected_passes:
        if failed:
            print(f"{DIM}(run ./run.py <file> for the full diff of a failure){OFF}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
