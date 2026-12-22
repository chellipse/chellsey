#!/usr/bin/env python3
"""Corpus sweeps, crash fuzzing and test-case reduction for chellsey.

  corpora [NAME...]          fetch the pinned external corpora into fuzz/cache/corpora/
  sweep [NAME...]            run every corpus file through chellsey (and run.py where
                             runnable), bucket the results, write fuzz/cache/sweep/report.json
  crash [--minutes M]        tree-crasher-c on a fuzz-profile build; deduplicated
                             findings land in fuzz/findings/
  reduce FILE --mode MODE    C-Vise with a crash / miscompile / rejects-valid
                             interestingness check; a corpus file yields a recipe
  derive ORIG REDUCED        compute an edit recipe turning ORIG into REDUCED
  materialize [RECIPE...]    rebuild recipes into fuzz/cache/materialized/ (--check runs them)
  csmith [--count N] [--minutes M] [-j J] [--reduce] [--self-test]
                             Csmith differential campaign; findings in fuzz/findings/csmith/
  gen-findings [--keep N]    tidy fuzz-gen's findings in fuzz/findings/gen/ (at most N
                             seeds per bucket, no binaries) and list them by bucket

Temp files (this script's and its children's) live in fuzz/cache/tmp/<pid>/,
removed at exit; a run killed before that leaves them only until the next.

Csmith campaign. Each seed's program must first be a clean reference: gcc -O0
and clang -O0 agree on its exit status and stdout (Csmith prints a checksum)
within --run-timeout, and gcc -O1's UBSan+ASan build reports nothing and
agrees too; otherwise it is discarded (counted by reason). chellsey then
compiles, links and runs it under every flag set (--flags, repeatable), each
judged ok / wrong-output / compile-crash / compile-reject / compile-timeout /
run-crash / run-timeout. A failing seed lands in
fuzz/findings/csmith/<verdict>/<signature>/<seed>/ (prog.c, csmith.txt,
command.txt to reproduce, reference.txt, verdicts.txt, chellsey-<flags>.txt,
summary.txt): crashes and rejects by message, the rest by which flag sets
fail, wrong output and run crashes also by how (`wrong-output/exit@all`,
`wrong-output/checksum@O2+passes`, `run-crash/SIGSEGV@O2`). Only --keep seeds
per bucket are written; the rest are counted.

  fuzz.py csmith --self-test          fake compilers prove each verdict is seen
  fuzz.py csmith --minutes 60 -j 6    resumes where the last run stopped
  fuzz.py csmith --seed 5000 --count 300 --binary path/to/chellsey
  fuzz.py csmith --count 0 --reduce   C-Vise each bucket's first seed (once), into
                                      its reduced.c; with fuzzing, after it

fuzz/findings/csmith/state.json holds the resume point and running totals
(--reset starts over, deleting the csmith findings), summary.json the totals
and every bucket with a reproducer path. Ctrl-C (or SIGTERM) kills the seeds
in flight, saves the state and prints the summary; those seeds are redone
next time. Memory: every compiler (csmith, gcc, clang, chellsey) and every
binary runs under prlimit --as=--mem-gib (4 GiB), the sanitized screen under
ASan's hard_rss_limit_mb instead (it cannot take an address-space cap), C-Vise
under a soft one its checks lift for that screen, and every child has a
timeout. A child SIGKILLed by someone else (the OOM killer at an enclosing
scope's MemoryMax) discards its seed as `oom-killed` instead of filing a crash.

Overnight: `fuzz/overnight.sh --hours 8` rotates this campaign with `crash`
and fuzz/gen's generator inside one memory-capped systemd scope; see its
header.

run_tests.py only sees c_test_files/, so recipes run here instead:
`fuzz.py materialize --check` prints PASS/FAIL per recipe (PASS once its bug
is fixed), and `./run.py fuzz/cache/materialized/<name>.c` shows one in full.

External corpora are never vendored: they are fetched at pinned commits into
the gitignored cache, and a regression test derived from one is committed only
as an *edit recipe* (fuzz/recipes/*.json):

  {"name": ..., "kind": "crash" | "miscompile" | "rejects-valid",
   "source": {"repo": URL, "commit": SHA, "path": PATH, "sha256": HASH-OF-ORIGINAL},
   "edits": [[0, 52], "int a;\\n", [190, 230]],
   "result_sha256": HASH-OF-OUTPUT}

The output is the concatenation of the edits in order: `[a, b]` keeps bytes
a..b of the original, a string is text we author (bytes as latin-1 code
points). Everything not kept is deleted, so a recipe carries no upstream text
beyond what C-Vise left unmatched. Both hashes are checked, so a changed
upstream file or a nondeterministic apply fails loudly.

Everything runs inside `nix develop .#fuzz` (re-entered automatically), which
provides cvise, tree-crasher-c and run.py's REFCC/REFCC_FLAGS.

Kit mode: the flake's prebuilt `nix build .#fuzz-kit` runs this script from
the read-only store through its wrappers (bin/chellsey-fuzz for this script,
bin/chellsey-fuzz-overnight for overnight.sh), which set CHELLSEY_FUZZ_KIT=1,
the tools' PATH and the dev shell's environment. Then nothing re-enters
nix develop or calls cargo: chellsey is $CHELLSEY_BIN, as built by the kit.
In either mode $CHELLSEY_FUZZ_OUT, when set, takes everything mutable
(cache/ and findings/, for the corpora, sweeps, crash and csmith findings);
the kit's wrappers default it to $PWD/chellsey-fuzz-out.
"""

import argparse
import atexit
import concurrent.futures
import dataclasses
import difflib
import hashlib
import itertools
import json
import os
import re
import resource
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import urllib.request
from dataclasses import dataclass
from pathlib import Path

FUZZ = Path(__file__).resolve().parent
ROOT = FUZZ.parent
KIT = os.environ.get("CHELLSEY_FUZZ_KIT") == "1"  # see the docstring
OUT = Path(os.environ["CHELLSEY_FUZZ_OUT"]).resolve() if os.environ.get("CHELLSEY_FUZZ_OUT") else None
if KIT and not OUT:
    sys.exit("kit mode needs CHELLSEY_FUZZ_OUT (the kit's wrappers set it)")
CACHE = OUT / "cache" if OUT else FUZZ / "cache"
FINDINGS = OUT / "findings" if OUT else FUZZ / "findings"
RECIPES = FUZZ / "recipes"
RUN_PY = ROOT / "run.py"
BIN = Path(os.environ["CHELLSEY_BIN"]) if KIT else ROOT / "target" / "fuzz" / "chellsey"
TMP = CACHE / "tmp"  # every temp file of this script and its children, in TMP/<pid>/
COMPILE_TIMEOUT = 10  # seconds per chellsey/gcc compile, as run.py's STAGE_TIMEOUT
MEM_LIMIT = 4 << 30  # bytes of address space a chellsey or a binary it built may take

if os.environ.get("CHELLSEY_FUZZ_SHELL") != "1":
    me = Path(__file__).resolve()
    os.execvp("nix", ["nix", "develop", f"{ROOT}#fuzz", "--command", "python3", str(me), *sys.argv[1:]])

REFCC = os.environ["REFCC"]
REFCC_FLAGS = shlex.split(os.environ["REFCC_FLAGS"])


@dataclass(frozen=True)
class Corpus:
    url: str
    commit: str
    license: str
    sparse: tuple[str, ...] = ()


CORPORA = {
    "c-testsuite": Corpus(
        "https://github.com/c-testsuite/c-testsuite",
        "5c7275656d751de0e68b2d340a95b5681858ed07", "per test, see *.otags"),
    "wacc": Corpus(
        "https://github.com/nlsandler/writing-a-c-compiler-tests",
        "ae12014d2dec14488f3f80d14df4b6d8e4634d7d", "MIT"),
    "torture": Corpus(  # releases/gcc-15, matching the reference gcc 15
        "https://github.com/gcc-mirror/gcc",
        "07c7cc27efec1b9317a0d2dc4d73305390e56a23", "GPL-3.0-or-later",
        ("/gcc/testsuite/gcc.c-torture/",)),
}


# -- processes ---------------------------------------------------------------

def run(cmd, timeout, **kw):
    """(returncode, stdout, stderr); returncode is None on a timeout (the
    whole process group is killed) and negative for a signal."""
    p = subprocess.Popen([str(c) for c in cmd], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                         start_new_session=True, **kw)
    try:
        out, err = p.communicate(timeout=timeout)
        return p.returncode, out, err
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        out, err = p.communicate()
        return None, out, err


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        pass
    return True


def private_tmp():
    """Point tempfile, and every child through TMPDIR, at TMP/<pid>, removed
    at exit, once the directories of earlier runs that died without
    cleaning up (an OOM kill skips every `finally`) are gone. So a seed's
    binaries, a compiler's temp files and tree-crasher's candidates stay in
    the out directory, and a kill leaks them only until the next start."""
    TMP.mkdir(parents=True, exist_ok=True)
    for d in TMP.iterdir():
        if d.name.isdigit() and not alive(int(d.name)):
            shutil.rmtree(d, ignore_errors=True)
    mine = TMP / str(os.getpid())
    mine.mkdir(exist_ok=True)
    tempfile.tempdir = os.environ["TMPDIR"] = str(mine)
    atexit.register(shutil.rmtree, mine, True)


def build() -> str:
    """Build the fuzz profile (release + debug assertions); return its hash.
    The kit's chellsey is prebuilt."""
    if not KIT and subprocess.run(["cargo", "build", "--quiet", "--profile", "fuzz"], cwd=ROOT).returncode:
        sys.exit("chellsey build failed")
    return sha256(BIN.read_bytes())


def std_flags(std):
    return [f"-std={std}"] if std else []


STD_HEADER = re.compile(r"// std: (\S+)[ \t]*$")


def header_std(text: str):
    """The mode of a leading `// std: <mode>` line, as run.py reads it."""
    for line in text.lstrip("\n").splitlines():
        if not line.startswith("//"):
            break
        if m := STD_HEADER.match(line):
            return m[1]
    return None


def gcc_ok(src, flags) -> bool:
    return run(["prlimit", f"--as={MEM_LIMIT}", "--", REFCC, *REFCC_FLAGS, *flags, src],
               COMPILE_TIMEOUT)[0] == 0


def hard_as() -> str:
    hard = resource.getrlimit(resource.RLIMIT_AS)[1]
    return "unlimited" if hard == resource.RLIM_INFINITY else str(hard)


def soft_as(limit) -> str:
    """prlimit's --as for a soft address-space cap of `limit` bytes that a
    descendant may raise again (to the hard limit): for a tool whose
    children include a sanitized binary, which cannot run under the cap."""
    return f"--as={limit}:{hard_as()}"


# -- what chellsey said ------------------------------------------------------

ANSI = re.compile(r"\x1b\[[0-9;]*m")
INTERNAL = re.compile(r"panicked at|internal:|internal compiler error|overflowed its stack")
C_WORDS = set("void char short int long float double signed unsigned _Bool bool struct union enum "
              "const volatile restrict static extern auto register inline typedef _Atomic "
              "_Thread_local thread_local constexpr typeof _Complex _Imaginary".split())


def norm(msg: str) -> str:
    """A message with run-specific detail (numbers, user identifiers) masked,
    so one bug's reports group together."""
    msg = re.sub(r"@\w+", "@_", re.sub(r"\d+", "N", msg.strip()))  # IR function names
    return re.sub(r"`(\w+)`", lambda m: m[0] if m[1] in C_WORDS else "`_`", msg)


def verdict(code, err: bytes):
    """Classify one chellsey run as (kind, message): kind is ok, timeout,
    crash (panic / internal error / signal), tbd or reject."""
    text = ANSI.sub("", err.decode(errors="replace"))
    if code is None:
        return "timeout", "timeout"
    if code == 0:
        return "ok", ""
    if code == 1 and not INTERNAL.search(text):
        m = re.search(r"^error: (.*)", text, re.M)
        msg = norm(m[1]) if m else "rejected without an `error:` line"
        return ("tbd" if "TBD" in msg else "reject"), msg
    if m := re.search(r"panicked at (\S+?):?\n(.*)", text):
        return "crash", f"panic at {m[1]}: {norm(m[2])}"
    if "overflowed its stack" in text:
        return "crash", "stack overflow"
    if m := re.search(r"internal(?: compiler error)?:.*", text):
        return "crash", norm(m[0])
    return "crash", f"signal {-code}" if code < 0 else f"exit {code}"


def chellsey(src, std=None, timeout=COMPILE_TIMEOUT):
    with tempfile.TemporaryDirectory() as tmp:
        code, _, err = run(["prlimit", f"--as={MEM_LIMIT}", "--", BIN, *std_flags(std), src,
                            "-o", Path(tmp) / "out.o"], timeout)
    return verdict(code, err)


# -- corpora -----------------------------------------------------------------

def git(repo: Path, *args) -> str:
    return subprocess.run(["git", "-C", repo, "-c", "advice.detachedHead=false", *args],
                          check=True, stdout=subprocess.PIPE, text=True).stdout.strip()


def fetch(name: str) -> Path:
    """Shallow-fetch corpus `name` at its pinned commit (sparse if it says so)."""
    c, repo = CORPORA[name], CACHE / "corpora" / name
    if (repo / ".git").is_dir() and git(repo, "rev-parse", "HEAD") == c.commit:
        return repo
    repo.mkdir(parents=True, exist_ok=True)
    git(repo, "init", "-q")
    if c.sparse:
        git(repo, "sparse-checkout", "set", "--no-cone", *c.sparse)
    git(repo, "fetch", "-q", "--depth", "1", *(["--filter=blob:none"] if c.sparse else []),
        c.url, c.commit)
    git(repo, "checkout", "-q", "--detach", "FETCH_HEAD")
    return repo


@dataclass(frozen=True)
class Case:
    corpus: str
    rel: str  # repo-relative path
    mode: str  # run (differential), compile (must compile), reject (must not)
    std: str | None  # run as if by a `// std:` header
    prelude: str = ""  # declarations the original relies on implicitly

    @property
    def original(self) -> Path:
        return CACHE / "corpora" / self.corpus / self.rel

    def text(self) -> bytes:
        """The file as swept: the original under its std header and prelude."""
        head = f"// std: {self.std}\n" if self.std else ""
        return (head + self.prelude).encode() + self.original.read_bytes()

    def path(self) -> Path:
        """A file holding text(): the original itself, or a copy beside it
        (so its relative #includes still resolve)."""
        if not self.std and not self.prelude:
            return self.original
        work = self.original.with_name(WORK_PREFIX + self.original.name)
        if not work.is_file() or work.read_bytes() != self.text():
            work.write_bytes(self.text())
        return work


# dg-options `-std=` spellings chellsey lacks, mapped to the nearest it has.
STD_MAP = {"c89": "c11", "c90": "c11", "c99": "c11", "gnu89": "gnu11", "gnu90": "gnu11",
           "gnu99": "gnu11", "c18": "c17", "gnu18": "gnu17", "c2x": "c23", "gnu2x": "gnu23",
           "c2y": "c23", "gnu2y": "gnu23"}


WORK_PREFIX = ".fuzz-"


def c_files(top: Path, pattern="**/*.c"):
    return sorted(p for p in top.glob(pattern) if not p.name.startswith(WORK_PREFIX))


def cases(name: str) -> list[Case]:
    repo = CACHE / "corpora" / name
    if not repo.is_dir():
        sys.exit(f"corpus {name} not fetched: run `fuzz.py corpora {name}`")
    out = []
    if name == "c-testsuite":
        # c89/c99/c11 programs, so run them in the newest mode keeping `()` unprototyped
        for p in c_files(repo / "tests/single-exec", "*.c"):
            out.append(Case(name, p.relative_to(repo).as_posix(), "run", "gnu17"))
    elif name == "wacc":
        # the book's ISO C17 subset; expected_results.json lists the runnable
        # programs, invalid_* directories hold programs that must be rejected,
        # and tests needing helper objects, assembly or libm are compile-only.
        expected = json.loads((repo / "expected_results.json").read_text())
        props = json.loads((repo / "test_properties.json").read_text())
        special = {*props["libs"], *props["assembly_libs"], *props["requires_mathlib"]}
        for p in c_files(repo / "tests"):
            key = p.relative_to(repo / "tests").as_posix()
            mode = ("reject" if "/invalid_" in key else
                    "run" if key in expected and key not in special and "/libraries/" not in key
                    else "compile")
            out.append(Case(name, f"tests/{key}", mode, "c17"))
    elif name == "torture":
        # dg tests run with -w at gcc's default gnu23 unless dg-options say
        # otherwise. Execute tests report failure by abort() and success by
        # exit(0) or returning; old ones call both undeclared, which gnu89
        # allowed but the gnu11 standing in for it does not, so declare them.
        base = repo / "gcc/testsuite/gcc.c-torture"
        for p in c_files(base):
            text = p.read_text(errors="replace")
            m = re.search(r"\{\s*dg-do\s+(\w+)", text)
            runnable = m[1] == "run" if m else p.parent.name in ("execute", "ieee")
            std = re.search(r"dg-(?:additional-)?options\s+\"[^\"]*-std=([\w:]+)", text)
            std = STD_MAP.get(std[1], std[1]) if std else None
            prelude = "".join(
                decl for fn, decl in (("abort", "void abort(void);\n"), ("exit", "void exit(int);\n"))
                if re.search(rf"\b{fn}\s*\(", text) and "<stdlib.h>" not in text
                and not re.search(rf"\b(?:void|int)\s+{fn}\s*\(", text))
            out.append(Case(name, p.relative_to(repo).as_posix(),
                            "run" if runnable else "compile", std, prelude))
    return out


def find_case(path: Path) -> Case | None:
    """The corpus case a corpus file, or its sweep work copy, belongs to."""
    path = path.resolve()
    path = path.with_name(path.name.removeprefix(WORK_PREFIX))
    for name in CORPORA:
        top = CACHE / "corpora" / name
        if path.is_relative_to(top):
            rel = path.relative_to(top).as_posix()
            return next((c for c in cases(name) if c.rel == rel), None)
    return None


# -- sweep -------------------------------------------------------------------

BUCKETS = ["correct", "miscompile", "tbd", "rejects-valid", "accepts-invalid", "crash",
           "timeout", "other"]
RUN_PY_OTHER = {2: "gcc rejects the reference", 4: "linking our object failed",
                7: "UB in the test (sanitizer)", 8: "UB in the test (-O0/-O2 differ)"}


def classify(case: Case) -> tuple[str, str]:
    """(bucket, message) for one corpus case."""
    src = case.path()
    kind, msg = chellsey(src, case.std)
    if kind in ("crash", "timeout"):
        return kind, msg
    if case.mode == "reject":
        if kind != "ok":
            return "correct", msg
        if gcc_ok(src, [*std_flags(case.std), "-pedantic-errors", "-fsyntax-only"]):
            return "other", "invalid test, but gcc -pedantic-errors accepts it"
        return "accepts-invalid", ""
    if kind == "tbd":
        return "tbd", msg
    if kind == "reject":
        if gcc_ok(src, [*std_flags(case.std), "-fsyntax-only"]):
            return "rejects-valid", msg
        return "other", f"gcc rejects it too: {msg}"
    if case.mode == "compile":
        return "correct", ""
    code, _, _ = run([sys.executable, RUN_PY, src], 300, env={**os.environ, "CC_BIN": str(BIN)})
    if code == 0:
        return "correct", ""
    if code == 5:
        return "miscompile", ""
    return "other", RUN_PY_OTHER.get(code, f"run.py exit {code}")


def sweep(names, jobs):
    bin_hash = build()
    # the classifier is part of the key too: run.py and this script
    runpy_hash = sha256(RUN_PY.read_bytes() + Path(__file__).read_bytes())
    (CACHE / "sweep").mkdir(parents=True, exist_ok=True)
    report = {"chellsey_sha256": bin_hash, "corpora": {}}
    for name in names:
        fetch(name)
        todo = cases(name)
        # results are cached per (binary, run.py, case text): a rerun only
        # redoes what changed, and an interrupted sweep resumes
        log = CACHE / "sweep" / f"{name}.jsonl"
        seen = {}
        if log.is_file():
            for line in log.read_text().splitlines():
                rec = json.loads(line)
                seen[rec["key"]] = rec
        def key(c):
            return sha256(f"{bin_hash}\0{runpy_hash}\0{c.mode}\0{c.std}\0".encode() + c.text())
        keyed = [(c, key(c)) for c in todo]
        fresh = [(c, k) for c, k in keyed if k not in seen]
        print(f"{name}: {len(todo)} files, {len(todo) - len(fresh)} cached", flush=True)
        lock = threading.Lock()

        def one(ck):
            c, k = ck
            bucket, msg = classify(c)
            rec = {"key": k, "rel": c.rel, "mode": c.mode, "bucket": bucket, "msg": msg}
            with lock, log.open("a") as f:
                f.write(json.dumps(rec) + "\n")
                seen[k] = rec
            return rec

        with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
            for i, _ in enumerate(pool.map(one, fresh), 1):
                if i % 100 == 0 or i == len(fresh):
                    print(f"  {i}/{len(fresh)}", flush=True)
        recs = [seen[k] for _, k in keyed]
        log.write_text("".join(json.dumps(r) + "\n" for r in recs))  # compact
        counts = {b: 0 for b in BUCKETS}
        groups = {}
        for r in recs:
            counts[r["bucket"]] += 1
            groups.setdefault(r["bucket"], {}).setdefault(r["msg"], []).append(r["rel"])
        report["corpora"][name] = {"commit": CORPORA[name].commit, "counts": counts, "groups": groups}
    out = CACHE / "sweep" / "report.json"
    out.write_text(json.dumps(report, indent=1))
    for name, r in report["corpora"].items():
        total = sum(r["counts"].values())
        print(f"\n== {name} ({total} files)")
        for b in BUCKETS:
            print(f"  {b:16} {r['counts'][b]}")
        for b in ("crash", "timeout", "miscompile", "accepts-invalid", "rejects-valid", "tbd", "other"):
            ranked = sorted(r["groups"].get(b, {}).items(), key=lambda kv: -len(kv[1]))
            for msg, rels in ranked[:8]:
                print(f"    {b}: {len(rels):4}x {msg or '-'}  (e.g. {rels[0]})")
    print(f"\nreport: {out}")


# -- crash fuzzing -----------------------------------------------------------

HARNESS = """#!/bin/sh
# tree-crasher counts exit codes >= 128 as crashes, so a signal (and the
# KILL of a hang) reaches it as one, while chellsey's panics and internal
# errors are matched on stderr. The address-space cap (KiB) turns a runaway
# allocation into an abort, a crash like any other, instead of an OOM.
ulimit -v {kib}
timeout -s KILL {t} {bin} "$1" -o /dev/null >/dev/null
s=$?
[ $s -eq 137 ] && echo "chellsey-fuzz: timeout" >&2
exit $s
"""


def harvest(raw: Path, ignore=None):
    """Re-run every tree-crasher output, file it under its crash signature,
    and keep the smallest reproducer per signature."""
    index_path = FINDINGS / "index.json"
    index = json.loads(index_path.read_text()) if index_path.is_file() else {}
    for f in sorted(raw.glob("tree-crasher-*.out")):
        if time.time() - f.stat().st_mtime < 2:
            continue  # possibly still being written
        data = f.read_bytes()
        kind, sig = chellsey(f, timeout=3)
        for sib in (f, f.with_suffix(".stdout"), f.with_suffix(".stderr")):
            sib.unlink(missing_ok=True)
        if kind not in ("crash", "timeout") or ignore and re.search(ignore, sig):
            continue
        if sig == f"signal {signal.SIGKILL.value}":  # the OOM killer's (a timeout is "timeout")
            print(f"harvest: chellsey was SIGKILLed (OOM?) on {f.name}; not filed", flush=True)
            continue
        entry = index.setdefault(sig, {"dir": sha256(sig.encode())[:12], "hits": 0, "size": None})
        entry["hits"] += 1
        d = FINDINGS / entry["dir"]
        d.mkdir(parents=True, exist_ok=True)
        if entry["size"] is None or len(data) < entry["size"]:
            entry["size"] = len(data)
            (d / "input.c").write_bytes(data)
            (d / "signature.txt").write_text(sig + "\n")
    index_path.write_text(json.dumps(index, indent=1))
    return index


def crash(minutes, jobs, ignore):
    build()
    work = CACHE / "crash"
    raw = work / "raw"
    for d in (raw, FINDINGS):
        d.mkdir(parents=True, exist_ok=True)
    # re-file earlier findings against this build: fixed bugs drop out, and
    # a refined signature regroups them
    # (only its own <hash>/ directories: fuzz/findings/csmith/ and the rest stay)
    ours = [d for d in FINDINGS.iterdir() if d.is_dir() and re.fullmatch(r"[0-9a-f]{12}", d.name)]
    for i, old in enumerate(sorted(d / "input.c" for d in ours if (d / "input.c").is_file())):
        os.replace(old, raw / f"tree-crasher-old{i}.out")
        os.utime(raw / f"tree-crasher-old{i}.out", (0, 0))
    for old in ours:
        if old.is_dir():
            for f in old.iterdir():
                f.unlink()
            old.rmdir()
    (FINDINGS / "index.json").unlink(missing_ok=True)
    index = harvest(raw, ignore)
    if minutes > 0:
        fuzz_for(minutes, jobs, ignore, work, raw)
        time.sleep(2)
        index = harvest(raw, ignore)
    print(f"{len(index)} distinct crash findings")
    for sig, e in sorted(index.items(), key=lambda kv: -kv[1]["hits"]):
        print(f"{e['hits']:6}x {sig}\n        {FINDINGS / e['dir'] / 'input.c'} ({e['size']} bytes)")


def fuzz_for(minutes, jobs, ignore, work: Path, raw: Path):
    """Run tree-crasher-c for `minutes`, harvesting its outputs as it goes."""
    seeds = work / "seeds"
    seeds.mkdir(exist_ok=True)
    # tree-crasher reads one flat directory: link every seed in, flattened
    roots = [("t", ROOT / "c_test_files")] + [
        (n, CACHE / "corpora" / n) for n in CORPORA if (CACHE / "corpora" / n).is_dir()]
    for tag, top in roots:
        for p in c_files(top):
            link = seeds / f"{tag}__{p.relative_to(top).as_posix().replace('/', '__')}"
            if p.stat().st_size < 65536 and not link.is_symlink():
                link.symlink_to(p)
    harness = work / "harness.sh"
    harness.write_text(HARNESS.format(t=3, bin=shlex.quote(str(BIN)), kib=MEM_LIMIT >> 10))
    harness.chmod(0o755)
    regex = r"panicked at|internal compiler error|internal:|overflowed its stack|chellsey-fuzz: timeout"
    cmd = ["tree-crasher-c", "--interesting-stderr", regex, "--timeout", "5000",
           "--max-size", "65536", "--jobs", str(jobs), str(seeds), "--", str(harness), "@@"]
    if ignore:
        cmd[1:1] = ["--uninteresting-stderr", ignore]
    print("$ " + shlex.join(cmd), flush=True)
    # tree-crasher itself measured ~230 MiB of address space at 2 jobs; the
    # harness's ulimit -v caps each chellsey it runs anyway
    cmd = ["prlimit", f"--as={MEM_LIMIT}", "--", *cmd]
    with (work / "tree-crasher.log").open("wb") as log:
        p = subprocess.Popen(cmd, cwd=raw, stdout=log, stderr=log, start_new_session=True)
        deadline = time.time() + minutes * 60
        try:
            while time.time() < deadline and p.poll() is None:
                time.sleep(min(30, max(0, deadline - time.time())))
                index = harvest(raw, ignore)
                print(f"[{time.strftime('%H:%M:%S')}] {len(index)} distinct findings", flush=True)
        finally:
            for sig in (signal.SIGTERM, signal.SIGKILL):  # it never exits by itself
                try:
                    os.killpg(p.pid, sig)
                except ProcessLookupError:
                    break
                time.sleep(2)
            p.wait()
    for sig, e in sorted(index.items(), key=lambda kv: -kv[1]["hits"]):
        print(f"{e['hits']:6}x {sig}\n        {FINDINGS / e['dir'] / 'input.c'} ({e['size']} bytes)")


# -- reduction ---------------------------------------------------------------

def interesting(mode, src: Path, target) -> bool:
    """The C-Vise interestingness check for one candidate."""
    std = header_std(src.read_text(errors="replace"))
    if mode == "crash":
        kind, sig = chellsey(src, std)
        if kind not in ("crash", "timeout") or sig != target:
            return False
        return gcc_ok(src, [f"-std={std or 'c23'}", "-pedantic-errors", "-fsyntax-only"])
    if mode == "rejects-valid":
        if chellsey(src, std) != ("reject", target):
            return False
        iso = ["-pedantic-errors"] if std and std.startswith("c") else []
        return gcc_ok(src, [*std_flags(std), *iso, "-fsyntax-only"])
    # miscompile: no uninitialized reads and no UB (which run.py's sanitizer
    # screen turns into exits 7/8), and still differing from gcc
    if not ub_guard(src, std_flags(std)):
        return False
    env = {**os.environ, "CC_BIN": str(BIN)}
    return run([sys.executable, RUN_PY, src], 300, env=env)[0] == 5


def ub_guard(src: Path, flags, run_timeout=5) -> bool:
    """The static half of a miscompile reduction's UB screen: gcc -O2 finds
    no uninitialized read, missing return or out-of-bounds access, and the
    program behaves the same whether its locals start zeroed or patterned.
    Reductions need it on top of the sanitizers, which miss such reads."""
    checks = ["-Wall", "-Werror=uninitialized", "-Werror=maybe-uninitialized",
              "-Werror=return-type", "-Werror=sequence-point", "-Werror=array-bounds",
              "-Werror=aggressive-loop-optimizations"]
    if not gcc_ok(src, [*flags, "-O2", *checks, "-c", "-o", "/dev/null"]):
        return False
    with tempfile.TemporaryDirectory() as tmp:
        seen = set()
        for init in ("zero", "pattern"):
            exe = Path(tmp) / init
            if not gcc_ok(src, [*flags, "-fuse-ld=mold", "-O0",
                                f"-ftrivial-auto-var-init={init}", "-o", exe]):
                return False
            seen.add(run(["prlimit", f"--as={MEM_LIMIT}", "--", exe], run_timeout)[:3])
        return len(seen) == 1  # else the program reads something uninitialized


def reduce(file: Path, mode, name, jobs):
    build()
    case = find_case(file)
    start = case.text() if case else file.read_bytes()
    stem = name or (f"{case.corpus}-{Path(case.rel).stem}-{mode}" if case else f"{file.stem}-{mode}")
    work = CACHE / "reduce" / stem
    work.mkdir(parents=True, exist_ok=True)
    cfile = work / f"{stem}.c"
    cfile.write_bytes(start)
    std = header_std(start.decode(errors="replace"))
    kind, msg = chellsey(cfile, std)
    target = None if mode == "miscompile" else msg
    if not interesting(mode, cfile, target):
        sys.exit(f"{file} is not interesting as {mode} (chellsey: {kind}: {msg}); nothing to reduce")
    (work / "target.json").write_text(json.dumps({"mode": mode, "target": target}))
    script = work / "interesting.sh"
    script.write_text("#!/bin/sh\nexec python3 " + shlex.join(
        [str(Path(__file__).resolve()), "check", str(work / "target.json"), cfile.name]) + "\n")
    script.chmod(0o755)
    if subprocess.run(["cvise", "--n", str(jobs), str(script), cfile.name], cwd=work).returncode:
        sys.exit("cvise failed")
    print(f"reduced: {cfile} ({len(start)} -> {cfile.stat().st_size} bytes)")
    if case:  # external corpus: never keep the reduced text, only a recipe
        recipe = derive(case.original.read_bytes(), cfile.read_bytes(), stem, mode, case)
        write_recipe(recipe, RECIPES / f"{stem}.json")
        assert apply(recipe, case.original.read_bytes()) == cfile.read_bytes()
        print("round trip ok: the recipe rebuilds the reduced file byte for byte")
    else:  # e.g. a tree-crasher finding, spliced from every seed corpus
        print("not from one corpus file: rewrite it in your own words before committing it")


# -- recipes -----------------------------------------------------------------

TOKEN = re.compile(r"\s+|[A-Za-z_]\w*|\d\w*|.", re.S)


def derive(orig: bytes, red: bytes, name, kind, case=None, source=None) -> dict:
    """A recipe rebuilding `red` from `orig`: keep-ranges for each run of
    tokens the two share, our text for the rest."""
    o, r = orig.decode("latin-1"), red.decode("latin-1")
    ot = [m.span() for m in TOKEN.finditer(o)]
    rt = [m.span() for m in TOKEN.finditer(r)]
    sm = difflib.SequenceMatcher(None, [o[a:b] for a, b in ot], [r[a:b] for a, b in rt],
                                 autojunk=False)
    edits = []

    def emit(e):
        if edits and isinstance(e, str) and isinstance(edits[-1], str):
            edits[-1] += e
        elif edits and isinstance(e, list) and isinstance(edits[-1], list) and edits[-1][1] == e[0]:
            edits[-1][1] = e[1]
        else:
            edits.append(e)

    for tag, i1, i2, j1, j2 in sm.get_opcodes():
        if tag == "equal":
            a, b = ot[i1][0], ot[i2 - 1][1]
            # a stray space or brace is cheaper written out than referenced
            emit(o[a:b] if b - a <= 3 and not re.search(r"\w", o[a:b]) else [a, b])
        elif j2 > j1:
            emit(r[rt[j1][0]:rt[j2 - 1][1]])
    if case:
        corpus = CORPORA[case.corpus]
        source = {"repo": corpus.url, "commit": corpus.commit, "path": case.rel}
    recipe = {"name": name, "kind": kind, "source": {**source, "sha256": sha256(orig)},
              "edits": edits, "result_sha256": sha256(red)}
    kept = sum(e[1] - e[0] for e in edits if isinstance(e, list))
    authored = sum(len(e) for e in edits if isinstance(e, str))
    print(f"recipe {name}: {len(edits)} edits, {kept} bytes kept from {len(orig)}, "
          f"{authored} bytes authored")
    return recipe


def apply(recipe, orig: bytes) -> bytes:
    if sha256(orig) != recipe["source"]["sha256"]:
        raise ValueError(f"{recipe['name']}: upstream {recipe['source']['path']} changed")
    out = []
    for e in recipe["edits"]:
        if isinstance(e, str):
            out.append(e.encode("latin-1"))
        else:
            a, b = e
            if not 0 <= a <= b <= len(orig):
                raise ValueError(f"{recipe['name']}: keep-range {e} out of bounds")
            out.append(orig[a:b])
    data = b"".join(out)
    if sha256(data) != recipe["result_sha256"]:
        raise ValueError(f"{recipe['name']}: result hash mismatch")
    return data


def write_recipe(recipe, path: Path):
    path.parent.mkdir(parents=True, exist_ok=True)
    # one edit per line: reviewable diffs, still plain JSON
    edits = ",\n  ".join(json.dumps(e) for e in recipe["edits"])
    head = {k: v for k, v in recipe.items() if k != "edits"}
    path.write_text(json.dumps(head, indent=1)[:-2] + f',\n "edits": [\n  {edits}\n ]\n}}\n')
    print(f"wrote {path}")


def cached_original(source) -> Path | None:
    for name, c in CORPORA.items():
        local = CACHE / "corpora" / name / source["path"]
        if c.url == source["repo"] and c.commit == source["commit"] and local.is_file():
            return local
    return None


def original_of(source, cached_only=False) -> bytes:
    """The pinned upstream file: from the corpus cache, else downloaded."""
    if local := cached_original(source):
        return local.read_bytes()
    if cached_only:
        raise FileNotFoundError(source["path"])
    cached = CACHE / "files" / source["sha256"]
    if not cached.is_file():
        owner_repo = source["repo"].removeprefix("https://github.com/")
        url = f"https://raw.githubusercontent.com/{owner_repo}/{source['commit']}/{source['path']}"
        with urllib.request.urlopen(url, timeout=60) as resp:
            data = resp.read()
        cached.parent.mkdir(parents=True, exist_ok=True)
        cached.write_bytes(data)
    return cached.read_bytes()


def materialize(paths, out: Path, check: bool, jobs: int, cached_only=False):
    recipes = [json.loads(Path(p).read_text()) for p in paths or sorted(RECIPES.glob("*.json"))]
    if cached_only:
        for name, corpus in CORPORA.items():
            repo = CACHE / "corpora" / name
            if not (repo / ".git").exists() or subprocess.run(
                ["git", "-C", repo, "rev-parse", "HEAD"], capture_output=True, text=True,
            ).stdout.strip() != corpus.commit:
                print(f"pinned corpus {name} missing from {CACHE / 'corpora'}; use --fetch")
                return 3
        for recipe in recipes:
            if cached_original(recipe["source"]) is None:
                print(f"cached corpus file missing for {recipe['name']}; use --fetch")
                return 3

    out.mkdir(parents=True, exist_ok=True)
    built = []
    for recipe in recipes:
        dest = out / f"{recipe['name']}.c"
        dest.write_bytes(apply(recipe, original_of(recipe["source"], cached_only)))
        built.append((recipe, dest))
        print(f"materialized {dest}")
    if not check:
        return 0
    build()

    def one(item):  # passes once the bug is fixed
        recipe, dest = item
        if recipe["kind"] == "miscompile":
            env = {**os.environ, "CC_BIN": str(BIN)}
            return run([sys.executable, RUN_PY, dest], 300, env=env)[0] == 0
        return chellsey(dest, header_std(dest.read_text(errors="replace")))[0] == "ok"

    with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        results = list(pool.map(one, built))
    for (recipe, dest), ok in zip(built, results):
        print(f"{'PASS' if ok else 'FAIL'} {recipe['kind']:13} {dest}")
    return 0 if all(results) else 1


# -- csmith differential campaign --------------------------------------------

CSMITH = FINDINGS / "csmith"
CSMITH_INCLUDE = os.environ.get("CSMITH_INCLUDE", "")
REFCLANG = os.environ.get("REFCLANG", "")
REFCLANG_FLAGS = shlex.split(os.environ.get("REFCLANG_FLAGS", ""))
FLAG_SETS = ("-O0", "-O2", "--passes=default --regalloc-stress=spill-all",
             "--regalloc-stress=restricted3", "--regalloc-stress=shuffle:42 --passes=default",
             "--virtual-cfg")
# Csmith option profiles, used in turn by seed (seed % len), each Csmith's
# defaults (__int128 is already off; packed structs, `#pragma pack(1)`, on)
# minus what chellsey lacks:
# - pointers, in a third of the seeds: chellsey rejected a pointer
#   conversion between signed and unsigned pointees (`int *` = `unsigned
#   int *`), which gcc only warns about: 135 of seeds 1-200 with pointers on
#   (measured 2026-12-17), 0 of 200 with --no-pointers. (None of seeds
#   1-310 was rejected on 2026-12-18's main, so this may be obsolete.)
# - floating point, in a third of the seeds (`--float`: float and double
#   variables and arithmetic, hashed by their bytes, so -0.0 and +0.0
#   differ). For the references to agree with each other and with what
#   chellsey must do (SSE2 scalar arithmetic, every operation rounded to its
#   type, FLT_EVAL_METHOD 0), they are built with REF_FP/GCC_FP below.
#   Without pointers: with them, csmith 2.4 --float assigns `float *` to
#   `int32_t *`, a constraint violation gcc rejects (3 of seeds 1-6 even
#   with CRC_BYTES' cast, measured 2026-12-18), so such seeds only cost a
#   discarded reference.
# --csmith-opts (repeatable, one profile each) replaces these.
CSMITH_PROFILES = ((), ("--no-pointers",), ("--float", "--no-pointers"))
# Floating point as ISO C without FP_CONTRACT and x86-64's psABI have it: no
# a*b+c fused into one rounding (by default gcc fuses any it finds and
# clang those within one expression, wherever the target has FMA, as
# -march=native would give; off spells out what chellsey must match), and
# no excess precision (gcc's standard mode; SSE2 has none anyway).
REF_FP = ("-ffp-contract=off",)
GCC_FP = ("-fexcess-precision=standard",)
# csmith hashes a float or double by its bytes, passing `&g` to csmith.h's
# transparent_crc_bytes(char *, ...) without a cast: a constraint violation
# that gcc 14+ (and chellsey) reject, in all but 40 of --float seeds 1-300
# (2026-12-18). The cast makes every program valid C, for every compiler.
CRC_BYTES = re.compile(r"\btransparent_crc_bytes\s*\(\s*&")
CRC_BYTES_CAST = "transparent_crc_bytes((char *)&"
# the screen's sanitizers; float-cast-overflow (a float converted to an
# integer type that cannot hold it, UB) is not part of `undefined`
SCREEN_SANITIZE = ("-fsanitize=undefined,float-cast-overflow,address", "-fno-sanitize-recover=all")
# as run.py links: libm (csmith's float wrappers call fabs, which gcc inlines
# and chellsey may not) and libatomic, both only as needed
LINK_LIBS = ("-Wl,--push-state,--as-needed", "-lm", "-latomic", "-Wl,--pop-state")
OUTPUT_LIMIT = 64 << 20  # bytes a child may write (RLIMIT_FSIZE): its stdout/stderr go to files
SANITIZER_REPORT = re.compile(r"^\S+:\d+:\d+: runtime error: |^==\d+==ERROR: \w+Sanitizer", re.M)
LIVE = set()  # children in flight, so a signal can kill them
LIVE_LOCK = threading.Lock()
STOP = threading.Event()


class Interrupted(Exception):
    """The campaign is stopping: a signal arrived while a seed was in flight."""


class OomKilled(Exception):
    """A child died of a SIGKILL this script did not send: the kernel's OOM
    killer, at the enclosing scope's MemoryMax (the address-space cap makes
    allocations fail instead, which aborts). Not the program's fault, so the
    seed is discarded as `oom-killed` rather than filed as a crash."""


def kill(p):
    try:
        os.killpg(p.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass


def limited(cmd, timeout, tmp: Path, mem=MEM_LIMIT, env=None):
    """(returncode, stdout, stderr, seconds) of `cmd` under prlimit: at most
    `mem` bytes of address space (None for a sanitized binary, which needs
    terabytes of shadow: then any inherited soft cap is lifted), at most
    OUTPUT_LIMIT bytes of output (to files in `tmp`), and `timeout` seconds;
    returncode is None on a timeout (the whole process group is killed) and
    negative for a signal. A SIGKILL from elsewhere raises OomKilled.
    prlimit(1), not preexec_fn, which is unsafe with worker threads."""
    caps = [f"--fsize={OUTPUT_LIMIT}", f"--as={mem}" if mem else f"--as={hard_as()}"]
    if STOP.is_set():
        raise Interrupted
    fo, out_path = tempfile.mkstemp(dir=tmp, prefix="out-")
    fe, err_path = tempfile.mkstemp(dir=tmp, prefix="err-")
    # TMPDIR too: a compiler killed mid-run leaves its temp files where the
    # seed's directory takes them away
    env = {**(env or os.environ), "TMPDIR": str(tmp)}
    start = time.monotonic()
    try:
        p = subprocess.Popen(["prlimit", *caps, "--", *map(str, cmd)], stdin=subprocess.DEVNULL,
                             stdout=fo, stderr=fe, start_new_session=True, env=env)
    finally:
        os.close(fo)
        os.close(fe)
    with LIVE_LOCK:
        LIVE.add(p)
    if STOP.is_set():
        kill(p)
    try:
        code = p.wait(timeout)
    except subprocess.TimeoutExpired:
        kill(p)
        p.wait()
        code = None
    finally:
        with LIVE_LOCK:
            LIVE.discard(p)
    secs = time.monotonic() - start
    out, err = Path(out_path).read_bytes(), Path(err_path).read_bytes()
    os.unlink(out_path)
    os.unlink(err_path)
    if STOP.is_set():
        raise Interrupted
    if code == -signal.SIGKILL:
        raise OomKilled(Path(str(cmd[0])).name)
    return code, out, err, secs


@dataclass(frozen=True)
class Campaign:
    bin: str
    flag_sets: tuple = FLAG_SETS
    csmith_profiles: tuple = CSMITH_PROFILES
    mem: int = MEM_LIMIT
    compile_timeout: float = 60  # per chellsey compile and link
    ref_timeout: float = 120  # per reference build (the sanitized -O1 one is the slow one)
    run_timeout: float = 5  # per reference run; slower programs are discarded
    run_factor: float = 20  # chellsey's binaries get this multiple of the reference's time,
    run_floor: float = 10  # but never less than this


def flag_label(flags: str) -> str:
    """A flag set's short name, for bucket names: `passes,spill-all`."""
    parts = []
    for t in shlex.split(flags):
        t = t.lstrip("-").removeprefix("regalloc-stress=")
        parts.append("passes" if t == "passes=default" else t.replace("=", ":"))
    return re.sub(r"[^\w.:,-]", "_", ",".join(parts)) or "plain"


def slug(sig: str) -> str:
    """A signature as a directory name: readable, and unique by its hash."""
    return re.sub(r"[^\w.,:+-]+", "_", sig).strip("_")[:72] + "-" + sha256(sig.encode())[:8]


def csmith_version() -> str:
    return subprocess.run(["csmith", "--version"], stdout=subprocess.PIPE, text=True).stdout.strip()


def reference(c: Campaign, src: Path, tmp: Path):
    """The reference behaviour of one program, {exit, stdout, secs, ...}, if
    gcc -O0 and clang -O0 agree on it in time and gcc -O1's UBSan+ASan build
    reports nothing and behaves the same; else why the program is discarded."""
    common = ["-std=gnu23", "-w", "-I", CSMITH_INCLUDE, "-fuse-ld=mold", *REF_FP, src, *LINK_LIBS]
    builds = [("gcc", [REFCC, *REFCC_FLAGS, *common, *GCC_FP, "-O0"]),
              ("clang", [REFCLANG, *REFCLANG_FLAGS, *common, "-O0"]),
              ("screen", [REFCC, *REFCC_FLAGS, *common, *GCC_FP, "-O1", *SCREEN_SANITIZE])]
    runs = {}
    for name, cmd in builds:  # each run right after its build: a slow program costs one build
        code, _, err, _ = limited([*cmd, "-o", tmp / f"ref-{name}"], c.ref_timeout, tmp, c.mem)
        if code is None:
            return "ref-build-timeout"
        if code != 0:
            lines = ANSI.sub("", err.decode(errors="replace")).splitlines()
            first = next((ln for ln in lines if "error" in ln), lines[0] if lines else "?")
            return f"ref-build-failed: {name}: {first.replace(f'{src}:', '')[:160]}"
        if name == "screen":
            break
        code, out, _, secs = limited([tmp / f"ref-{name}"], c.run_timeout, tmp, c.mem)
        if code is None:
            return "ref-timeout"
        if code < 0:
            return "ref-crash"
        runs[name] = (code, out, secs)
    if runs["gcc"][:2] != runs["clang"][:2]:
        return "ref-disagree: gcc %s %r, clang %s %r" % (
            runs["gcc"][0], runs["gcc"][1][:60], runs["clang"][0], runs["clang"][1][:60])
    # ASan reserves terabytes of address space, so instead of RLIMIT_AS its
    # own RSS cap (and the timeout) bound the screen; options as run.py's
    env = {k: v for k, v in os.environ.items() if not k.endswith("SAN_OPTIONS")}
    env["ASAN_OPTIONS"] = f"detect_leaks=0:hard_rss_limit_mb={c.mem >> 20}"
    code, out, err, _ = limited([tmp / "ref-screen"], 4 * c.run_timeout, tmp, None, env)
    text = err.decode(errors="replace").replace(f"{tmp}/", "")
    if code is None:
        return "screen-timeout"
    if "rss limit exhausted" in text:
        return "screen-oom"
    if m := SANITIZER_REPORT.search(text):
        return "ub-screen: " + text[m.start():].split("\n", 1)[0][:200]
    if (code, out) != runs["gcc"][:2]:
        return "screen-differs"
    return {"exit": code, "stdout": out, "secs": max(runs["gcc"][2], runs["clang"][2]),
            "gcc_secs": runs["gcc"][2], "clang_secs": runs["clang"][2]}


def chellsey_case(c: Campaign, src: Path, tmp: Path, flags: str, ref) -> dict:
    """Compile, link and run `src` with chellsey under one flag set; its
    verdict against the reference, with what a finding needs to show."""
    d = Path(tempfile.mkdtemp(dir=tmp, prefix="ch-"))
    obj, exe = d / "prog.o", d / "prog"
    names = {str(src): "prog.c", str(obj): "prog.o", str(exe): "./prog"}
    compile_cmd = [c.bin, *shlex.split(flags), "-w", "-I", CSMITH_INCLUDE, src, "-o", obj]
    link_cmd = [REFCC, *REFCC_FLAGS, "-fuse-ld=mold", "-z", "noexecstack", obj, *LINK_LIBS, "-o", exe]
    shown = [shlex.join(names.get(str(a), str(a)) for a in cmd) for cmd in (compile_cmd, link_cmd)]
    rec = {"flags": flags, "label": flag_label(flags), "verdict": "ok", "signature": "",
           "commands": shown}

    def done(v, sig=""):
        rec.update(verdict=v, signature=sig)
        return rec

    code, _, err, secs = limited(compile_cmd, c.compile_timeout, tmp, c.mem)
    rec["compile_secs"] = round(secs, 2)
    rec["compile_stderr"] = ANSI.sub("", err[:65536].decode(errors="replace"))
    kind, msg = verdict(code, err)
    if kind == "timeout":
        return done("compile-timeout")
    if code and "memory allocation of" in rec["compile_stderr"]:
        return done("compile-crash", f"out of memory (address space capped at {c.mem >> 20} MiB)")
    if kind == "crash":
        return done("compile-crash", msg)
    if kind in ("tbd", "reject"):  # every type name masked: one rule, one bucket
        return done("compile-reject", re.sub(r"`[^`]*`", "`_`", msg))
    if not obj.is_file():
        return done("compile-crash", "exit 0 without an object")
    if ref is None:  # compile only (a reduction's quick check of a compile bucket)
        return rec
    code, _, err, _ = limited(link_cmd, c.compile_timeout, tmp, c.mem)
    if code != 0:
        lines = ANSI.sub("", err.decode(errors="replace")).strip().splitlines() or ["?"]
        return done("compile-crash", "link failed: " + norm(next((ln for ln in lines if "error" in ln), lines[0])))
    limit = max(c.run_floor, c.run_factor * ref["secs"])
    code, out, _, secs = limited([exe], limit, tmp, c.mem)
    rec.update(exit=code, stdout=out[:65536].decode(errors="replace"), run_secs=round(secs, 2),
               run_limit=round(limit, 1))
    if code is None:
        return done("run-timeout")
    if code < 0:
        try:
            return done("run-crash", signal.Signals(-code).name)
        except ValueError:
            return done("run-crash", f"signal {-code}")
    # what differs splits wrong-output buckets a little: a different exit
    # status (with or without the checksum) or only the checksum
    if code != ref["exit"]:
        return done("wrong-output", "exit")
    if out != ref["stdout"]:
        return done("wrong-output", "checksum")
    return rec


def seed_buckets(results, flag_sets) -> dict:
    """The buckets one seed's failing flag sets fall into: crashes and
    rejects by their signature, everything else by which flag sets fail,
    run crashes and wrong output also by how (`SIGSEGV@O2`, `exit@all`)."""
    groups = {}
    for r in results:
        if r["verdict"] != "ok":
            groups.setdefault((r["verdict"], r["signature"]), []).append(r["label"])
    out = {}
    for (v, sig), labels in groups.items():
        which = "all" if len(labels) == len(flag_sets) > 1 else "+".join(labels)
        name = slug(sig) if v in ("compile-crash", "compile-reject") else (
            f"{sig}@{which}" if v in ("run-crash", "wrong-output") else which)
        out[f"{v}/{name}"] = {"verdict": v, "signature": name if v != "compile-crash" and
                              v != "compile-reject" else sig, "labels": labels}
    return out


def csmith_seed(c: Campaign, seed: int, mutate=None) -> dict:
    """Generate, screen and test one seed, in a temp dir of its own that is
    gone afterwards. `mutate` edits the program first (for --self-test)."""
    tmp = Path(tempfile.mkdtemp(prefix=f"chellsey-csmith-{seed}-"))
    try:
        src = tmp / "prog.c"
        profile = c.csmith_profiles[seed % len(c.csmith_profiles)]
        gen = ["csmith", "--seed", str(seed), *profile, "-o"]
        if limited([*gen, src], 120, tmp, c.mem)[0] != 0 or not src.is_file():
            return {"seed": seed, "status": "discard", "reason": "csmith-failed"}
        src.write_text(CRC_BYTES.sub(CRC_BYTES_CAST, src.read_text()))
        if mutate:
            src.write_text(mutate(src.read_text()))
        ref = reference(c, src, tmp)
        if isinstance(ref, str):
            reason, _, detail = ref.partition(": ")
            return {"seed": seed, "status": "discard", "reason": reason, "detail": detail}
        results = [chellsey_case(c, src, tmp, f, ref) for f in c.flag_sets]
        buckets = seed_buckets(results, c.flag_sets)
        return {"seed": seed, "status": "finding" if buckets else "ok",
                "csmith": shlex.join([*gen, "prog.c"]), "program": src.read_bytes() if buckets else b"",
                "ref": ref, "results": results, "buckets": buckets}
    except Interrupted:
        return {"seed": seed, "status": "interrupted"}
    except OomKilled as e:
        return {"seed": seed, "status": "discard", "reason": "oom-killed", "detail": f"{e} (SIGKILL)"}
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def write_finding(d: Path, res, key, bucket, c: Campaign, meta):
    d.mkdir(parents=True, exist_ok=True)
    ref = res["ref"]
    (d / "prog.c").write_bytes(res["program"])
    (d / "csmith.txt").write_text(f"{meta['csmith']}\n$ {res['csmith']}\n"
                                  "then every `transparent_crc_bytes(&x` became "
                                  "`transparent_crc_bytes((char *)&x` (see CRC_BYTES in fuzz.py)\n")
    (d / "reference.txt").write_text(
        f"gcc -O0 ({ref['gcc_secs']:.2f}s) and clang -O0 ({ref['clang_secs']:.2f}s) agree; "
        f"gcc -O1 UBSan+ASan screen clean\nexit {ref['exit']}\nstdout:\n"
        + ref["stdout"].decode(errors="replace"))
    verdicts, cmds = [], [
        "# in this directory, inside `nix develop .#fuzz` (which sets REFCC/REFCC_FLAGS):"]
    for r in res["results"]:
        verdicts.append(f"{r['label']:24} {r['verdict']} {r['signature']}".rstrip())
        if r["verdict"] == "ok":
            continue
        compile_cmd, link_cmd = r["commands"]
        cmds += ["", f"# {r['label']}: {r['verdict']} {r['signature']}".rstrip(), compile_cmd,
                 link_cmd.replace(shlex.join([REFCC, *REFCC_FLAGS]), '"$REFCC" $REFCC_FLAGS'),
                 f"( ulimit -v {c.mem >> 10}; timeout {r.get('run_limit', c.run_floor)} ./prog; echo exit $? )"]
        body = [f"$ {compile_cmd}", f"compile: {r['compile_secs']}s", r["compile_stderr"]]
        if "exit" in r:
            body += [f"run: exit {r['exit']} after {r['run_secs']}s (limit {r['run_limit']}s)",
                     "stdout:", r["stdout"]]
        (d / f"chellsey-{r['label']}.txt").write_text("\n".join(body) + "\n")
    (d / "verdicts.txt").write_text("\n".join(verdicts) + "\n")
    (d / "command.txt").write_text("\n".join(cmds) + "\n")
    (d / "summary.txt").write_text(
        f"seed {res['seed']}: {key} [{', '.join(bucket['labels'])}] {bucket['signature']}\n")


def disk_ok(min_free_gb) -> bool:
    findings = next(p for p in (CSMITH, *CSMITH.parents) if p.is_dir())
    paths = [findings, Path(tempfile.gettempdir())]
    return all(shutil.disk_usage(p).free >= min_free_gb * 2**30 for p in paths)


def load_state():
    p = CSMITH / "state.json"
    if p.is_file():
        return json.loads(p.read_text())
    return {"next_seed": 1, "done": [], "seeds": 0, "ok": 0, "findings": 0, "discarded": {},
            "buckets": {}, "seconds": 0.0, "runs": []}


def save_state(state, c: Campaign, meta):
    def put(name, data):
        tmp = CSMITH / f".{name}.tmp"
        tmp.write_text(json.dumps(data, indent=1))
        os.replace(tmp, CSMITH / name)
    put("state.json", state)
    put("summary.json", {
        "seeds": state["seeds"], "ok": state["ok"], "seeds_with_findings": state["findings"],
        "discarded": state["discarded"], "discard_examples": state.get("discard_examples", {}),
        "seeds_per_minute": round(60 * state["seeds"] / max(state["seconds"], 1), 2),
        "buckets": {k: {**b, "reproducer": str(CSMITH / k / str(b["kept"][0])) if b["kept"] else None}
                    for k, b in sorted(state["buckets"].items(), key=lambda kv: -kv[1]["count"])},
        "next_seed": state["next_seed"], "csmith": meta["csmith"],
        "csmith_profiles": [shlex.join(p) for p in c.csmith_profiles],
        "flag_sets": list(c.flag_sets), "chellsey": c.bin, "chellsey_sha256": meta["sha256"],
        "runs": state["runs"]})


def status_line(state, run_seeds, run_secs) -> str:
    disc = state["discarded"]
    finds = ", ".join(f"{k} {b['count']}" for k, b in
                      sorted(state["buckets"].items(), key=lambda kv: -kv[1]["count"]))
    return (f"[{time.strftime('%H:%M:%S')}] seeds {state['seeds']} "
            f"({60 * run_seeds / max(run_secs, 1):.1f}/min) | discarded {sum(disc.values())}"
            + (f" ({', '.join(f'{k} {v}' for k, v in sorted(disc.items()))})" if disc else "")
            + f" | ok {state['ok']} | findings: {finds or 'none'}")


REF_PROBE = """#include "csmith.h"
int main(void) {
    crc32_gentab();
    transparent_crc(1, "probe", 0);
    platform_main_end(crc32_context ^ 0xFFFFFFFFUL, 0);
    return 0;
}
"""
# Abort a campaign if this many seeds in a row fail to build the reference,
# rather than spinning through the whole slice discarding every seed.
REF_BUILD_FAIL_STREAK = 20


def check_reference_toolchain(mem=MEM_LIMIT) -> str | None:
    """Smoke-test all three reference builds (gcc -O0, clang -O0, gcc -O1
    UBSan+ASan) on a trivial Csmith program; return None on success or an
    error string explaining what failed."""
    probe_campaign = Campaign("", (), (), mem=mem, compile_timeout=30, ref_timeout=60, run_timeout=5)
    with tempfile.TemporaryDirectory(prefix="chellsey-ref-probe-") as d:
        tmp = Path(d)
        src = tmp / "probe.c"
        src.write_text(REF_PROBE)
        try:
            ref = reference(probe_campaign, src, tmp)
        except OomKilled as e:
            return f"oom-killed: {e} (SIGKILL)"
    if isinstance(ref, str):
        return ref
    if ref["exit"] != 0 or b"checksum =" not in ref["stdout"]:
        return f"unexpected probe output: exit={ref['exit']} stdout={ref['stdout']!r}"
    return None


def csmith_preflight(mem=MEM_LIMIT):
    missing = [what for what, ok in (
        ("csmith", shutil.which("csmith")), ("prlimit", shutil.which("prlimit")),
        ("CSMITH_INCLUDE/csmith.h", CSMITH_INCLUDE and (Path(CSMITH_INCLUDE) / "csmith.h").is_file()),
        ("REFCC", REFCC and shutil.which(REFCC)),
        ("REFCLANG", REFCLANG and shutil.which(REFCLANG))) if not ok]
    if missing:
        sys.exit(f"missing {', '.join(missing)}: re-enter `nix develop .#fuzz` (flake.nix changed?)")
    if err := check_reference_toolchain(mem):
        sys.exit(f"reference toolchain preflight failed: {err}")


def csmith_campaign(a) -> int:
    if a.status:
        state = load_state()
        report(state, state["seeds"], state["seconds"])
        return 0
    csmith_preflight(a.mem_gib << 30)
    if a.preflight:
        print("csmith preflight ok: gcc -O0, clang -O0 and gcc -O1 UBSan+ASan reference builds work")
        return 0
    binary = str(a.binary.resolve()) if a.binary else (build() and str(BIN))
    if a.self_test:
        return csmith_self_test(binary)
    if a.reset and CSMITH.is_dir():
        shutil.rmtree(CSMITH)
    CSMITH.mkdir(parents=True, exist_ok=True)
    if not disk_ok(a.min_free_gb):
        sys.exit(f"less than {a.min_free_gb} GiB free under {CSMITH} or {tempfile.gettempdir()}: not starting")
    profiles = tuple(tuple(shlex.split(o)) for o in a.csmith_opts) if a.csmith_opts else CSMITH_PROFILES
    c = Campaign(binary, tuple(a.flags or FLAG_SETS), profiles,
                 mem=a.mem_gib << 30, compile_timeout=a.compile_timeout,
                 ref_timeout=max(a.compile_timeout, 120), run_timeout=a.run_timeout)
    meta = {"csmith": "; ".join(csmith_version().splitlines()),
            "sha256": sha256(Path(binary).read_bytes())}
    state = load_state()
    if a.seed is not None and a.seed > state["next_seed"]:  # skip ahead: the resume point moves too
        state["next_seed"] = a.seed
        state["done"] = [s for s in state["done"] if s > a.seed]
    start = state["next_seed"] if a.seed is None else a.seed
    done_before = set(state["done"])
    seeds = (s for s in itertools.count(start) if s not in done_before)
    if a.count is not None:
        seeds = itertools.islice(seeds, a.count)
    shown = [shlex.join(p) or "(defaults)" for p in c.csmith_profiles]
    run = {"started": time.strftime("%Y-%m-%d %H:%M:%S"), "first_seed": start, "seeds": 0,
           "chellsey_sha256": meta["sha256"], "csmith_profiles": shown,
           "flag_sets": list(c.flag_sets), "jobs": a.jobs}
    state["runs"].append(run)
    print(f"csmith campaign: seeds from {start}, {a.jobs} jobs, {meta['csmith']}, "
          f"options by seed: {' / '.join(shown)}\n  chellsey {binary} under: "
          + " | ".join(c.flag_sets), flush=True)

    def on_signal(signum, _frame):
        if not STOP.is_set():
            print(f"\n{signal.Signals(signum).name}: stopping; killing in-flight children", flush=True)
        STOP.set()
        for p in list(LIVE):  # no lock: workers hold it, and list() of a set is atomic
            kill(p)

    handlers = {s: signal.signal(s, on_signal) for s in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)}
    deadline = time.monotonic() + a.minutes * 60 if a.minutes is not None else None
    t0 = tick = last_status = time.monotonic()
    completed, low_disk = set(done_before), False
    ref_fail_streak, ref_abort = 0, None
    try:
        with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
            inflight, exhausted = {}, False
            while True:
                stopping = (STOP.is_set() or low_disk or ref_abort is not None
                            or deadline and time.monotonic() >= deadline)
                while not stopping and not exhausted and len(inflight) < 2 * a.jobs:
                    s = next(seeds, None)
                    if s is None:
                        exhausted = True
                    else:
                        inflight[pool.submit(csmith_seed, c, s)] = s
                if not inflight:
                    break
                finished, _ = concurrent.futures.wait(
                    inflight, timeout=1, return_when=concurrent.futures.FIRST_COMPLETED)
                for f in finished:
                    s = inflight.pop(f)
                    try:
                        res = f.result()
                    except Exception:  # a harness bug: count it, show it, carry on
                        traceback.print_exc()
                        res = {"seed": s, "status": "discard", "reason": "harness-error"}
                    if res["status"] == "interrupted":
                        continue  # not done: a resumed campaign redoes it
                    completed.add(s)
                    run["seeds"] += 1
                    for key in record(state, res, c, meta, a.keep):
                        print(f"  new bucket {key} (seed {s})", flush=True)
                    if res["status"] == "discard" and res["reason"] == "ref-build-failed":
                        ref_fail_streak += 1
                        if ref_fail_streak >= REF_BUILD_FAIL_STREAK and ref_abort is None:
                            detail = res.get("detail") or "ref-build-failed"
                            ref_abort = (f"aborting after {ref_fail_streak} consecutive reference "
                                         f"build failures (last: {detail})")
                            print(f"csmith campaign: {ref_abort}", file=sys.stderr, flush=True)
                            STOP.set()
                            for p in list(LIVE):
                                kill(p)
                    else:
                        ref_fail_streak = 0
                now = time.monotonic()
                if now - last_status >= a.status_minutes * 60:
                    last_status = now
                    low_disk = not disk_ok(a.min_free_gb)
                    if low_disk:
                        print(f"less than {a.min_free_gb} GiB free: stopping", flush=True)
                    state["seconds"] += now - tick
                    tick = now
                    advance(state, completed)
                    save_state(state, c, meta)
                    print(status_line(state, run["seeds"], now - t0), flush=True)
    finally:
        for s, h in handlers.items():
            signal.signal(s, h)
        now = time.monotonic()
        state["seconds"] += now - tick
        advance(state, completed)
        save_state(state, c, meta)
    report(state, run["seeds"], now - t0)
    if a.reduce and not STOP.is_set():
        # every bucket not tried yet, this run's or earlier ones (so `--count
        # 0 --reduce` reduces without fuzzing), likeliest miscompiles first
        rank = ["wrong-output", "run-crash", "compile-crash", "run-timeout", "compile-timeout"]
        for key, b in sorted(state["buckets"].items(), key=lambda kv: (
                rank.index(kv[1]["verdict"]) if kv[1]["verdict"] in rank else len(rank))):
            if b["kept"] and not b.get("reduce_tried") and not STOP.is_set():
                csmith_reduce(c, key, b["kept"][0], b["labels"], a.reduce_minutes, a.jobs)
                b["reduce_tried"] = True
                save_state(state, c, meta)
    return 1 if ref_abort is not None else 0


def report(state, run_seeds, run_secs):
    print(status_line(state, run_seeds, run_secs))
    for key, b in sorted(state["buckets"].items(), key=lambda kv: -kv[1]["count"]):
        where = CSMITH / key / str(b["kept"][0]) if b["kept"] else "(none kept)"
        print(f"  {b['count']:6}x {key}\n          {where}")
    print(f"summary: {CSMITH / 'summary.json'}; next seed {state['next_seed']}")


def advance(state, completed):
    """Move the resume point past every seed finished in a row; seeds done
    beyond a gap (still in flight when the campaign stopped) are remembered."""
    nxt = state["next_seed"]
    done = {s for s in completed if s >= nxt}
    while nxt in done:
        done.remove(nxt)
        nxt += 1
    state["next_seed"], state["done"] = nxt, sorted(done)


def record(state, res, c: Campaign, meta, keep) -> list:
    """Count one seed's result; file it under each of its buckets, at most
    `keep` seeds per bucket. Returns the buckets it is the first of."""
    state["seeds"] += 1
    if res["status"] == "discard":
        state["discarded"][res["reason"]] = state["discarded"].get(res["reason"], 0) + 1
        examples = state.setdefault("discard_examples", {}).setdefault(res["reason"], [])
        if len(examples) < keep:  # a few seeds per reason, to check the screen's judgement
            examples.append(f"{res['seed']}: {res.get('detail', '')}".rstrip(": "))
        return []
    if res["status"] == "ok":
        state["ok"] += 1
        return []
    state["findings"] += 1
    new = []
    for key, b in res["buckets"].items():
        entry = state["buckets"].setdefault(key, {**b, "count": 0, "kept": []})
        entry["count"] += 1
        if entry["count"] == 1:
            new.append(key)
        if len(entry["kept"]) < keep:
            write_finding(CSMITH / key / str(res["seed"]), res, key, b, c, meta)
            entry["kept"].append(res["seed"])
    return new


def csmith_check(t, src: Path) -> bool:
    """C-Vise's interestingness check for a csmith bucket: the candidate is
    still a clean reference (gcc and clang agree, the sanitizers and
    ub_guard find nothing) and still falls into the same bucket."""
    c = Campaign(**{**t["campaign"], "flag_sets": tuple(t["campaign"]["flag_sets"]),
                    "csmith_profiles": tuple(map(tuple, t["campaign"]["csmith_profiles"]))})
    v = t["key"].split("/", 1)[0]
    labels = set(t["labels"])
    first = next(f for f in c.flag_sets if flag_label(f) in labels)
    tmp = Path(tempfile.mkdtemp(prefix="chellsey-csmith-check-"))
    try:
        # fail fast: most candidates lose the bug, which the bucket's first
        # flag set against plain gcc -O0 shows before the full screen runs
        quick = None
        if not v.startswith("compile-"):
            exe = tmp / "quick"
            if limited([REFCC, *REFCC_FLAGS, "-std=gnu23", "-w", "-I", CSMITH_INCLUDE, "-fuse-ld=mold",
                        *REF_FP, *GCC_FP, src, *LINK_LIBS, "-O0", "-o", exe],
                       c.ref_timeout, tmp, c.mem)[0] != 0:
                return False
            code, out, _, secs = limited([exe], c.run_timeout, tmp, c.mem)
            if code is None:
                return False
            quick = {"exit": code, "stdout": out, "secs": secs}
        if chellsey_case(c, src, tmp, first, quick)["verdict"] != v:
            return False
        if not ub_guard(src, ["-std=gnu23", "-I", CSMITH_INCLUDE]):
            return False
        ref = reference(c, src, tmp)
        if isinstance(ref, str):
            return False
        # the bucket's own flag sets first; a crash or reject bucket is named
        # by its signature alone, the others by exactly which flag sets
        # fail, which takes all of them
        order = sorted(c.flag_sets, key=lambda f: flag_label(f) not in labels)
        results = []
        for f in order:
            if v in ("compile-crash", "compile-reject") and flag_label(f) not in labels:
                break
            r = chellsey_case(c, src, tmp, f, ref)
            if r["label"] in labels and r["verdict"] != v:
                return False
            results.append(r)
        return t["key"] in seed_buckets(results, c.flag_sets)
    except OomKilled:  # says nothing about the candidate
        return False
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def csmith_reduce(c: Campaign, key, seed, labels, minutes, jobs):
    """C-Vise a bucket's first seed for at most `minutes` into reduced.c."""
    d = CSMITH / key / str(seed)
    work = CACHE / "reduce" / f"csmith-{seed}-{key.replace('/', '-')}"[:120]
    if work.is_dir():
        shutil.rmtree(work)
    work.mkdir(parents=True)
    cfile = work / "prog.c"
    cfile.write_bytes((d / "prog.c").read_bytes())
    target = {"mode": "csmith", "key": key, "labels": labels,
              "campaign": dataclasses.asdict(c)}
    (work / "target.json").write_text(json.dumps(target))
    print(f"reducing {key} (seed {seed}, at most {minutes} min) in {work}", flush=True)
    if not csmith_check(target, cfile):
        print("  not reproducible under the reduction's stricter UB guard (ub_guard); skipped", flush=True)
        return
    script = work / "interesting.sh"
    script.write_text("#!/bin/sh\nexec python3 " + shlex.join(
        [str(Path(__file__).resolve()), "check", str(work / "target.json"), cfile.name]) + "\n")
    script.chmod(0o755)
    # a soft address-space cap: the checks it runs lift it again for the
    # sanitized screen (see limited), and cap everything else themselves
    with (work / "cvise.log").open("wb") as log:
        p = subprocess.Popen(["prlimit", soft_as(c.mem), "--", "cvise", "--n", str(jobs), str(script),
                              cfile.name], cwd=work, stdout=log, stderr=log, start_new_session=True)
        try:
            p.wait(minutes * 60)
        except subprocess.TimeoutExpired:
            pass
        finally:  # also on Ctrl-C: C-Vise runs in a session of its own
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGTERM)  # C-Vise keeps the best variant so far in place
                try:
                    p.wait(30)
                except subprocess.TimeoutExpired:
                    kill(p)
                    p.wait()
    if csmith_check(target, cfile):
        (d / "reduced.c").write_bytes(cfile.read_bytes())
        print(f"  {d / 'reduced.c'}: {(d / 'prog.c').stat().st_size} -> {cfile.stat().st_size} bytes")
    else:
        print(f"  C-Vise left no interesting variant; see {work / 'cvise.log'}")


# The self-test's fake compilers: each wraps the real chellsey (REAL) and
# breaks one thing, so every verdict class is shown to be detected.
FAKE = r'''#!{python}
import mmap, os, sys, time
REAL, MODE = {real!r}, {mode!r}
MAIN = "int main (int argc, char* argv[])\n{{"
args = sys.argv[1:]
src = next(i for i, a in enumerate(args) if a.endswith(".c"))

def rewrite(old, new):
    text = open(args[src]).read()
    assert old in text, old
    args[src] = args[src][:-2] + "-fake.c"
    open(args[src], "w").write(text.replace(old, new, 1))

if MODE == "miscompile" and "-O2" in args:  # flip a constant, at -O2 only
    rewrite("crc32_context ^ 0xFFFFFFFFUL", "crc32_context ^ 0xFFFFFFFEUL")
elif MODE == "crash":
    sys.stderr.write("thread 'main' panicked at src/fake.rs:12:5:\nfake assertion failed at node 1234\n")
    sys.exit(101)
elif MODE == "hang":
    time.sleep(3600)
elif MODE == "reject":
    sys.stderr.write("error: fake rejection of `g_42` in func_7\n")
    sys.exit(1)
elif MODE == "oom":  # untouched pages: harmless even if the cap were missing
    try:
        mmap.mmap(-1, 8 << 30)
    except OSError:
        sys.stderr.write("memory allocation of 8589934592 bytes failed\n")
        os.abort()
    sys.stderr.write("error: mapped 8 GiB: no address-space cap\n")
    sys.exit(1)
elif MODE == "segv":
    rewrite(MAIN, MAIN + " *(volatile int *)0 = 0;")
elif MODE == "loop":
    rewrite(MAIN, MAIN + " for (;;) {{}}")
os.execv(REAL, [REAL, *args])
'''

# a signed overflow gcc and clang both wrap at -O0 (so they agree) and whose
# volatile store keeps it alive at -O1: only the sanitizer screen can see it
UB_INJECTION = " { volatile int one = 1, x = 2147483647; x += one; }"


def csmith_self_test(binary) -> int:
    """Show every verdict class is detected: fake compilers wrapping the
    real one on a program it passes, and a program with injected UB."""
    real = Campaign(binary, ("-O0", "-O2"), compile_timeout=20, run_floor=3)
    base = next((s for s in range(1, 40) if csmith_seed(real, s)["status"] == "ok"), None)
    if base is None:
        print("FAIL: no csmith seed in 1..39 passes with the real chellsey to start from")
        return 1
    print(f"base program: csmith seed {base}, kept and passed by {binary} at -O0 and -O2")
    main = "int main (int argc, char* argv[])\n{"
    cases = [("control", None, None, "ok"),
             ("miscompile", "miscompile", None, r"wrong-output/checksum@O2"),
             ("crash", "crash", None, r"compile-crash/panic_at_src_fake\.rs:12:5:_fake_assertion.*"),
             ("hang", "hang", None, r"compile-timeout/all"),
             ("reject", "reject", None, r"compile-reject/fake_rejection_of.*"),
             ("oom", "oom", None, r"compile-crash/out_of_memory.*"),
             ("segv", "segv", None, r"run-crash/SIGSEGV@all"),
             ("loop", "loop", None, r"run-timeout/all"),
             ("ub", None, lambda t: t.replace(main, main + UB_INJECTION, 1), r"discard:ub-screen")]
    failed = 0
    with tempfile.TemporaryDirectory(prefix="chellsey-csmith-selftest-") as tmp:
        for name, mode, mutate, want in cases:
            c = real
            if mode:
                fake = Path(tmp) / f"fake-{mode}"
                fake.write_text(FAKE.format(python=sys.executable, real=binary, mode=mode))
                fake.chmod(0o755)
                c = dataclasses.replace(real, bin=str(fake), compile_timeout=5 if mode == "hang" else 20)
            t = time.monotonic()
            res = csmith_seed(c, base, mutate)
            got = ([f"discard:{res['reason']}"] if res["status"] == "discard"
                   else sorted(res.get("buckets", {})) or ["ok"])
            ok = any(re.fullmatch(want, g) for g in got)
            failed += not ok
            print(f"{'PASS' if ok else 'FAIL'} {name:10} want {want:42} got {', '.join(got)} "
                  f"({time.monotonic() - t:.1f}s)", flush=True)
        # Reference toolchain isolation & early broken-reference detection:
        # (1) with only prlimit on PATH (no host /usr/bin/as), all three reference builds still work;
        # (2) a broken REFCC (missing `as`) is caught immediately by check_reference_toolchain().
        global REFCC
        if Path(REFCC).is_absolute() and Path(REFCLANG).is_absolute():
            t = time.monotonic()
            min_bin = Path(tmp) / "min-bin"
            min_bin.mkdir()
            (min_bin / "prlimit").symlink_to(shutil.which("prlimit"))
            old_path = os.environ.get("PATH")
            os.environ["PATH"] = str(min_bin)
            try:
                err = check_reference_toolchain()
            finally:
                if old_path is None:
                    os.environ.pop("PATH", None)
                else:
                    os.environ["PATH"] = old_path
            ok = err is None
            failed += not ok
            print(f"{'PASS' if ok else 'FAIL'} {'ref-nopath':10} want {'ok':42} got {err or 'ok'} "
                  f"({time.monotonic() - t:.1f}s)", flush=True)
        t = time.monotonic()
        broken_cc = Path(tmp) / "broken-gcc"
        broken_cc.write_text("#!/bin/sh\necho \"gcc: fatal error: cannot execute 'as': "
                             "posix_spawnp: No such file or directory\" >&2\nexit 1\n")
        broken_cc.chmod(0o755)
        old_refcc = REFCC
        REFCC = str(broken_cc)
        try:
            err = check_reference_toolchain()
        finally:
            REFCC = old_refcc
        ok = bool(err and err.startswith("ref-build-failed: gcc:"))
        failed += not ok
        print(f"{'PASS' if ok else 'FAIL'} {'ref-broken':10} want {'ref-build-failed: gcc:.*':42} "
              f"got {err or 'ok'} ({time.monotonic() - t:.1f}s)", flush=True)
    print("self-test " + ("passed" if not failed else f"FAILED ({failed} cases)"))
    return 1 if failed else 0


# -- fuzz-gen's findings -----------------------------------------------------

GEN = FINDINGS / "gen"  # fuzz-gen --out, as overnight.sh runs it: <slice>/<seed>/


def gen_bucket(d: Path) -> str | None:
    """A failing fuzz-gen seed's bucket: compiler and verdict, and for a
    crash or rejection its message, masked as norm() does; None for a seed
    with neither report nor generator error (interrupted mid-seed)."""
    if (d / "generator-error.txt").is_file():
        return "generator generator-error"
    report = next(iter(sorted(d.glob("report-*.txt"))), None)
    if report is None:
        return None
    fields = dict(ln.split(": ", 1) for ln in report.read_text(errors="replace").splitlines()
                  if ": " in ln)
    key = f"{fields.get('compiler', '?')} {fields.get('verdict', '?')}"
    if fields.get("verdict") in ("crash", "rejects-valid"):
        key += ": " + norm(fields.get("actual", "").split(" | references:")[0])[:100]
    return key


def gen_findings(keep: int):
    """Tidy fuzz-gen's output, then list it by bucket. Only between its
    runs (overnight.sh calls it after each slice): the directories of
    seeds a slice's end interrupted are removed, a failing seed keeps its
    sources and reports but not its binaries, and at most `keep` seeds per
    bucket are kept, the rest only counted (in GEN/buckets.json)."""
    path = GEN / "buckets.json"
    buckets = json.loads(path.read_text()) if path.is_file() else {}
    known = {d for b in buckets.values() for d in b["kept"]}
    for d in sorted(GEN.glob("chellsey-seed*/*")):
        rel = d.relative_to(GEN).as_posix()
        if not d.is_dir() or not d.name.isdigit() or rel in known:
            continue
        key = gen_bucket(d)
        if key is None:
            shutil.rmtree(d, ignore_errors=True)
            continue
        b = buckets.setdefault(key, {"count": 0, "kept": []})
        b["count"] += 1
        if len(b["kept"]) < keep:
            b["kept"].append(rel)
            for f in d.iterdir():
                if f.is_file() and f.suffix not in (".c", ".txt", ".expected"):
                    f.unlink()
        else:
            shutil.rmtree(d, ignore_errors=True)
    for root in GEN.glob("chellsey-seed*"):  # a killed run's, left empty
        if root.is_dir() and not any(root.iterdir()):
            root.rmdir()
    if buckets:
        tmp = GEN / ".buckets.json.tmp"
        tmp.write_text(json.dumps(buckets, indent=1))
        os.replace(tmp, path)
    total = sum(b["count"] for b in buckets.values())
    print(f"{total} failing seeds in {len(buckets)} buckets (at most {keep} kept per bucket)")
    for key, b in sorted(buckets.items(), key=lambda kv: -kv[1]["count"]):
        print(f"{b['count']:6}x {key}\n        {GEN / b['kept'][0]}")


# -- command line ------------------------------------------------------------

def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    jobs = os.cpu_count() or 1
    p = sub.add_parser("corpora", help="fetch the pinned corpora")
    p.add_argument("names", nargs="*", help=f"default: all of {', '.join(CORPORA)}")
    p = sub.add_parser("sweep", help="bucket every corpus file's result")
    p.add_argument("names", nargs="*", help="default: all corpora")
    p.add_argument("-j", "--jobs", type=int, default=jobs)
    p = sub.add_parser("crash", help="crash-fuzz with tree-crasher-c")
    p.add_argument("--minutes", type=float, default=15,
                   help="0 only re-files existing findings against the current build")
    p.add_argument("--ignore", metavar="REGEX",
                   help="skip crash signatures matching this (known bugs), e.g. 'non-void|stack overflow'")
    p.add_argument("-j", "--jobs", type=int, default=jobs)
    p.add_argument("--status", action="store_true", help="list the findings so far; run nothing")
    p = sub.add_parser("reduce", help="reduce a test case with C-Vise")
    p.add_argument("file", type=Path)
    p.add_argument("--mode", required=True, choices=["crash", "miscompile", "rejects-valid"])
    p.add_argument("--name")
    p.add_argument("-j", "--jobs", type=int, default=jobs)
    p = sub.add_parser("csmith", help="Csmith differential campaign (see the module docstring)")
    p.add_argument("--seed", type=int, help="first seed (default: resume where the last run stopped)")
    p.add_argument("--count", type=int, help="stop after this many seeds")
    p.add_argument("--minutes", type=float, help="stop after this long (in-flight seeds finish)")
    p.add_argument("-j", "--jobs", type=int, default=max(1, jobs // 2))
    p.add_argument("--binary", type=Path, help="chellsey to test (default: build the fuzz profile)")
    p.add_argument("--flags", action="append", metavar="FLAGS",
                   help="a chellsey flag set, repeatable, as --flags='-O2 --virtual-cfg' (default: "
                        + " | ".join(FLAG_SETS) + ")")
    p.add_argument("--csmith-opts", action="append", metavar="OPTS",
                   help="a csmith option profile, repeatable, used in turn by seed, as "
                        "--csmith-opts=--no-pointers (default: "
                        + " / ".join(shlex.join(p) or "(defaults)" for p in CSMITH_PROFILES) + ")")
    p.add_argument("--keep", type=int, default=5, help="seeds kept per bucket (the rest are counted)")
    p.add_argument("--mem-gib", type=int, default=MEM_LIMIT >> 30,
                   help="address-space cap per chellsey and per binary")
    p.add_argument("--compile-timeout", type=float, default=60, help="seconds per chellsey compile")
    p.add_argument("--run-timeout", type=float, default=5,
                   help="seconds per reference run; slower programs are discarded (chellsey's "
                        "binaries get 20x the reference's time, at least 10s)")
    p.add_argument("--status-minutes", type=float, default=3)
    p.add_argument("--min-free-gb", type=float, default=5,
                   help="refuse to start (and stop) below this much free disk")
    p.add_argument("--reduce", action="store_true",
                   help="afterwards, C-Vise the first seed of each bucket not tried yet")
    p.add_argument("--reduce-minutes", type=float, default=20, help="time limit per reduction")
    p.add_argument("--reset", action="store_true",
                   help=f"delete {CSMITH} (state and findings) first")
    p.add_argument("--preflight", action="store_true",
                   help="verify csmith and the reference builds work, then exit")
    p.add_argument("--self-test", action="store_true", help="show each verdict class is detected")
    p.add_argument("--status", action="store_true", help="print the totals and buckets so far; run nothing")
    p = sub.add_parser("gen-findings", help="tidy fuzz-gen's findings (between its runs) and list them")
    p.add_argument("--keep", type=int, default=5, help="seeds kept per bucket (the rest are counted)")
    p = sub.add_parser("check", help="(internal) C-Vise interestingness check")
    p.add_argument("target", type=Path)
    p.add_argument("file", type=Path)
    p = sub.add_parser("derive", help="compute a recipe from an original and a reduced file")
    p.add_argument("original", type=Path)
    p.add_argument("reduced", type=Path)
    p.add_argument("--name")
    p.add_argument("--kind", default="miscompile", choices=["crash", "miscompile", "rejects-valid"])
    p.add_argument("--repo")
    p.add_argument("--commit")
    p.add_argument("--path", help="the original's path within --repo")
    p.add_argument("-o", "--output", type=Path)
    p = sub.add_parser("materialize", help="rebuild recipes into the cache")
    p.add_argument("recipes", nargs="*", type=Path)
    p.add_argument("--out", type=Path, default=CACHE / "materialized")
    p.add_argument("--check", action="store_true", help="then run each: PASS once its bug is fixed")
    p.add_argument("--cached-only", action="store_true",
                   help="exit 3 if pinned corpora or recipe sources are missing from the cache")
    p.add_argument("-j", "--jobs", type=int, default=jobs)
    a = ap.parse_args()
    if a.cmd in ("sweep", "crash", "csmith", "reduce"):  # heavy: yield the CPU to everything else
        os.nice(max(0, 19 - os.nice(0)))
    if unknown := [n for n in getattr(a, "names", []) if n not in CORPORA]:
        ap.error(f"unknown corpus {unknown[0]!r} (have {', '.join(CORPORA)})")
    private_tmp()

    if a.cmd == "corpora":
        for n in a.names or CORPORA:
            print(f"{n}: {fetch(n)} @ {CORPORA[n].commit[:12]} ({CORPORA[n].license})")
    elif a.cmd == "sweep":
        sweep(a.names or list(CORPORA), a.jobs)
    elif a.cmd == "crash" and a.status:
        p = FINDINGS / "index.json"
        index = json.loads(p.read_text()) if p.is_file() else {}
        print(f"{len(index)} distinct crash findings")
        for sig, e in sorted(index.items(), key=lambda kv: -kv[1]["hits"]):
            print(f"{e['hits']:6}x {sig}\n        {FINDINGS / e['dir'] / 'input.c'} ({e['size']} bytes)")
    elif a.cmd == "crash":
        # SIGINT and SIGTERM both unwind, so fuzz_for's `finally` stops
        # tree-crasher (a session of its own) even when SIGINT came in
        # ignored, as for a background job of overnight.sh
        def unwind(_signum, _frame):
            raise KeyboardInterrupt
        signal.signal(signal.SIGINT, unwind)
        signal.signal(signal.SIGTERM, unwind)
        try:
            crash(a.minutes, a.jobs, a.ignore)
        except KeyboardInterrupt:
            print("crash: interrupted", flush=True)
            return 130
    elif a.cmd == "reduce":
        reduce(a.file, a.mode, a.name, a.jobs)
    elif a.cmd == "gen-findings":
        gen_findings(a.keep)
    elif a.cmd == "csmith":
        return csmith_campaign(a)
    elif a.cmd == "check":
        t = json.loads(a.target.read_text())
        if t["mode"] == "csmith":
            def give_up(_signum, _frame):  # C-Vise is done with this candidate
                STOP.set()
                for p in list(LIVE):
                    kill(p)
                raise SystemExit(1)  # unwinds, so csmith_check removes its temp dir
            signal.signal(signal.SIGTERM, give_up)
            signal.signal(signal.SIGINT, give_up)
            try:
                return 0 if csmith_check(t, a.file) else 1
            except Interrupted:
                return 1
        return 0 if interesting(t["mode"], a.file, t["target"]) else 1
    elif a.cmd == "derive":
        case = find_case(a.original)
        if not case and not (a.repo and a.commit and a.path):
            sys.exit("not a cached corpus file: give --repo, --commit and --path")
        name = a.name or a.reduced.stem
        source = None if case else {"repo": a.repo, "commit": a.commit, "path": a.path}
        orig = case.original.read_bytes() if case else a.original.read_bytes()
        recipe = derive(orig, a.reduced.read_bytes(), name, a.kind, case, source)
        assert apply(recipe, orig) == a.reduced.read_bytes()
        write_recipe(recipe, a.output or RECIPES / f"{name}.json")
    elif a.cmd == "materialize":
        return materialize(a.recipes, a.out, a.check, a.jobs, a.cached_only)
    return 0


if __name__ == "__main__":
    sys.exit(main())
