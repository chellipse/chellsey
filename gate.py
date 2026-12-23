#!/usr/bin/env python3
"""Run the local CI checks in order, stopping at the first failure."""

import argparse
import os
import re
import shutil
import subprocess
import sys
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
NICE = ["nice", "-n", "19"]
TEST_RESULT = re.compile(r"^test result: (?:ok|FAILED)\. \d+ passed;", re.MULTILINE)


def run_tests(env):
    result = subprocess.run(
        [*NICE, "cargo", "test", "--locked"],
        env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        text=True, errors="replace",
    )
    summaries = [line for line in result.stdout.splitlines() if TEST_RESULT.match(line)]
    if result.returncode or not summaries:
        print(result.stdout, end="")
        if not summaries:
            print("cargo test produced no test result summaries")
        return 1
    print("\n".join(summaries))
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jobs", type=int, choices=range(1, 5), default=4,
                        help="parallel jobs (default: 4)")
    parser.add_argument("--fetch", action="store_true", help="fetch pinned fuzz corpora")
    parser.add_argument("--matrix", action="store_true", help="run the CI compiler matrix")
    parser.add_argument("--o2", action="store_true", help="rerun the C suite with -O2")
    parser.add_argument("--projects", action="store_true",
                        help="build pinned real projects with chellsey at -O0/-O2 and run their suites")
    parser.add_argument("--no-ref-cache", action="store_true",
                        help="rebuild every gcc reference, as CI does (default: use target/ref-cache)")
    args = parser.parse_args()

    os.chdir(ROOT)
    if "REFCC" not in os.environ or shutil.which("rustc") is None:
        os.execvp("nice", [*NICE, "nix", "develop", str(ROOT), "--command",
                           "python3", str(Path(__file__).resolve()), *sys.argv[1:]])

    with (ROOT / "Cargo.toml").open("rb") as manifest:
        crate = tomllib.load(manifest)["package"]["name"]
    env = dict(os.environ, CARGO_BUILD_JOBS=str(args.jobs), RUST_TEST_THREADS=str(args.jobs),
               CARGO_TARGET_DIR=str(ROOT / "target"), RUSTC_WRAPPER="", NO_COLOR="1",
               CARGO_TERM_COLOR="never", CC_BIN=str(ROOT / "target" / "debug" / crate))
    suite_env = dict(env, NO_REF_CACHE="1") if args.no_ref_cache else env
    jobs = ["-j", str(args.jobs)]
    suite = ["./run_tests.py", *jobs]
    fuzz = ["python3", "fuzz/fuzz.py"]
    if os.environ.get("CHELLSEY_FUZZ_SHELL") != "1":
        fuzz = ["nix", "develop", ".#fuzz", "--command", *fuzz]
    fuzz_env = env.copy()
    fuzz_env.pop("CHELLSEY_FUZZ_OUT", None)
    steps = [
        ("Format check", ["cargo", "fmt", "--check"], env, None),
        ("Build (warnings denied)", ["cargo", "build", "--locked", "--all-targets"],
         dict(env, RUSTFLAGS="-Dwarnings"), None),
        ("Rust tests", None, env, None),
        ("C suite", [*suite, "--failed-only"], suite_env, None),
        ("Preprocessor vs gcc", ["./pp_diff.py", "--fail-on-unexpected-skip"], env, None),
        ("Fetch corpora", [*fuzz, "corpora"], fuzz_env, None if args.fetch else "enable with --fetch"),
        ("Fuzz regression recipes", [*fuzz, "materialize", "--check", "--cached-only", *jobs],
         fuzz_env, None if args.fetch or (ROOT / "fuzz/cache/corpora").is_dir()
         else "pinned corpora missing from fuzz/cache/; use --fetch"),
        ("Compiler matrix", [*suite, "--matrix", "--fail-on-alone"], suite_env,
         None if args.matrix else "enable with --matrix"),
        ("C suite (-O2)", [*suite, "--failed-only", "--cflags=-O2"], suite_env,
         None if args.o2 else "enable with --o2"),
        ("Real projects", ["python3", "testing/projects.py", *jobs], env,
         None if args.projects else "enable with --projects"),
    ]

    failed = False
    for name, command, step_env, skip in steps:
        if failed or skip:
            print(f"{name}: SKIPPED (0.0s) – {'earlier step failed' if failed else skip}", flush=True)
            continue
        start = time.monotonic()
        code = (run_tests(step_env) if command is None
                else subprocess.run([*NICE, *command], env=step_env).returncode)
        if name == "Fuzz regression recipes" and code == 3 and not args.fetch:
            status = "SKIPPED"
        else:
            failed = code != 0
            status = "FAIL" if failed else "PASS"
        print(f"{name}: {status} ({time.monotonic() - start:.1f}s)", flush=True)
    print(f"Gate: {'FAIL' if failed else 'PASS'}")
    return int(failed)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, KeyboardInterrupt) as exc:
        print(f"Gate: FAIL ({exc or 'interrupted'})", file=sys.stderr)
        sys.exit(1)
