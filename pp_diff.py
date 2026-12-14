#!/usr/bin/env python3
"""Preprocessor differential check: run `chellsey -E -P` and the reference
`gcc -E -P` over C files, re-lex both outputs with the small independent
pp-tokenizer below, and compare them token for token.

Files our compiler cannot preprocess are skipped (counted, not compared).
Files that include a system header by angle brackets are skipped too: the
header text is each compiler's own (gcc's internal headers, ours in
`src/headers/`, glibc's), so their expansions legitimately differ — only a
header found beside the including file is shared text worth comparing.
Both compilers run with the same `-std=`: the file's `// std: <mode>` header
line if it has one (as in run.py), else c23. gcc's base64 form of a large `#embed`
(`#embed "." __gnu__::__base64__("...")`) is decoded back into the integer list
both compilers print for small resources.

Usage: ./pp_diff.py [-v] [--fail-on-unexpected-skip] [PATH...]
       (default: every c_test_files/**/*.c)
Exit status is 0 iff every compared file matched. `--fail-on-unexpected-skip`
(CI's mode) also fails when our compiler rejects a file outside errors/ and
tbd/ — a positive test silently dropping out of the comparison — instead of
merely skipping it.
"""

import argparse
import base64
import os
import re
import shlex
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
with (ROOT / "Cargo.toml").open("rb") as manifest:
    CRATE_NAME = tomllib.load(manifest)["package"]["name"]
BIN = ROOT / "target" / "debug" / CRATE_NAME

# Invoked outside the dev shell (no REFCC in the environment)? Re-enter it.
if "REFCC" not in os.environ:
    me = Path(__file__).resolve()
    os.execvp("nix", ["nix", "develop", str(me.parent), "--command", str(me), *sys.argv[1:]])

STD_HEADER = re.compile(r"// std: (\S+)[ \t]*$")

# N3220 6.4.6, longest first so a regex alternation munches maximally.
PUNCTUATORS = sorted(
    """[ ] ( ) { } . -> ++ -- & * + - ~ ! / % << >> < > <= >= == != ^ | && ||
    ? : :: ; ... = *= /= %= += -= <<= >>= &= ^= |= , # ## <: :> <% %> %: %:%:""".split(),
    key=len,
    reverse=True,
)
UCN = r"\\u[0-9A-Fa-f]{4}|\\U[0-9A-Fa-f]{8}"
TOKEN = re.compile(
    "|".join(
        [
            r"(?P<ws>\s+)",
            # character constants and string literals, with encoding prefixes
            r"(?:u8|[uUL])?'(?:\\.|[^'\\\n])*'",
            r'(?:u8|[uUL])?"(?:\\.|[^"\\\n])*"',
            # pp-number (6.4.8), with C23 digit separators
            rf"\.?[0-9](?:[eEpP][+-]|'[0-9A-Za-z_]|[0-9A-Za-z_.]|{UCN})*",
            rf"(?P<ident>(?:[A-Za-z_$]|[^\x00-\x7f]|{UCN})(?:[0-9A-Za-z_$]|[^\x00-\x7f]|{UCN})*)",
            "|".join(re.escape(p) for p in PUNCTUATORS),
            r".",
        ]
    ),
    re.S,
)
GCC_BASE64_EMBED = re.compile(r'#embed "[^"\n]*" __gnu__::__base64__\(\s*((?:"[^"]*"\s*)+)\)')


def tokenize(text: str) -> list[str]:
    text = text.replace("\\\n", "")  # phase 2: gcc wraps base64 embeds
    text = GCC_BASE64_EMBED.sub(
        lambda m: ",".join(map(str, base64.b64decode("".join(re.findall(r'"([^"]*)"', m[1]))))),
        text,
    )
    # An identifier is the same identifier however its UCNs are spelled
    # (gcc prints them all as `\UXXXXXXXX`), so compare them decoded.
    def decode(ident):
        code = lambda u: int(u[0][2:], 16)
        return re.sub(UCN, lambda u: chr(code(u)) if code(u) <= 0x10FFFF else u[0], ident)

    return [
        decode(m[0]) if m.lastgroup == "ident" else m[0]
        for m in TOKEN.finditer(text)
        if m.lastgroup != "ws"
    ]


ANGLE_INCLUDE = re.compile(r"^\s*#\s*include\s*<([^>\n]+)>")


def includes_system_header(path: Path) -> bool:
    for line in path.read_text(errors="replace").splitlines():
        if m := ANGLE_INCLUDE.match(line):
            name = m.group(1).strip()
            if not (path.parent / name).is_file() and not (ROOT / name).is_file():
                return True
    return False


def std_flag(path: Path) -> str:
    for line in path.read_text(errors="replace").lstrip("\n").splitlines():
        if not line.startswith("//"):
            break
        if m := STD_HEADER.match(line):
            return f"-std={m[1]}"
    return "-std=c23"


def run(cmd: list) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=30)


def first_difference(ours: list[str], ref: list[str]) -> str:
    i = next((i for i, (a, b) in enumerate(zip(ours, ref)) if a != b), min(len(ours), len(ref)))
    lo = max(0, i - 6)
    return (
        f"token {i}: {CRATE_NAME}: {' '.join(ours[lo : i + 6])}\n"
        f"{' ' * len(f'token {i}: ')}gcc:      {' '.join(ref[lo : i + 6])}"
    )


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    ap.add_argument("paths", nargs="*", type=Path)
    ap.add_argument("-v", "--verbose", action="store_true", help="also list skipped files")
    ap.add_argument(
        "--fail-on-unexpected-skip", action="store_true",
        help="fail if our compiler rejects a file outside errors/ and tbd/ (a silent coverage loss)",
    )
    args = ap.parse_args()

    subprocess.run(["cargo", "build", "--quiet"], cwd=ROOT, check=True)
    files = [p.resolve() for p in args.paths] or sorted((ROOT / "c_test_files").rglob("*.c"))
    # REFCC_FLAGS teaches the unwrapped gcc where glibc lives; only its
    # include path matters to the preprocessor.
    gcc = [os.environ["REFCC"], *(f for f in shlex.split(os.environ["REFCC_FLAGS"]) if f.startswith("-I"))]

    matched, mismatched, skipped, gcc_failed, system_header = [], [], [], [], []
    unexpected_skips = []
    for path in files:
        if includes_system_header(path):
            system_header.append(path)
            continue
        std = std_flag(path)
        ours = run([BIN, std, "-E", "-P", path])
        if ours.returncode != 0:
            rel = path.relative_to(ROOT)
            area = rel.parts[1] if len(rel.parts) > 1 and rel.parts[0] == "c_test_files" else rel.parts[0]
            if args.fail_on_unexpected_skip and area not in ("errors", "tbd"):
                unexpected_skips.append(path)
                print(f"UNEXPECTED SKIP {rel}\n{CRATE_NAME} rejects a test outside errors/ and tbd/")
            else:
                skipped.append(path)
            continue
        ref = run([*gcc, std, "-E", "-P", path])
        if ref.returncode != 0:
            gcc_failed.append(path)
            continue
        ours_toks, ref_toks = tokenize(ours.stdout), tokenize(ref.stdout)
        if ours_toks == ref_toks:
            matched.append(path)
        else:
            mismatched.append(path)
            print(f"MISMATCH {path.relative_to(ROOT)}\n{first_difference(ours_toks, ref_toks)}")

    if args.verbose:
        for path in skipped:
            print(f"skipped ({CRATE_NAME} rejects it): {path.relative_to(ROOT)}")
        for path in gcc_failed:
            print(f"skipped (gcc rejects it): {path.relative_to(ROOT)}")
        for path in system_header:
            print(f"skipped (system header text is implementation-defined): {path.relative_to(ROOT)}")
    compared = len(matched) + len(mismatched)
    print(
        f"{len(matched)}/{compared} match token for token "
        f"({len(skipped)} skipped: {CRATE_NAME} rejects them; {len(gcc_failed)} skipped: gcc rejects them; "
        f"{len(system_header)} skipped: system header text differs by implementation)"
    )
    if unexpected_skips:
        print(f"{len(unexpected_skips)} unexpected skip(s): {CRATE_NAME} rejects positive tests")
    return 0 if not mismatched and not unexpected_skips else 1


if __name__ == "__main__":
    sys.exit(main())
