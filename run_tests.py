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

`--self-diff=FLAGS` compares two chellsey builds of each runnable file, one
plain and one with FLAGS. It skips diagnostic files and fails on any
difference in exit status, stdout or stderr.

`--matrix` swaps pass/fail for exploration: every selected file goes through
`run.py --matrix`, under each -std= mode with gcc, clang and us. A unit (a
program, or one diagnostic case) gets a verdict per compiler per mode —
accept/reject plus exit status and output hashes for programs; accept/reject
for cases, with the references under -pedantic-errors for `error:` cases —
and each (unit, mode) cell is counted as: all agree; (a) gcc != clang, with
(c) where we side with one of them; (b) we disagree with both; or flagged
by a reference's UB screen (no evidence either way). (d) lists units whose
compilers change verdict at different mode boundaries. It prints per-mode
counts and the lists, writes target/matrix/report.json, and exits 0 unless a
worker broke: it reports, it doesn't judge. `--fail-on-alone` narrows that:
exit 1 if any non-tbd unit is category (b) (we disagree with both references
— the one verdict no dialect difference explains); CI's nightly matrix uses
it as a gate.
"""

import argparse
import concurrent.futures
import json
import os
import shlex
import shutil
import subprocess
import sys
import tomllib
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent
with (ROOT / "Cargo.toml").open("rb") as manifest:
    CRATE_NAME = tomllib.load(manifest)["package"]["name"]
TESTS = ROOT / "c_test_files"
RUNNER = ROOT / "run.py"
BIN = ROOT / "target" / "debug" / CRATE_NAME
REF_CACHE_DIR = Path(os.environ.get("REF_CACHE_DIR") or (ROOT / "target" / "ref-cache"))
REF_TIMEOUT_EXIT = 10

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
    10: "reference (gcc) timed out",
}

# Enter the dev shell once for the whole suite; run.py then inherits REFCC and
# won't re-enter per file.
if "REFCC" not in os.environ:
    os.execvp("nix", ["nix", "develop", str(ROOT), "--command", str(__file__), *sys.argv[1:]])

if sys.stdout.isatty() and "NO_COLOR" not in os.environ:
    GREEN, RED, YELLOW, DIM, OFF = "\033[1;32m", "\033[1;31m", "\033[1;33m", "\033[2m", "\033[0m"
else:
    GREEN = RED = YELLOW = DIM = OFF = ""


# Extra flags for our compiler only (`--cflags`), forwarded to run.py;
# set from main() before workers start.
CFLAGS_STR = ""
SELF_DIFF_FLAGS = None


def runner_args() -> list[str]:
    if SELF_DIFF_FLAGS is not None:
        return [f"--self-diff={SELF_DIFF_FLAGS}"]
    return [f"--cflags={CFLAGS_STR}"] if CFLAGS_STR else []


def run_one(f: Path) -> tuple[Path, int]:
    """Test one file through run.py; return (path-relative-to-TESTS, exit code)."""
    code = subprocess.run(
        [sys.executable, str(RUNNER), *runner_args(), str(f)],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    ).returncode
    return f.relative_to(TESTS), code


COMPILERS = ("gcc", "clang", CRATE_NAME)
REPORT = ROOT / "target" / "matrix" / "report.json"
# A cell's category, from its three verdicts (see classify()).
AGREE, SPLIT_GCC, SPLIT_CLANG, SPLIT_NEITHER, ALONE, UB = (
    "agree", f"{CRATE_NAME}=gcc", f"{CRATE_NAME}=clang", f"{CRATE_NAME}=neither", "alone", "ub",
)
SPLITS = (SPLIT_GCC, SPLIT_CLANG, SPLIT_NEITHER)


def run_matrix_one(f: Path) -> dict:
    """One file's matrix record from `run.py --matrix`, paths made relative."""
    rel = f.relative_to(TESTS).as_posix()
    p = subprocess.run(
        [sys.executable, str(RUNNER), "--matrix", *runner_args(), str(f)],
        capture_output=True,
        text=True,
    )
    try:
        record = json.loads(p.stdout) if p.returncode == 0 else None
    except json.JSONDecodeError:
        record = None
    if record is None:
        return {"file": rel, "error": (p.stderr.strip() or f"run.py exit {p.returncode}")[-500:]}
    return {**record, "file": rel}


def mode_order(mode: str):
    return mode.startswith("gnu"), mode


def cell_category(cell: dict) -> str:
    """Where one mode's three verdicts fall. A cell whose reference a
    sanitizer flagged (or whose -O0/-O2 builds disagree) is UB territory:
    its verdicts are no evidence either way."""
    if any(cell[c].get("screen", "clean") != "clean" for c in ("gcc", "clang")):
        return UB
    g, c, o = (cell[k]["verdict"] for k in COMPILERS)
    if g == c:
        return AGREE if o == g else ALONE
    return SPLIT_GCC if o == g else SPLIT_CLANG if o == c else SPLIT_NEITHER


def cell_details(cell: dict) -> dict[str, str]:
    """Per compiler, the first diagnostic line or output line worth showing."""
    details = {}
    for k in COMPILERS:
        x = cell[k]
        if x.get("screen", "clean") != "clean":
            details[k] = x["screen"]
        elif x.get("diag"):
            details[k] = x["diag"]
        elif x.get("stdout") or x.get("stderr"):
            details[k] = " / ".join(
                f"{s}: {x[s].splitlines()[0] if x[s].strip() else repr(x[s])}"
                for s in ("stdout", "stderr") if x.get(s)
            )
        if k in details:
            details[k] = details[k][:160]
    return details


def classify(records: list[dict]):
    """Per-mode category counts plus the reported entries: one per unit and
    run of modes sharing a category and verdict triple, and one per unit whose
    compilers split its modes differently (mode sensitivity)."""
    counts: dict[str, Counter] = defaultdict(Counter)
    entries: dict[str, list[dict]] = defaultdict(list)
    for rec in records:
        for unit in rec.get("units", []):
            name = rec["file"] + (f"#{unit['case']}" if "case" in unit else "")
            known_gap = rec["file"].startswith("tbd/") or unit.get("kind") == "tbd"
            base = {"unit": name, "known_gap": known_gap}
            if "case" in unit:
                base |= {"label": f"{unit['kind']}: {unit['want']}", "first": unit["first"]}
            groups: dict[tuple, list[str]] = defaultdict(list)
            for mode, cell in unit["cells"].items():
                cat = cell_category(cell)
                counts[mode][cat] += 1
                if cat == ALONE and known_gap:
                    counts[mode]["alone (tbd)"] += 1
                if cat != AGREE:
                    verdicts = tuple(cell[k]["verdict"] for k in COMPILERS)
                    groups[cat, verdicts, tuple(cell_details(cell).items())].append(mode)
            for (cat, verdicts, details), modes in groups.items():
                entries[cat].append({
                    **base, "category": cat, "modes": modes,
                    "verdicts": dict(zip(COMPILERS, verdicts)),
                    "details": dict(details),
                })

            cells = unit["cells"]
            if len(cells) < 2 or any(cell_category(c) == UB for c in cells.values()):
                continue
            by_compiler = {}
            for k in COMPILERS:
                parts: dict[str, list[str]] = defaultdict(list)
                for mode, cell in cells.items():
                    parts[cell[k]["verdict"]].append(mode)
                by_compiler[k] = parts
            shapes = {frozenset(tuple(ms) for ms in parts.values()) for parts in by_compiler.values()}
            if len(shapes) > 1:
                entries["mode"].append({
                    **base,
                    "by_compiler": {k: dict(parts) for k, parts in by_compiler.items()},
                })
    return counts, entries


def print_entry(e: dict, tag: str = ""):
    head = f"  {e['unit']}"
    if "modes" in e:
        head += f" [{','.join(e['modes'])}]"
    if e["known_gap"]:
        head += f" {DIM}(tbd){OFF}"
    print(f"{head}{tag}")
    if "label" in e:
        print(f"      {DIM}{e['label']}  |  {e['first'].strip()[:100]}{OFF}")
    if "verdicts" in e:
        print("      " + "  ".join(f"{k}={v}" for k, v in e["verdicts"].items()))
        for k, d in e["details"].items():
            print(f"      {DIM}{k}: {d}{OFF}")
    else:
        for k, parts in e["by_compiler"].items():
            shown = " | ".join(
                f"{','.join(ms) if len(parts) > 1 else 'all'}: {v}" for v, ms in parts.items()
            )
            print(f"      {k}: {shown}")


def report_matrix(records: list[dict], versions: dict[str, str], fail_on_alone: bool = False) -> int:
    """Print the matrix summary and lists; write the JSON report."""
    errors = [r for r in records if "error" in r]
    counts, entries = classify(records)
    modes = sorted(counts, key=mode_order)

    print(f"\n{'cells per mode':<26}" + "".join(f"{m:>7}" for m in modes) + f"{'total':>8}")
    rows = [
        ("all three agree", AGREE),
        ("(a) gcc != clang", SPLITS),
        (f"(c)   {CRATE_NAME} = gcc", SPLIT_GCC),
        (f"(c)   {CRATE_NAME} = clang", SPLIT_CLANG),
        (f"      {CRATE_NAME} = neither", SPLIT_NEITHER),
        (f"(b) {CRATE_NAME} alone", ALONE),
        ("      of which tbd gaps", "alone (tbd)"),
        ("sanitizer / unstable", UB),
    ]
    for label, cats in rows:
        cats = (cats,) if isinstance(cats, str) else cats
        per = [sum(counts[m][c] for c in cats) for m in modes]
        print(f"{label:<26}" + "".join(f"{n:>7}" for n in per) + f"{sum(per):>8}")
    print(f"(d) mode-sensitive units: {len(entries['mode'])}")

    split = sorted(
        (e for c in SPLITS for e in entries[c]), key=lambda e: (e["unit"], mode_order(e["modes"][0]))
    )
    split_cases = [e for e in split if "label" in e]
    split_programs = [e for e in split if "label" not in e]
    sections = [
        (f"(a) gcc and clang disagree on an errors/ case: its label may be gcc-specific "
         f"({len(split_cases)})", split_cases, True),
        (f"(a) gcc and clang disagree on a program ({len(split_programs)})", split_programs, True),
        (f"(b) {CRATE_NAME} disagrees with both ({len(entries[ALONE])})", entries[ALONE], False),
        (f"(d) mode sensitivity differs between compilers ({len(entries['mode'])})",
         entries["mode"], False),
        (f"sanitizer findings / unstable references ({len(entries[UB])})", entries[UB], False),
    ]
    for title, items, tagged in sections:
        print(f"\n{RED if items else GREEN}{title}{OFF}")
        for e in items:
            print_entry(e, f"  -> {e['category']}" if tagged else "")
    print(f"\n(c) {CRATE_NAME} sides with one reference:")
    for side in (SPLIT_GCC, SPLIT_CLANG):
        names = sorted({e["unit"] for e in entries[side]})
        print(f"  {side}: {len(names)} units" + (f": {', '.join(names)}" if names else ""))

    for r in errors:
        print(f"{RED}HARNESS ERROR{OFF} {r['file']}: {r['error']}")

    REPORT.parent.mkdir(parents=True, exist_ok=True)
    REPORT.write_text(json.dumps({
        "compilers": versions,
        "modes": modes,
        "counts": {m: dict(counts[m]) for m in modes},
        "categories": {
            "a_gcc_vs_clang": split,
            "b_ours_alone": entries[ALONE],
            "c_ours_sides_with_gcc": entries[SPLIT_GCC],
            "c_ours_sides_with_clang": entries[SPLIT_CLANG],
            "d_mode_sensitivity": entries["mode"],
            "sanitizer": entries[UB],
        },
        "records": records,
    }, indent=1))
    print(f"\nJSON report: {REPORT.relative_to(ROOT)}")
    alone = [e for e in entries[ALONE] if not e["known_gap"]]
    if fail_on_alone:
        print(f"non-tbd units where {CRATE_NAME} disagrees with both references: {len(alone)}")
        for e in alone:
            print(f"  {e['unit']}")
    return 1 if errors or (fail_on_alone and alone) else 0


def run_matrix(files: list[Path], jobs: int, fail_on_alone: bool = False) -> int:
    """`--matrix`: every file under every -std= mode with gcc, clang and us."""
    if "REFCLANG" not in os.environ:
        print("--matrix needs REFCLANG/REFCLANG_FLAGS: re-enter `nix develop`", file=sys.stderr)
        return 1
    versions = {
        name: subprocess.run([os.environ[var], "--version"], capture_output=True, text=True)
        .stdout.split("\n", 1)[0]
        for name, var in (("gcc", "REFCC"), ("clang", "REFCLANG"))
    }
    print(f"matrix: {len(files)} files x every -std= mode x "
          f"[{versions['gcc']}] [{versions['clang']}] [{CRATE_NAME}]")
    records = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
        # Biggest files first: the diagnostic files, dozens of cases each,
        # would otherwise start last and run alone.
        by_size = sorted(files, key=lambda f: f.stat().st_size, reverse=True)
        for i, fut in enumerate(concurrent.futures.as_completed(
            [pool.submit(run_matrix_one, f) for f in by_size]
        ), 1):
            records.append(fut.result())
            if sys.stderr.isatty():
                print(f"\r  {i}/{len(files)} files", end="", file=sys.stderr, flush=True)
    return report_matrix(sorted(records, key=lambda r: r["file"]), versions, fail_on_alone)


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
    ap.add_argument(
        "--fail-on-alone", action="store_true",
        help="with --matrix: exit 1 if any non-tbd unit disagrees with both gcc and clang",
    )
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument(
        "--matrix", action="store_true",
        help="instead of testing, compare gcc, clang and us under every -std= mode; "
        f"writes {REPORT.relative_to(ROOT)}",
    )
    mode.add_argument(
        "--self-diff", metavar="FLAGS",
        help="compare plain and flagged chellsey builds of each runnable test",
    )
    ap.add_argument(
        "--cflags",
        default="",
        metavar="FLAGS",
        help="extra flags passed to our compiler only (e.g. --cflags=--virtual-cfg); "
        "honoured by single-file, diagnostic and matrix modes",
    )
    ap.add_argument(
        "--no-ref-cache",
        action="store_true",
        help="bypass the on-disk reference result cache (also NO_REF_CACHE=1)",
    )
    ap.add_argument(
        "--clear-ref-cache",
        action="store_true",
        help="clear the on-disk reference result cache before running",
    )
    args = ap.parse_args()
    global CFLAGS_STR, SELF_DIFF_FLAGS
    CFLAGS_STR = args.cflags
    SELF_DIFF_FLAGS = args.self_diff
    if args.self_diff is not None and (args.cflags or not args.self_diff.strip()):
        ap.error("--self-diff requires flags and excludes --cflags")
    if args.clear_ref_cache:
        shutil.rmtree(REF_CACHE_DIR, ignore_errors=True)
    if args.no_ref_cache:
        os.environ["NO_REF_CACHE"] = "1"
    if "REFCC_VERSION" not in os.environ and "REFCC" in os.environ:
        os.environ["REFCC_VERSION"] = subprocess.run(
            [os.environ["REFCC"], "--version"], capture_output=True, text=True
        ).stdout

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

    if args.fail_on_alone and not args.matrix:
        ap.error("--fail-on-alone needs --matrix")
    if args.jobs < 1:
        ap.error("-j/--jobs must be at least 1")
    if args.matrix:
        return run_matrix(files, args.jobs, args.fail_on_alone)

    def is_tbd(rel: Path) -> bool:
        return bool(rel.parts) and rel.parts[0] == "tbd"

    passed, failed, skipped, ref_timeouts = 0, 0, 0, 0
    expected_failures = 0
    unexpected_passes: list[Path] = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
        # Submit in sorted order and read results back in that same order, so
        # output stays stable and streams as the in-order frontier completes.
        # run.py puts every artifact in a fresh TemporaryDirectory, so
        # parallel invocations share no fixed filenames (see run.py).
        for fut in [pool.submit(run_one, f) for f in files]:
            rel, code = fut.result()
            if args.self_diff is not None and code == 9:
                skipped += 1
                continue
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
            elif code == REF_TIMEOUT_EXIT:
                ref_timeouts += 1
                print(f"{YELLOW}REF TIMEOUT{OFF} {rel}  {DIM}{REASONS[code]}{OFF}")
            else:
                failed += 1
                if is_tbd(rel):
                    expected_failures += 1
                reason = REASONS.get(code, f"run.py exit {code}")
                if args.self_diff is not None and code in (3, 5):
                    reason = {3: "plain or flagged build failed", 5: "plain and flagged builds differ"}[code]
                print(f"{RED}FAIL{OFF} {rel}  {DIM}{reason}{OFF}")

    print()
    if args.self_diff is not None:
        print(f"self-diff: {passed} passed, {failed} failed, {skipped} diagnostic files skipped")
        if failed:
            command = shlex.join(["./run.py", *runner_args(), "<file>"])
            print(f"{DIM}(run {command} for the full diff of a failure){OFF}")
        return int(failed != 0 or bool(unexpected_passes))
    if failed or ref_timeouts:
        parts = [f"{passed} passed"]
        if failed:
            parts.append(f"{RED}{failed} failed{OFF}")
        if ref_timeouts:
            noun = "reference timeout" if ref_timeouts == 1 else "reference timeouts"
            parts.append(f"{YELLOW}{ref_timeouts} {noun}{OFF}")
        print(f"{', '.join(parts)} of {len(files)}")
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
