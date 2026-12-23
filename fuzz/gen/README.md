# fuzz-gen: a random C program generator for chellsey

`fuzz-gen` generates random, UB-free C programs together with their exact
expected output, then differential-tests compilers against that output. It
is written in Haskell, deliberately not in Rust, so that its model of C
shares no code and no design with the compiler under test.

## Clean-room rule

The generator's C model (types, conversions, operator typing, evaluation,
undefined behavior) must be written from the C standard (N3220/C23, C17)
and gcc's documentation of its implementation-defined behavior on x86-64,
**never from chellsey's sources**. Do not read chellsey's semantic code
(`src/sema.rs`, `src/types.rs`, `src/checked.rs`, `src/hir/`, `src/ir/`,
`src/backend/`) while working on this directory. Reading `c_test_files/`
(to see what chellsey accepts) and the project plan (for the supported
feature list) is fine.

The model is checked against gcc and clang instead (see "calibrate" below):
a disagreement there is a bug in the generator, never in gcc.

## Build and run

Everything comes from the flake's `fuzzgen` devShell: GHC with the
libraries, cabal-install, haskell-language-server, hlint, fourmolu, the
unwrapped reference gcc (`REFCC`/`REFCC_FLAGS`, as for `run.py`), and clang.
The harness uses the unwrapped `REFCLANG`/`REFCLANG_FLAGS` when the shell
provides them, else `clang` from `PATH`; the shell disables the cc-wrapper's
hardening, whose `-fwrapv` would make signed overflow defined and invisible
to UBSan. A canary run at the start of `calibrate` checks this.
Cabal never consults Hackage (`cabal.project` sets `active-repositories:
:none`).

```sh
cd fuzz/gen
nix develop ../..#fuzzgen            # or prefix each command with
                                     #   nix develop ../..#fuzzgen --command
cabal build
cabal test                           # model facts, exhaustive repair proofs, properties

cabal run fuzz-gen -- print --seed 42              # the program for seed 42
cabal run fuzz-gen -- print --seed 42 --expected   # its expected output
cabal run fuzz-gen -- print --seed 42 --probe      # its _Generic type-probe twin

# calibrate the model: gcc -O0 + UBSan, clang -O0 + UBSan, gcc -O2, gcc probes
cabal run fuzz-gen -- calibrate --seed 1 --count 12000 --jobs 12

# test chellsey (default: ../../target/debug/chellsey; build it first)
cabal run fuzz-gen -- chellsey --seed 1 --count 10000 --jobs 12 --cc /path/to/chellsey
```

Campaigns test seeds `seed .. seed+count-1`; any program can be regenerated
with `print --seed N` (for the same `--exprs`/`--depth`/`--level2` options
and QuickCheck version). All programs, findings and summaries go to `out/`
(gitignored). A passing program's directory is deleted unless `--keep`; a
failing one keeps `prog.c`, `expected.txt`, the minimized `min-<compiler>.c`
with its `.expected`, and a `report-<compiler>.txt`.

Everything is compiled with `-std=c23`.

## What a program looks like

`main` declares one to three locals of every integer type (with randomly
permuted specifier spellings such as `long unsigned int long`), initializes
them from constants (sometimes out of range: an implementation-defined
conversion, which gcc defines as wrapping), then prints N generated
expressions. chellsey has no `printf` and no string literals, so each value
is converted to `unsigned long long` (a cast, which is always defined) and
printed by `print_hex`, a shift-and-mask loop over `int putchar(int);`.

Programs also declare a few globals (scalars with literal initializers,
zero-initialized 1-D/2-D arrays, sometimes a pointer global), 3-5 local
1-D/2-D arrays initialized element by element, and 3-5 local pointers to
locals, globals or array elements. Expressions may index arrays (indices
are literals, loop variables or arbitrary expressions, wrapped into range
by the repair pass when needed), dereference pointers, form pointers with
row-plus-offset arithmetic wrapped `% length` so the result is always in
bounds, subtract/compare pointers of the same object (and test equality
across objects, which gcc defines), and pass pointers/arrays to helper
functions, which may have pointer parameters and store through them. All
of this is UB-free by construction, and the interpreter's object model
(flat storage per array object, pointers as object-plus-offset) checks it
mechanically on every program.

## M0 scope

- **Types** (`CType`): `_Bool`/`bool`, plain `char` (signed on x86-64),
  signed/unsigned `char`, `short`, `int`, `long`, `long long`, pointers and
  arrays; x86-64 sizes and alignments; rank (6.3.1.1), the integer
  promotions, the usual arithmetic conversions (6.3.1.8); integer conversion
  as "add or subtract 2^N until in range" (6.3.1.3), with gcc's choices:
  conversion to a signed type wraps, `>>` of a negative value is arithmetic.
- **Expressions** (`Expr`, `Gen`): variables of every integer type; every
  arithmetic, bitwise, shift, relational, equality and logical operator;
  `?:`, casts, comma; integer constants in decimal, octal, hex and binary
  (C23), every suffix form, C23 digit separators; `sizeof` of types
  (including pointer and array abstract declarators) and of expressions.
- **Typing** (`TypeCheck`): operator result types — shifts take the
  promoted left type, `?:` the usual arithmetic conversion of its arms,
  comparisons and logical operators `int`, `sizeof` `unsigned long`, pointer
  difference `long`.
- **Interpreter** (`Interp`): exact `Integer` evaluation with an explicit
  conversion per operation; reports UB at the node that commits it: signed
  overflow, division or remainder by zero, `MIN / -1` and `MIN % -1`, a
  shift count that is negative or at least the promoted width, a left shift
  of a negative value, and a signed left shift that overflows. Unsequenced
  side effects (6.5p2) cannot arise: M0 expressions have no side effects at
  all (no assignment, increment or call), so that check is moot until M1.
- **UB repair** (`Repair`, YARPGen-style): level 1 is a value-directed local
  rewrite (`a+b` to `a-b`, `a*b` to `a/b`, `a/0` to `a*0`, `-MIN` to `~MIN`,
  a shift count moved into range by a computed constant, `<<` to `>>`);
  level 2 is unconditionally safe: `(T)((unsigned T)a OP (unsigned T)b)` for
  signed `+ - *` and negation, `n & (W-1)` for shift counts (plus the
  unsigned detour for signed `<<`), and
  `b == 0 ? a : (a == MIN && b == -1) ? a : a OP b` for `/` and `%`. A node
  that is still UB after level 1 escalates to level 2; a random fraction of
  repairs (`--level2`, default 0.3) start at level 2 so calibration covers
  those forms too. The test suite proves the level-2 forms exhaustively at
  8-bit width (an artificial `tiny8` target with an 8-bit `int`).
- **Calibration** (`calibrate`): every program is compiled with gcc -O0 and
  clang -O0 under `-fsanitize=undefined -fno-sanitize-recover=all`, and with
  gcc -O2; any output that differs from the interpreter is a generator model
  bug and any UBSan report is a UB leak (both are minimized and reported).
  A canary with a known signed overflow first proves each sanitizer build
  reports it. Each program also has a `_Generic` probe twin, compiled by gcc,
  that checks the static type of every subexpression (plus unevaluated
  expressions over pointer and array variables) against the model.
- **chellsey** (`chellsey`): the same programs, compiled by chellsey and
  linked by the reference gcc; mismatches, crashes, timeouts and rejected
  programs are minimized, and the minimized program is re-run under gcc and
  clang (with UBSan) to confirm the interpreter's answer.

## Design

| Module | Responsibility |
|---|---|
| `FuzzGen.CType` | The C type model: kinds, targets (`x86_64`, `tiny8`), rank, promotions, usual arithmetic conversions, conversions, sizes, specifier spellings. |
| `FuzzGen.Literal` | Integer constants: parse a spelling to value, radix and suffix; its type by the 6.4.4.1 table; spell a value. |
| `FuzzGen.Expr` | The AST (plain ADTs, every node annotated with its C type) and traversals by path. |
| `FuzzGen.TypeCheck` | Re-derives every node's type from leaves up and compares it with the annotation. |
| `FuzzGen.Interp` | Exact evaluation and UB detection. |
| `FuzzGen.Gen` | `genExpr :: Env -> CType -> Gen Expr`, type-directed. |
| `FuzzGen.Build` | Typed node builders for repairs and the minimizer. |
| `FuzzGen.Repair` | Level-1/level-2 rewrites and the repair loop. |
| `FuzzGen.PrettyC` | `prettyprinter`-based C printing with minimal parentheses. |
| `FuzzGen.Program` | Whole programs, probe programs, expected output, seeds. |
| `FuzzGen.Minimize` | Greedy reduction that keeps every candidate well-typed and UB-free. |
| `FuzzGen.Harness` | Compiler invocation, verdicts, the worker pool, reports. |

How the pieces stay independent of the generator's choices:

- The generator annotates each node with the type it was *asked* for. The
  type checker ignores annotations and recomputes every type from variable
  declarations, constant spellings and type names alone, so a generator
  that picks operands of the wrong types is caught on every program.
- Constants are stored as their spelling. The checker and the interpreter
  re-read value and type from the text through the 6.4.4.1 table, so a
  spelling mistake cannot hide behind a value the generator remembered.
- The interpreter never reads annotations either: each value carries the
  type its own leaves and operators give it.
- What the checker, interpreter and generator do share is `CType`, the
  model itself. That is what the `_Generic` probes and the gcc/clang runs
  test from outside.

Libraries: QuickCheck for generation (`mkQCGen seed` makes every program
reproducible; nothing here needed Hedgehog's integrated shrinking, since
reduction must recompile and re-check UB, so it is custom anyway), `prettyprinter` for printing, `async` for the worker pool,
`optparse-applicative` for the CLI. `language-c` is not used: it predates
C23 binary constants and digit separators, and gcc and clang already parse
every generated program.

## Where M1 picks up

- **Statements and functions**: assignments and compound assignments,
  `++`/`--` (and with them a real unsequenced-side-effect check in the
  interpreter), `if`/loops/`switch`, generated functions with parameters and
  calls. (Done, with arrays/pointers below.)
- **Pointers and arrays** as evaluated values: an object/memory model in
  the interpreter (flat per-array storage, object-plus-offset pointers,
  caller objects visible through pointer parameters), with out-of-bounds
  and invalid-pointer UB, local and global arrays including
  multi-dimensional, and pointer arithmetic/comparison restricted to the
  forms gcc defines. (Done.)
- **`-std=` modes**: generate per mode (c11/c17/c23, gnu*), e.g. no digit
  separators or `bool` before C23, binary constants only where gcc accepts
  them.
- **A feature registry** of what chellsey supports, so the generator only
  emits constructs chellsey should accept and grows with it (floats, globals,
  string literals, structs, ... as they land).
