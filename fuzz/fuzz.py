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
"""

import argparse
import concurrent.futures
import difflib
import hashlib
import json
import os
import re
import shlex
import signal
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from dataclasses import dataclass
from pathlib import Path

FUZZ = Path(__file__).resolve().parent
ROOT = FUZZ.parent
CACHE = FUZZ / "cache"
FINDINGS = FUZZ / "findings"
RECIPES = FUZZ / "recipes"
RUN_PY = ROOT / "run.py"
BIN = ROOT / "target" / "fuzz" / "chellsey"
COMPILE_TIMEOUT = 10  # seconds per chellsey/gcc compile, as run.py's STAGE_TIMEOUT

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


def build() -> str:
    """Build the fuzz profile (release + debug assertions); return its hash."""
    if subprocess.run(["cargo", "build", "--quiet", "--profile", "fuzz"], cwd=ROOT).returncode:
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
    return run([REFCC, *REFCC_FLAGS, *flags, src], COMPILE_TIMEOUT)[0] == 0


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
        code, _, err = run([BIN, *std_flags(std), src, "-o", Path(tmp) / "out.o"], timeout)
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
# errors are matched on stderr.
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
    for i, old in enumerate(sorted(FINDINGS.glob("*/input.c"))):
        os.replace(old, raw / f"tree-crasher-old{i}.out")
        os.utime(raw / f"tree-crasher-old{i}.out", (0, 0))
    for old in FINDINGS.iterdir():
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
    harness.write_text(HARNESS.format(t=3, bin=shlex.quote(str(BIN))))
    harness.chmod(0o755)
    regex = r"panicked at|internal compiler error|internal:|overflowed its stack|chellsey-fuzz: timeout"
    cmd = ["tree-crasher-c", "--interesting-stderr", regex, "--timeout", "5000",
           "--max-size", "65536", "--jobs", str(jobs), str(seeds), "--", str(harness), "@@"]
    if ignore:
        cmd[1:1] = ["--uninteresting-stderr", ignore]
    print("$ " + shlex.join(cmd), flush=True)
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
    checks = ["-Wall", "-Werror=uninitialized", "-Werror=maybe-uninitialized",
              "-Werror=return-type", "-Werror=sequence-point", "-Werror=array-bounds",
              "-Werror=aggressive-loop-optimizations"]
    if not gcc_ok(src, [*std_flags(std), "-O2", *checks, "-c", "-o", "/dev/null"]):
        return False
    with tempfile.TemporaryDirectory() as tmp:
        seen = set()
        for init in ("zero", "pattern"):
            exe = Path(tmp) / init
            if not gcc_ok(src, [*std_flags(std), "-fuse-ld=mold", "-O0",
                                f"-ftrivial-auto-var-init={init}", "-o", exe]):
                return False
            seen.add(run([exe], 5)[:3])
        if len(seen) != 1:  # the program reads something uninitialized
            return False
    env = {**os.environ, "CC_BIN": str(BIN)}
    return run([sys.executable, RUN_PY, src], 300, env=env)[0] == 5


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


def original_of(source) -> bytes:
    """The pinned upstream file: from the corpus cache, else downloaded."""
    for name, c in CORPORA.items():
        local = CACHE / "corpora" / name / source["path"]
        if c.url == source["repo"] and c.commit == source["commit"] and local.is_file():
            return local.read_bytes()
    cached = CACHE / "files" / source["sha256"]
    if not cached.is_file():
        owner_repo = source["repo"].removeprefix("https://github.com/")
        url = f"https://raw.githubusercontent.com/{owner_repo}/{source['commit']}/{source['path']}"
        with urllib.request.urlopen(url, timeout=60) as resp:
            data = resp.read()
        cached.parent.mkdir(parents=True, exist_ok=True)
        cached.write_bytes(data)
    return cached.read_bytes()


def materialize(paths, out: Path, check: bool, jobs: int):
    out.mkdir(parents=True, exist_ok=True)
    built = []
    for p in paths or sorted(RECIPES.glob("*.json")):
        recipe = json.loads(Path(p).read_text())
        dest = out / f"{recipe['name']}.c"
        dest.write_bytes(apply(recipe, original_of(recipe["source"])))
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
    p = sub.add_parser("reduce", help="reduce a test case with C-Vise")
    p.add_argument("file", type=Path)
    p.add_argument("--mode", required=True, choices=["crash", "miscompile", "rejects-valid"])
    p.add_argument("--name")
    p.add_argument("-j", "--jobs", type=int, default=jobs)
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
    p.add_argument("-j", "--jobs", type=int, default=jobs)
    a = ap.parse_args()
    if unknown := [n for n in getattr(a, "names", []) if n not in CORPORA]:
        ap.error(f"unknown corpus {unknown[0]!r} (have {', '.join(CORPORA)})")

    if a.cmd == "corpora":
        for n in a.names or CORPORA:
            print(f"{n}: {fetch(n)} @ {CORPORA[n].commit[:12]} ({CORPORA[n].license})")
    elif a.cmd == "sweep":
        sweep(a.names or list(CORPORA), a.jobs)
    elif a.cmd == "crash":
        crash(a.minutes, a.jobs, a.ignore)
    elif a.cmd == "reduce":
        reduce(a.file, a.mode, a.name, a.jobs)
    elif a.cmd == "check":
        t = json.loads(a.target.read_text())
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
        return materialize(a.recipes, a.out, a.check, a.jobs)
    return 0


if __name__ == "__main__":
    sys.exit(main())
