#!/usr/bin/env python3
"""Reproducible opt-in builds of real projects with chellsey.

Each project is a pinned upstream tarball (URL + sha256 in PROJECTS below),
downloaded into the gitignored cache at testing/cache/ (mirroring how
fuzz/fuzz.py pins corpora in fuzz/cache/), verified, extracted once, and
built out-of-tree under testing/cache/build/ with chellsey at -O0 and -O2
(compiling through testing/ccwrap, linking with gcc). The project's own
test suite then runs under a memory cap; where the suite prints results
instead of a pass/fail code, output is diffed against a gcc build of the
same suite. One verdict line is printed per project and level, and the
exit status is nonzero on any regression.

    python3 testing/projects.py [--only NAME] [-j N]

Nothing here runs by default in gate.py; see its opt-in `--projects` step.
"""

import argparse
import atexit
import hashlib
import os
import shutil
import subprocess
import sys
import tarfile
import time
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CACHE = ROOT / "testing" / "cache"
TARBALLS = CACHE / "tarballs"
SRCDIR = CACHE / "src"
BUILDS = CACHE / "build"
TMP = CACHE / "tmp"
CHELLSEY = ROOT / "target" / "debug" / "chellsey"
CCWRAP = ROOT / "testing" / "ccwrap"
NICE = ["nice", "-n", "19"]
MEM_LIMIT_KB = 4194304  # ulimit -v, as for chellsey-built binaries elsewhere
BUILD_TIMEOUT = 900
TEST_TIMEOUT = 900


def log(msg):
    print(msg, flush=True)


# -- recipes -------------------------------------------------------------------
# Token substitution in argv/env values: {SRC} extracted source dir,
# {BUILD} this level's build dir, {CC} compiler (wrapper or gcc),
# {OPT} -O0/-O2 flag, {P} the zlib prefix for this level, {JOBS} -j count.

def R(**kw):
    base = dict(configure=None, in_tree=False, touch=[], std=None,
                cflags_extra=None, depends_zlib=False, build=None,
                make_targets=[], test_timeout=TEST_TIMEOUT, files={},
                stdin=None, expect=None, compare_gcc=False)
    base.update(kw)
    return base


ZLIB = R(
    url="https://github.com/madler/zlib/archive/refs/tags/v1.3.1.tar.gz",
    sha256="17e88863f3600672ab49182f217281b6fc4d3c762bde361935e436a95214d05c",
    tarball="zlib.tar.gz", top="zlib-1.3.1", in_tree=True,
    configure=["--prefix={P}", "--static"], cflags_extra="-fPIC",
    build=[["make", "-j{JOBS}"], ["make", "install"]],
    test=["make", "test"], expect="zlib 64-bit test OK",
)

BZ2 = R(
    url="https://sourceware.org/pub/bzip2/bzip2-1.0.8.tar.gz",
    sha256="ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269",
    tarball="bzip2.tar.gz", top="bzip2-1.0.8", in_tree=True,
    # Explicit targets: upstream's `all` runs `test` in parallel with the
    # link steps, which races under -j.
    make_targets=["libbz2.a", "bzip2", "bzip2recover"],
    test=["make", "test"], expect="didn't complain",
)

XXHASH = R(
    url="https://github.com/Cyan4973/xxHash/archive/refs/tags/v0.8.3.tar.gz",
    sha256="aae608dfe8213dfd05d909a57718ef82f30722c392344583d3f39050c7f29a80",
    tarball="xxhash.tar.gz", top="xxHash-0.8.3",
    # Scalar XXH3 (the __uint128_t path); the SSE2 path needs compiler
    # intrinsics headers, which are out of scope.
    build=[["{CC}", "{OPT}", "-U__SSE2__", "{SRC}/tests/sanity_test.c",
            "-o", "{BUILD}/sanity", "-lm"]],
    test=["{BUILD}/sanity"], expect="OK. (passes 49948 tests)",
)

PCRE2 = R(
    url="https://github.com/PCRE2Project/pcre2/releases/download/pcre2-10.44/pcre2-10.44.tar.gz",
    sha256="86b9cb0aa3bcb7994faa88018292bc704cdbb708e785f7c74352ff6ea7d3175b",
    tarball="pcre2.tar.gz", top="pcre2-10.44",
    configure=[],
    # RunGrepTest is excluded: its script-callouts section produces no
    # output in this environment under gcc either (verified identical).
    test=["make", "check", "TESTS=RunTest pcre2posix_test"],
)

LIBPNG = R(
    url="https://download.sourceforge.net/libpng/libpng-1.6.44.tar.gz",
    sha256="8c25a7792099a0089fa1cc76c94260d0bb3f1ec52b93671b572f8bb61577b732",
    tarball="libpng.tar.gz", top="libpng-1.6.44", depends_zlib=True,
    configure=["--enable-intel-sse=no"],
    test=["make", "check"], expect="# PASS:  32",
)

JQ = R(
    url="https://github.com/jqlang/jq/releases/download/jq-1.7.1/jq-1.7.1.tar.gz",
    sha256="478c9ca129fd2e3443fe27314b455e211e0d8c60bc8ff7df703873deeee580c2",
    tarball="jq.tar.gz", top="jq-1.7.1", std="-std=gnu17",
    # The bundled oniguruma is pre-C23 K&R C; it also wants to rerun
    # autotools unless its generated files are touched (no aclocal on
    # the dev shell). gcc needs the same std selection.
    touch=["aclocal.m4", "configure", "config.h.in", "Makefile.in", "stamp-*"],
    configure=["--with-oniguruma=builtin"],
    test=["make", "check"],
)

LIBXML2 = R(
    url="https://download.gnome.org/sources/libxml2/2.13/libxml2-2.13.4.tar.xz",
    sha256="65d042e1c8010243e617efb02afda20b85c2160acdbfbcb5b26b80cec6515650",
    tarball="libxml2.tar.xz", top="libxml2-2.13.4", depends_zlib=True,
    touch=["aclocal.m4", "configure", "config.h.in", "Makefile.in", "stamp-*"],
    configure=["--without-python", "--without-icu", "--with-zlib={P}",
               "--without-readline", "--without-lzma"],
    test=["make", "check"], expect="Successfully tested 2157 inputs",
)

GNUMAKE = R(
    url="https://ftp.gnu.org/gnu/make/make-4.4.1.tar.gz",
    sha256="dd16fb1d67bfab79a72f5e8390735c49e3e8e70b4945a15ab1f81ddb78658fb3",
    tarball="make.tar.gz", top="make-4.4.1",
    touch=["aclocal.m4", "configure", "config.h.in", "Makefile.in", "stamp-*"],
    configure=[],
    test=["make", "-j{JOBS}", "check"], expect="Regression PASSED",
)

PROJECTS = {
    "zlib": ZLIB,
    "bzip2": BZ2,
    "xxhash": XXHASH,
    "pcre2": PCRE2,
    "libpng": LIBPNG,
    "jq": JQ,
    "libxml2": LIBXML2,
    "gnumake": GNUMAKE,
}


# -- fetching -------------------------------------------------------------------

def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def fetch(recipe) -> Path:
    """The extracted source dir for `recipe`, downloading and verifying
    the pinned tarball into the cache on first use."""
    dest = SRCDIR / recipe["name"]
    marker = dest / ".pinned-sha256"
    if marker.is_file() and marker.read_text().strip() == recipe["sha256"]:
        return dest
    tarball = TARBALLS / recipe["tarball"]
    tarball.parent.mkdir(parents=True, exist_ok=True)
    if not tarball.is_file() or sha256_file(tarball) != recipe["sha256"]:
        tmp = tarball.with_suffix(tarball.suffix + ".tmp")
        log(f"fetching {recipe['url']}")
        with urllib.request.urlopen(recipe["url"], timeout=180) as r, tmp.open("wb") as f:
            shutil.copyfileobj(r, f, 1 << 20)
        tmp.rename(tarball)
        got = sha256_file(tarball)
        if got != recipe["sha256"]:
            tarball.unlink(missing_ok=True)
            raise SystemExit(f"{recipe['name']}: sha256 mismatch: got {got}")
    if dest.exists():
        shutil.rmtree(dest)
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmpdir = dest.with_suffix(".tmp")
    tmpdir.mkdir(parents=True)
    if tarball.suffix == ".zip":
        with zipfile.ZipFile(tarball) as z:
            z.extractall(tmpdir)
    else:
        with tarfile.open(tarball) as t:
            t.extractall(tmpdir)
    top = tmpdir / recipe["top"]
    if not top.is_dir():
        entries = [p for p in tmpdir.iterdir() if p.is_dir()]
        raise SystemExit(f"{recipe['name']}: expected top dir {recipe['top']}, found {entries}")
    top.rename(dest)
    tmpdir.rmdir()
    for pat in recipe["touch"]:
        for p in dest.rglob(pat):
            p.touch()
    marker.write_text(recipe["sha256"] + "\n")
    return dest


# -- running steps ---------------------------------------------------------------

def run(argv, cwd, env, timeout, stdin_path=None, cap_memory=False):
    """Run one step under nice; (rc, seconds, combined output). rc is
    None on timeout (the process group is killed)."""
    argv = [str(a) for a in argv]
    cmd = [*NICE, *argv]
    if cap_memory:
        cmd = [*NICE, "bash", "-c", 'ulimit -v "$1"; shift; exec "$@"', "bash",
               str(MEM_LIMIT_KB), *argv]
    start = time.monotonic()
    import signal
    with open(stdin_path, "rb") if stdin_path else open(os.devnull, "rb") as fin:
        p = subprocess.Popen(cmd, cwd=cwd, env=env, stdin=fin,
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                               text=True, errors="replace", start_new_session=True)
        try:
            out, _ = p.communicate(timeout=timeout)
            return p.returncode, time.monotonic() - start, out
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
            out, _ = p.communicate()
            return None, time.monotonic() - start, out


def subst(value, tokens):
    if isinstance(value, list):
        return [subst(v, tokens) for v in value]
    if isinstance(value, str):
        for k, v in tokens.items():
            value = value.replace("{" + k + "}", v)
    return value


def build_chellsey(jobs):
    env = dict(os.environ, CARGO_BUILD_JOBS=str(jobs), RUSTC_WRAPPER="")
    rc, _, out = run(["cargo", "build", "--quiet"], ROOT, env, BUILD_TIMEOUT)
    if rc != 0 or not CHELLSEY.is_file():
        print(out[-3000:])
        raise SystemExit("chellsey build failed")


# -- one project at one level ------------------------------------------------------

def level_env(recipe, level, tokens, jobs, prefix):
    opt = "-O2" if level in ("O2", "gcc") else "-O0"
    cflags = f"{opt} -g"
    if recipe["std"]:
        cflags += f" {recipe['std']}"
    if recipe["cflags_extra"]:
        cflags += f" {recipe['cflags_extra']}"
    env = dict(os.environ)
    env["CC"] = str(CCWRAP) if level != "gcc" else "gcc"
    env["CHELLSEY"] = str(CHELLSEY)
    env["REALGCC"] = "gcc"
    env["CFLAGS"] = cflags
    env["TMPDIR"] = str(TMP / str(os.getpid()))
    if recipe["depends_zlib"]:
        env["CPPFLAGS"] = f"-I{prefix}/include"
        env["LDFLAGS"] = f"-L{prefix}/lib"
    tokens.update(CC=env["CC"], OPT=opt)
    return env


def run_level(name, recipe, level, jobs, prefix):
    """Returns (ok, test_stdout, seconds)."""
    src = SRCDIR / name
    builddir = BUILDS / f"{name}-{level}"
    if builddir.exists():
        shutil.rmtree(builddir)
    builddir.mkdir(parents=True)
    start_all = time.monotonic()
    workdir = builddir
    if recipe["in_tree"]:
        shutil.copytree(src, builddir, dirs_exist_ok=True)
        for pat in recipe["touch"]:
            for p in builddir.rglob(pat):
                p.touch()
    for rel, content in recipe["files"].items():
        p = builddir / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content)
    tokens = {"SRC": str(src), "BUILD": str(builddir), "P": str(prefix),
              "JOBS": str(jobs)}
    env = level_env(recipe, level, tokens, jobs, prefix)
    steps = []
    if recipe["configure"] is not None:
        conf = "./configure" if recipe["in_tree"] else f"{src}/configure"
        steps.append((subst([conf, *recipe["configure"]], tokens), BUILD_TIMEOUT, False))
    if recipe["build"] is not None:
        steps += [(subst(s, tokens), BUILD_TIMEOUT, False) for s in recipe["build"]]
    else:
        steps.append((["make", f"-j{jobs}", *recipe["make_targets"]], BUILD_TIMEOUT, False))
    for argv, timeout, _ in steps:
        rc, secs, out = run(argv, workdir, env, timeout)
        with (builddir / "build.log").open("a") as f:
            f.write(out)
        if rc != 0:
            log(f"  ! {' '.join(map(str, argv))} -> rc={rc} ({secs:.1f}s)")
            print(out[-2500:])
            return False, "", time.monotonic() - start_all
    stdin_path = builddir / recipe["stdin"] if recipe["stdin"] else None
    test_argv = subst(recipe["test"], tokens)
    rc, secs, out = run(test_argv, workdir, env, recipe["test_timeout"],
                        stdin_path=stdin_path, cap_memory=True)
    (builddir / "test.log").write_text(out)
    total = time.monotonic() - start_all
    if rc != 0:
        log(f"  ! test rc={rc} ({secs:.1f}s)")
        print(out[-2500:])
        return False, out, total
    if recipe["expect"] and recipe["expect"] not in out:
        log(f"  ! expected {recipe['expect']!r} in test output")
        print(out[-2500:])
        return False, out, total
    return True, out, total


def zlib_prefix(level):
    return BUILDS / f"zlib-{level}-prefix"


def ensure_zlib(level, jobs):
    prefix = zlib_prefix(level)
    if (prefix / "lib" / "libz.a").is_file():
        return prefix
    ok, _, _ = run_level("zlib", ZLIB, level, jobs, prefix)
    if not ok:
        raise SystemExit(f"zlib build for {level} failed")
    return prefix


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--only", action="append", help="project name (repeatable)")
    ap.add_argument("-j", "--jobs", type=int, default=4,
                    help="parallel make/cargo jobs (default: 4, max 4)")
    args = ap.parse_args()
    jobs = max(1, min(4, args.jobs))

    if "REFCC" not in os.environ or shutil.which("rustc") is None:
        os.execvp("nice", [*NICE, "nix", "develop", str(ROOT), "--command",
                           "python3", str(Path(__file__).resolve()), *sys.argv[1:]])
    os.chdir(ROOT)
    for name, recipe in PROJECTS.items():
        recipe["name"] = name
    names = args.only or list(PROJECTS)
    unknown = [n for n in names if n not in PROJECTS]
    if unknown:
        ap.error(f"unknown project(s): {', '.join(unknown)}")

    (TMP / str(os.getpid())).mkdir(parents=True, exist_ok=True)
    atexit.register(shutil.rmtree, TMP / str(os.getpid()), True)
    build_chellsey(jobs)
    for name in names:
        fetch(PROJECTS[name])
    if "zlib" not in names and any(PROJECTS[n]["depends_zlib"] for n in names):
        fetch(ZLIB)

    failed = []
    for name in names:
        recipe = PROJECTS[name]
        levels = ["O0", "O2"]
        gcc_out = None
        if recipe["compare_gcc"]:
            prefix = ensure_zlib("gcc", jobs) if recipe["depends_zlib"] else zlib_prefix("gcc")
            ok_gcc, gcc_out, secs = run_level(name, recipe, "gcc", jobs, prefix)
            log(f"{name} gcc: {'PASS' if ok_gcc else 'FAIL'} ({secs:.1f}s)")
            if not ok_gcc:
                failed.append(f"{name} gcc")
                continue
        for level in levels:
            prefix = ensure_zlib(level, jobs) if recipe["depends_zlib"] else zlib_prefix(level)
            ok, out, secs = run_level(name, recipe, level, jobs, prefix)
            if ok and gcc_out is not None and out != gcc_out:
                ok = False
                log(f"  ! output differs from gcc build")
            verdict = "PASS" if ok else "FAIL"
            log(f"{name} {level}: {verdict} ({secs:.1f}s)")
            if not ok:
                failed.append(f"{name} {level}")
    if failed:
        log(f"FAILED: {', '.join(failed)}")
        return 1
    log("all projects passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
