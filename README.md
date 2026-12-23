# CHELLSEY, or CHELL's C Compiler

Based on ISO C Standard N3220 Working
Draft. [link](https://www.open-std.org/jtc1/sc22/wg14/www/docs/n3220.pdf)
Unless stated otherwise, comments referring to clauses / subclauses
refer to N3220.

Although, *Note:* we do not intend to implement exclusively N3220,
because I wanna compile a Real Program. Which real program? Linux.

This leads me to, given Linux wants gnu11, between there and c23, we
get this matrix:

|    | c   | gnu |
|----|-----|-----|
| 11 | ✅  | ❌  |
| 17 | ✅  | ❌  |
| 23 | ❌  | ❌  |

We currently only support `x86-64`, however I would like to support
`AArch64` as well. For `x64` the blessed path performance-wise will
probably be `x86-64-v3`.

For the currently implemented feature set, you'll wanna look at which
[test files](c_test_files/) are passing by running
[run_tests.py](run_tests.py), a convenience harness around
[run.py](run.py), which diffs artifact execution outputs against gcc.

## CI and the regression corpus

GitHub Actions (`.github/workflows/ci.yml`) runs on every push to `main`
and every pull request, inside the pinned Nix dev shells, so the reference
gcc/clang are exactly the ones `flake.lock` pins:

- **Rust** — `cargo fmt --check`, a warnings-denied build, and `cargo test`.
- **Differential vs gcc** — `run_tests.py --failed-only` over all of
  `c_test_files/` (programs diffed against gcc, plus the `// error:`
  diagnostic cases in `c_test_files/errors/`), and `pp_diff.py` comparing
  preprocessor `-E` output token-for-token against gcc.
- **Fuzz regression recipes** — `fuzz/fuzz.py corpora` fetches the pinned
  external corpora (gcc torture, wacc, c-testsuite) into the gitignored
  `fuzz/cache/`, then `materialize --check` rebuilds and runs every recipe
  in `fuzz/recipes/`.
- **Matrix** (push to `main`, nightly, and on demand — not PRs; measured
  locally at ~1 min on 12 jobs / ~2 min on 4) — `run_tests.py --matrix
  --fail-on-alone` compares gcc, clang and chellsey under every `-std=`
  mode and fails if chellsey disagrees with both references on a non-`tbd/`
  unit. The full report is uploaded as a workflow artifact.

Run `./gate.py` for the local CI checks. It enters Nix as needed and defaults to four jobs.
Fuzz recipes require cached pinned corpora (`--fetch` populates the cache).
Use `--matrix` for the push-to-main matrix and `--o2` for a second C suite run with `-O2`.
Use `--projects` to also build the pinned real projects in `testing/projects.py`
(zlib, pcre2, libpng, jq, libxml2, GNU make, …) with chellsey at `-O0`/`-O2`
and run their own test suites; tarballs are fetched into the gitignored
`testing/cache/` on first use, and `--only NAME` selects one project.
It reuses cached gcc reference results (`target/ref-cache`); `--no-ref-cache` rebuilds them as CI does.

The rule for a new test when a bug is found, so it stays fixed:

- If you can write the reproducer fresh, in your own words, add a
  hand-written test under the right `c_test_files/<area>/` directory
  (diagnostic/expect-rejection cases go to `c_test_files/errors/`). It must
  be UB-free and pass under the reference compiler.
- If the reproducer derives from an external corpus file (the gcc torture
  suite is GPL — its text must never be committed here), reduce it with
  `fuzz/fuzz.py reduce` and commit only the resulting edit recipe in
  `fuzz/recipes/`; CI fetches the corpus at the pinned commit and
  materializes the recipe from its hashes.
