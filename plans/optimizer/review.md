# Adversarial Design Review: Back-Half Optimizer & Codegen Plan

Reviewed artifacts (copied into `.probe/plan/`): `PLAN.org`, `lane_ssa.md`, `lane_backend.md`, `lane_switch_and_baseline.md`.
Checked against worktree commit `6a15883`, built debug binary (`./target/debug/chellsey`), and nix-store glibc (`glibc-2.42-61-dev`) / unwrapped `gcc 15.2`.

---

## BLOCKER Findings

### B-1. `B5` (`simplify` extension elision) will ICE the IR verifier (`ValShape::fits` rejects narrower `Call`/`Ret` targets)
* **Evidence:** `src/ir/verify.rs:54-79, 343, 560, 642-673`. Unlike `check_store_value` (`verify.rs:617-640`, class-based for int/ptr), `check_value_param` (`verify.rs:666`, used for every `Terminator::Ret` and `InstKind::Call` argument) checks `ValShape::IntPtr(bytes).fits(target)`, which enforces `bytes <= target.size()`.
* **Concrete C snippet & observed IR** (`.probe/test_valshape.c` compiled with `./target/debug/chellsey -c --dump=ir`):
  ```c
  unsigned char f(unsigned long x) {
      unsigned long m = x & 255UL;
      return (unsigned char)m;
  }
  ```
  Actual emitted IR:
  ```text
  fn @f(i64) -> unsigned i8 {
      $0: i64
      $1: i64
  bb0:
      %0 = load i64 $0
      %1 = and i64 %0, 255
      store i64 %1, $1
      %2 = load i64 $1
      %3 = zext8 %2
      ret %3
  }
  ```
  After `mem2reg`, `%3 = zext8 %1; ret %3`. In `B5`, `lane_ssa.md:444` seeds `known_ext` from `and x, 255` (`Zext8`) and elides `%3 = zext8 %1`, rewriting to `ret %1`. `def_shape[%1]` is `ValShape::IntPtr(8)` (`verify.rs:370`). `verify_each` immediately fails `IntPtr(8).fits(Type::I8)` (`8 <= 1 == false`) with `internal compiler error: invalid IR after simplify`. The exact same ICE occurs on `Call` arguments and on `BlockParam { ty: I64 }` whose incoming args are all `i32` feeding a `sext32` + `Ret`/`Call`.
* **Proposed change to `PLAN.org`:** In `B1` and Contract C1, explicitly change `check_value_param` in `src/ir/verify.rs` to class-based checking for integer/pointer values (matching `check_store_value`, consistent with C4's 64-bit canonical-int model and ABI boundary normalization). Add a regression test in `B1`/`B5` for `and i64 x, 255` returned as `unsigned i8` and passed to an `i8` callee.

---

### B-2. `mem2reg` §B.4 and `simplify` `known_ext` ("same or narrower `Convert`") are unsound across signed/unsigned boundaries
* **Evidence:** `lane_ssa.md:292-293` defines "known canonical for `(w, s)`" as *"a `Convert` of the same or a narrower kind"*, and `lane_ssa.md:441` elides `ext_k(v)` when `known_ext(v) ⊑ k` without specifying the partial order `⊑`.
* **Concrete miscompile:** `Sext8` (width 1, range `[-128, 127]`) is narrower than `Zext32` (width 4, range `[0, 2^32-1]`), yet for `v = -1` (`0xFFFF_FFFF_FFFF_FFFF`), `zext32(sext8(-1)) = 0x0000_0000_FFFF_FFFF != -1`. Similarly `Zext8` (`[0, 255]`) is NOT canonical for `Sext8` (`[-128, 127]`).
  ```c
  unsigned long f(signed char sc) {       // sc = -1 -> %0 = load sext i8 $0
      unsigned int u = (unsigned int)sc;  // %1 = zext32 %0
      return (unsigned long)u;            // must return 4294967295, NOT u64::MAX
  }
  ```
  Eliding `zext32` because `sext8` is narrower returns `18446744073709551615` instead of `4294967295`.
* **Proposed change to `PLAN.org`:** Pin the exact `known_ext` lattice in Contract C4 (exact value-range containment):
  - `Bool01 ⊑ {Sext8, Zext8, Sext16, Zext16, Sext32, Zext32}`
  - `Sext(w1) ⊑ Sext(w2)` iff `w1 <= w2`
  - `Zext(w1) ⊑ Zext(w2)` iff `w1 <= w2`
  - `Zext(w1) ⊑ Sext(w2)` iff `w1 < w2` (strict `<`)
  - `Sext(w1) ⊑ Zext(w2)` is **always false**
  Require an exhaustive 6×6 `(from, to)` `CastKind` unit test in `B3` and `B5`.

---

### B-3. Phase 0 `F1b` (spill-slot sharing) lacks a dependency on `B0` (`returns_twice`), miscompiling `setjmp` callers
* **Evidence:** `PLAN.org:118-129` marks all of Phase 0 as "(no dependencies; start now)" and "Tracks in the same phase are independent unless noted", scheduling `F1b` in parallel with `B0`.
* **Concrete C miscompile & observed IR** (`.probe/test_sj3.c`, valid GNU23 — chellsey's default mode):
  ```c
  #include <setjmp.h>
  int helper(jmp_buf *env, int a, int b) {
      if (a + b >= 0) longjmp(*env, 1);
      return 0;
  }
  int test_sj3(int x) {
      jmp_buf env;
      return (x + 42) + ({
          if (setjmp(env)) {
              100;
          } else {
              helper(&env, x * 2, x * 3);
              return -1;
          }
      });
  }
  ```
  Observed IR (for the flipped branch; same shape confirmed on `.probe/test_sj3.c` where `setjmp(env)` expands via glibc `<setjmp.h>` to `call signed i32 @_setjmp(ptr %4)`):
  - `bb0` (RPO 0): computes `%2 = x + 42`, calls `@_setjmp`, `condbr %3, bb_nz, bb_z`.
  - `bb_nz` (RPO 1) -> `bb_join` (RPO 2): uses `%2`, `ret`.
  - `bb_z` (RPO 3): computes `%7..%13` (`x*2`, `x*3`), calls `@helper(&env, ...)`, `ret -1`.
  `%2` is dead in `bb_z`, and its enclosing RPO interval `[bb0, bb_join]` ends strictly before `bb_z` begins. `F1b` assigns `%2` and `%7..%13` the same spill slot; `bb_z` overwrites `%2`'s slot before calling `helper -> longjmp`, and the second return into `bb_nz -> bb_join` reads garbage.
* **Proposed change to `PLAN.org`:** Add an explicit `Needs` column to Phase 0 with `F1b` depending on `F1a, B0` (so `F1b` skips slot sharing in `returns_twice` callers from day one). Add this exact case (temp live only on the second-return arm) to `B0`/`F1b`'s test suite.

---

### B-4. `Switch` + `BlockCall` dependency breaks across `A0`, `S1`/`S2`, `B1`, `R3a`/`R6b`, and `S3`
* **Evidence:** Four concrete incompatibilities in `PLAN.org` §3 and §5:
  1. `PLAN.org:122` (`A0`) lists only `InstKind::uses/dst_type/effect` and `Terminator::edges` ("~150, pure refactor"), NOT `BlockCall` — yet `PLAN.org:126` (`S1`, Phase 0, no `Needs`) builds `Terminator::Switch` "on `BlockCall`", while `PLAN.org:138` (`B1`, Phase 1) introduces `BlockCall`. (Changing `Terminator::Br`/`CondBr` to `BlockCall` touches 157 `Terminator::` sites: 117 in `src/ir/verify.rs`, 19 in `lower.rs`, 17 in `select.rs`, 4 in `types.rs`.)
  2. If `S1`/`S2` land in Phase 0, then in Phase 1 `B3` (`mem2reg`), any `switch` with fallthrough modifying a local (e.g. `c_test_files/switch/fallthrough.c`, `duff_interleaving.c`, `luaV_execute`) creates a join at the `case:` block and puts non-empty `args` on `Switch`'s `BlockCall` edges. Neither `lane_ssa.md`'s `B1` (only handles `Br`/`CondBr`) nor `lane_switch_and_baseline.md`'s `S1`/`S2` (assumes bare `BlockId`) budgets edge-copy stubs on `Switch` arms — causing silent miscompiles in `B3`.
  3. Conflict Resolution #2 (`PLAN.org:75`) says the backend expands `Switch` into machine-CFG blocks before liveness, yet **zero batches in Phase 2 (`R2a..R6b`) implement virtual-CFG `Switch` lowering**. `R6b` flips the default and deletes legacy `select.rs`, which leaves `Terminator::Switch` unhandled on the new backend (or forces an unbudgeted rewrite of `S2` inside `R3a`/`R4b`).
  4. `S3` (Phase 3, ~450 lines) in `lane_switch_and_baseline.md:148-160` was designed against the deleted flat `MInst` `select::term()`, NOT the post-`R6b` virtual-register CFG + `R4a` critical-edge stub renamer required by C6.
* **Proposed change to `PLAN.org`:**
  - Move `BlockCall` (with empty `args`) explicitly into `A0` (re-estimate `A0` to ~300 lines).
  - Add Phase 0 `Needs`: `F1a: A0`, `F1b: F1a, B0`, `S1: A0`, `S2: S1`.
  - Explicitly add `Switch` edge-arg lowering to `B1`'s scope (+50–80 lines).
  - Add a virtual-CFG `Switch` expansion slice to Phase 2 (`R3a`/`R4b`, before `R6b`), and re-scope `S3` in Phase 3 to emit virtual-CFG jump-table blocks + table-label fixups updated after `R4a` edge-stub insertion.

---

### B-5. `B0` (`volatile`) misses function parameters (`checked::Param` / `hir::build::function`)
* **Evidence:** `lane_ssa.md:715-720` records `volatile` on `ObjInfo` ("an object-info field") and `LocalDecl`. However, `src/hir/build.rs:71-75, 164-175` **never passes `program.info()` into `hir::build::function`**: `function()` only reads `func.params()` (`checked::Param`, which has only `obj` and `ty`, `src/checked.rs:748-751`) and `StmtKind::Decls` (`checked::LocalDecl`, `src/checked.rs:845-850`).
* **Concrete miscompile:** `void f(volatile int x) { int a = x; int b = x; }` — if `B0` only threads `volatile` through `LocalDecl`, `$0` gets `volatile: false` and `mem2reg` promotes it, merging both volatile reads into one entry load. No differential execution test catches this.
* **Proposed change to `PLAN.org`:** Specify in `B0` that `volatile` is carried for BOTH `checked::Param` and `checked::LocalDecl` (or pass `&checked::ProgramInfo` into `hir::build::function`), inspecting `ty.quals().contains(Quals::VOLATILE)` after typedef resolution (covering `const volatile` and `typedef volatile int`). Add an IR/ASM inspection test covering both `volatile` locals and `volatile` parameters.

---

### B-6. Contract C4's 32-bit encoding rule is unsound for `SDiv`/`SRem`/`UDiv`/`URem` and shifts
* **Evidence:** `PLAN.org:95-97` (C4) states: *"A 32-bit encoding is legal only where all 64 result bits are identical or the only consumer is the canonicalizing `Convert`."*
* **Why it is wrong:** `src/backend/select.rs:1170-1237` computes all 13 `IBinOp`s with 64-bit instructions (`cqo; idiv`, `xor rdx, rdx; div`, `shl/sar/shr r64, cl`). Even when the **only** consumer is the canonicalizing `Convert`:
  1. `SDiv`/`SRem` at `I32`: `INT_MIN / -1` (`(-2147483648i64) / (-1i64)`) yields `+2147483648` -> `sext32` -> `-2147483648` in 64-bit `cqo; idiv` (and in `B4` SCCP `eval`), **without trapping**. A 32-bit `cdq; idiv ecx` **traps with `SIGFPE`**.
  2. `Shl`/`AShr`/`LShr` at `I32`: count `32` masks to `32` in 64-bit (`(1 << 32) -> sext32 -> 0`), whereas 32-bit `shl eax, cl` masks `& 31` to `0` (`1 << 0 = 1`).
  3. `UDiv`/`URem`/`LShr`/`AShr` at `I32`: 32-bit forms also require operands to have canonical upper 32 bits (dirty high bits change quotient/remainder/shifted-in bits).
  (`lane_ssa.md:549-550` warned about this, but `PLAN.org` C4 dropped the trap and shift-count clauses.)
* **Proposed change to `PLAN.org`:** Rewrite C4's narrowing rule: a 32-bit encoding is legal only when (a) trapping behavior is identical (`SDiv`/`SRem` needs divisor proven `!= -1` or dividend proven `!= i32::MIN`), (b) shift counts are proven in `0..31`, (c) operands are canonical where upper bits affect the op (`UDiv`/`URem`/`AShr`/`LShr`), AND (d) all 64 result bits match or the only consumer is the canonicalizing `Convert`.

---

### B-7. `.rodata` jump-table `R_X86_64_PC32` targeting the function symbol breaks `-shared` (PIC DSOs) and `weak` functions
* **Evidence:** `lane_switch_and_baseline.md:159` proposes `.rodata` `PcRel32` relocations against `func.name` with addend `label_off + 4*i`. In `src/backend/object.rs:17-24, 46-55`, every non-`static` function is `SymbolScope::Dynamic` (`STB_GLOBAL`, `STV_DEFAULT`), and `weak` functions are `STB_WEAK`.
* Under SysV ELF semantic interposition, `R_X86_64_PC32` in `.rodata` against a preemptible `STB_GLOBAL`/`STB_WEAK` symbol is rejected by the linker when building `-shared` (which `src/main.rs:288` accepts!), and breaks overridden `weak` functions.
* **Observed GCC `-O2 -fPIC` output** (`.probe/jt_check2.c`, `readelf -rW`):
  ```text
  Relocation section '.rela.rodata' at offset 0x3e0 contains 8 entries:
  0000000000000000 ... R_X86_64_PC32 ... .text + 50
  0000000000000004 ... R_X86_64_PC32 ... .text + 6c
  ```
  GCC relocates against the local **`.text` section symbol** (non-preemptible), never the global function symbol.
* **Proposed change to `PLAN.org`:** Require `S0` and `S3` to relocate `.rodata` table entries against `obj.section_symbol(text)` (addend `func_base + label_off + 4*i`) or a per-function `STB_LOCAL` symbol, emit the table symbol with `Linkage::Internal`, and make `S0` explicitly test `-shared` and `__attribute__((weak))` functions (not just PIE executables). Note also that `src/backend/select.rs:1403-1404` emits `LeaSymbol` (`PC32`) for TU-defined external/weak globals (existing PIC gap).

---

## MAJOR Findings

### M-1. Contract C7 ("`-O0 ≡ -O1` on every program, UB or not; self-diff needs no UB screen") is false
* **Evidence:** `PLAN.org:105-109` and `lane_ssa.md:36-38, 569-572` claim `-O0` and `-O1` agree bit-for-bit on *every* program, UB or not, eliminating any need for a UB screen on fuzz inputs. Yet `lane_ssa.md:314, 907-912` itself admits divergences. Concrete counterexamples:
  1. **Uninitialized promoted scalar reads** (`void dirty(void){ volatile int a[32]; for(int i=0;i<32;i++) a[i]=0x12345678; } int f(void){ int x; return x; }`): `-O0` reads stack garbage (`0x12345678`); `mem2reg` folds to `0` (`PLAN.org` §6.4). Same for uninit `_Bool` (`0x42` vs `0`) and uninit `f32`/`f64` (NaN/`-0.0` vs `+0.0`).
  2. **Out-of-bounds stack writes hitting a sibling local** (`int a=1, b=2; (&a)[1]=99; return b;`): `-O0` keeps `b` on the stack adjacent to `a`; `mem2reg` promotes `b` (no `SlotAddr`) so `b` stays `2`.
  3. **FP environment (`fesetround` / `fetestexcept`)**: `1.0 / 0.0` produces `+inf` (not NaN), so SCCP folds it and erases `FE_DIVBYZERO`; `1.0 + 1e-16` folded in round-to-nearest disagrees with runtime `fesetround(FE_UPWARD)`.
  4. **Stack-depth boundary**: `F1b`/regalloc shrinks frames ~10x, so recursive code near the 8 MB limit crashes with `SIGSEGV` at `-O0` and succeeds at `-O1`.
  5. **Indirect `setjmp` calls** (`int (*sj)(jmp_buf) = _setjmp; sj(env);`): undetected by `B0`.
  Feeding unscreened `tree-crasher-c` mutations to `--self-diff` will generate constant false positives.
* **Proposed change to `PLAN.org`:** Weaken C7 honestly: *"`-O0` and `-O1` agree on every program free of uninitialized reads of promoted locals, OOB stack accesses, non-default `<fenv.h>` state, indirect `returns_twice` calls, and stack exhaustion."* Retain all no-UB-exploitation rules (wrapping arithmetic, keep traps, skip NaN folds, preserve `-0.0`), and feed `O2` `--self-diff` from UB-free `fuzz/gen` (which already exists in `fuzz/gen/`) or UB-screened corpora.

---

### M-2. `A0` mis-specifies `InstKind::dst_type` ("moved from `select.rs:1703`") and `InstKind::effect` ("mirrors `hir/types.rs:99-121`")
* **Evidence:**
  1. `src/backend/select.rs:1703-1714`: today's `dst_type` returns `None` for `IBin`, `ICmp`, `FCmp`, `SlotAddr`, `FuncAddr`, `GlobalAddr`, and all integer `Convert`s (`kind.float_sides().1 == None`), and returns `Some(Type::Agg { .. })` instead of `Type::Ptr` for aggregate `Call`/`VaArg`. It only exists to detect `Type::F80` for `wide_spills`. Naively moving it breaks every downstream consumer (`analysis.rs`, `verify.rs`, `R3a`).
  2. `src/hir/types.rs:101-120`: `hir::InstKind::effect()` classifies **all `IBin` (including trapping `SDiv`/`UDiv`/`SRem`/`URem`) as `Effect::Pure`** and all `Load*` as `Effect::Read`. Copying this into `ir::InstKind::effect()` creates a trap for any pass/isel pattern checking `effect() == Effect::Pure`.
* **Proposed change to `PLAN.org`:** Specify in `A0` that `InstKind::dst_type` is written fresh to return the exact register `Type` for every value-defining instruction (`Ptr` for `*Addr` and aggregate `Call`/`VaArg`, `I32` for `ICmp`/`FCmp`, target `Type` for integer/float `Convert`, `*ty` for `IBin`/`FBin`/`FNeg`/`Load*`), and that `InstKind::effect` distinguishes `Effect::MayTrap` (for `SDiv`/`UDiv`/`SRem`/`URem` and `Trap`) from `Effect::Pure`.

---

### M-3. `B1` staging area for parallel edge copies will overflow fixed `STAGE_BYTES` (14 regs) on `luaV_execute`
* **Evidence:** `src/backend/select.rs:85` hardcodes `STAGE_BYTES = 8 * 14` (112 bytes). `lane_ssa.md:186, 390-391` proposes two-phase parallel edge copies through a staging area in `B1`. `luaV_execute` has 552 promotable slots (`lane_ssa.md:254`); its main interpreter loop header easily exceeds 14 live block parameters, overflowing a fixed staging area. Dynamically allocating `8 * max_edge_args` bytes bloats the frame and must be excluded from `F1b` slot sharing.
* **Proposed change to `PLAN.org`:** In `B1`, replace the multi-slot staging area with standard sequentialization using 1 scratch GPR (`rax`) plus 1 single 8-byte cycle-break slot (~30 lines, 8 bytes of frame total regardless of parameter count).

---

### M-4. Conflict Resolution #6 (`-O0` byte-identity until `R6b`) directly contradicts Phase 0 (`F1b`, `S1`, `S2`)
* **Evidence:** `PLAN.org:79` states: *"Byte-identity is the gate until the allocator becomes the default (`R6b`)."* Yet Phase 0 (`PLAN.org:124-127`) enables `F1b` (changes spill-slot offsets in every function), `S1` (replaces IR switch chains with `Terminator::Switch`, changing label/reg numbering — `PLAN.org:126` quietly says "objects equivalent"), and `S2` (binary-search switch codegen) — all of which change `-O0` object bytes in Phase 0, long before `R6b`.
* **Proposed change to `PLAN.org`:** Replace the contradictory rule in §3 row 6: byte-identity against the *immediately preceding commit* is the gate for refactor and flag-gated batches (`A0`, `B0`, `B1`, `B2`, `B3`, `B4`, `B5`, `B6`, `R2a..R6a`), while `F1b`, `S1`, `S2`, and `R6b` intentionally change `-O0` objects and use the corpus + matrix + ABI gates instead.

---

### M-5. Phase 2 (`R3a..R6b`) batch sizes are under-estimated by ~2x, and Phase 0 `F1a` duplicates `B2`'s CFG/RPO
* **Evidence:** `src/backend/select.rs` is 2,499 lines (1,768 lines of implementation, including 228 lines for `va_start`/`va_arg`/`save_arg_regs` at `:579-806`, 194 lines for x87 at `:909-1046, 1261-1317`, and 254 lines for prologue/`Call`/`Ret` at `:505-573, 1442-1627`).
  - `R3a` (260–420 lines incl. tests) must define `VFunc`/`VBlock`/`VInst`/`VReg`/`VMem`/operand-constraint walks (~300 lines), `VFunc -> MFunc` stack-only emitter + legacy compatibility bridge (~250 lines), integer IR selection (~200 lines), and tests (~150 lines) = **~750–1,100 lines** (>2x over budget).
  - `R5a` (300–460 lines) packs linear scan + spill insertion + two-address tied-operand rewriting + scratch capacity preflight + callee-save emission + tests (**~600–900 lines**).
  - `R5b` (300–450 lines) packs an independent forward fixed-point dataflow symbolic verifier over GPR/XMM/stack/flags/edges/ABI + negative tests + restricted/shuffled stress harness (**~600–850 lines**).
  - `R6b` (250–430 each) must migrate 676 lines of complex `AggReg`/`sret`/`va_arg`/x87 templates + delete legacy code + flip the default (**3–4 slices**, not 2).
  - Ordering waste: `F1a` (Phase 0) builds its own preds/succs/RPO in `backend/regalloc.rs`, then `B2` (Phase 1) builds preds/succs/RPO again in `ir/analysis.rs`. Meanwhile `I7a` (compare-branch fusion + immediates, which only depends on `R3a`) is deferred to Phase 3 even though immediate forms directly reduce register pressure for `R5a` and `B4..B6` have zero dependency on Phase 2.
* **Proposed change to `PLAN.org`:** Split `R3a` into `R3a-1` (virtual CFG + compatibility bridge + stack-only emitter) and `R3a-2` (integer slice + virtual `Switch`); split `R5a` into scan vs rewrite; split `R6b` into 3–4 slices (`AggReg`/`sret`, `va_start`/`va_arg`, `x87`, default-flip + legacy deletion); move `B2`'s CFG/RPO ahead of `F1a`; consider pulling `I7a` immediately after `R3a`/`R5a`.

---

### M-6. `CHELLSEY_FLAGS` hook at `run.py:535-537` is bypassed by `--matrix`, silently disabling the matrix gate
* **Evidence:** `lane_ssa.md:614-621` specifies appending `CHELLSEY_FLAGS` at `run.py:535-537`, then running `run_tests.py --matrix --cflags=--passes=default` as the batch gate. In `run.py`, `--matrix` constructs `our_cmd` at `run.py:506`, executes `Matrix::program` (`run.py:395`) and `Matrix::case` (`run.py:439`), and **returns at `run.py:509`** — never reaching lines `535-537` (nor does `check_diagnostics` at `run.py:233`).
* **Proposed change to `PLAN.org`:** Specify in `B3` that `CHELLSEY_FLAGS` is appended to `our_cmd` at `run.py:506` so single-file, diagnostic, and `--matrix` modes all receive `--cflags`.

---

### M-7. High-impact codegen omissions directly visible in baseline hot functions (`luaV_execute`, `bzip2`, `zlib`) and ABI unwinding
* **Evidence:**
  1. **Small fixed-size `Copy` (`rep movsb`, `select.rs:1429-1435`):** Every struct copy — including Lua's 16-byte `TValue` copied on almost every VM opcode — emits `rep movsb`, paying ~10–25 cycle microcode startup AND clobbering `rdi`/`rsi`/`rcx` in the allocator. No batch expands small `Copy` (e.g. `<= 32` bytes -> 8/4/2/1-byte load/store pairs).
  2. **No symbolic `VMem::LocalOff(SlotId, i32)` / `VMem::SymRel(GlobalId, i32)` in `I7b`:** `lane_backend.md:74` keeps RIP-relative symbols separate and never defines a symbolic stack-slot+offset operand, so every `s.field` (`SlotAddr + disp`) and every global variable still materializes a pointer into a GPR before loading/storing.
  3. **No power-of-2 `Mul -> Shl`:** SIB only supports scales `{1, 2, 4, 8}`. Indexing Lua's 16-byte `TValue` array (`hir/build.rs:856`: `mul i64 %i, 16`) cannot fold into SIB and stays a 3-cycle `imul` instead of 1-cycle `shl $4`.
  4. **No fallthrough branch elimination or `disp8` frame encoding scheduled:** The baseline excerpt (`lane_switch_and_baseline.md:108-109`) shows `jne target; jmp next_block; next_block:`, and `machine.rs:691-701` encodes every `[rbp-8]` with a 4-byte `disp32` (3 wasted bytes per frame access). `lane_backend.md:70` mentions fallthrough cleanup, but **no batch in `PLAN.org` §5 owns it**.
  5. **`FNeg` bounces through GPRs (`select.rs:1341-1350`):** Under regalloc, `FNeg` on register-resident `f32`/`f64` forces an XMM -> stack -> GPR -> stack -> XMM store-forwarding stall unless lowered in XMM (`xorps`/`xorpd` or `pxor`).
  6. **Callee-saved registers (`rbx`, `r12-r15`) without `.eh_frame`:** Today chellsey clobbers no callee-saved regs except `rbp`, so frame-pointer unwinding happens to leave `rbx/r12-r15` intact. Once Phase 2 clobbers them without `.eh_frame` (deferred in `PLAN.org` §6.11), `pthread_cancel` or C++ exceptions unwinding through chellsey callbacks (e.g. `qsort` comparators, Lua C API) silently corrupt the caller's callee-saved registers.
* **Proposed change to `PLAN.org`:** Add small-`Copy` expansion (`<= 32B`) and XMM `FNeg` to `R3b`/`I7a`; add `VMem::LocalOff` + `disp8` + fallthrough-branch cleanup + power-of-2 `mul -> shl` to `B5`/`I7a`/`I7b`; explicitly flag the `.eh_frame` unwinding regression in §6.11 (or add a ~150-line `.eh_frame` FDE batch consuming `R2b`'s CFI events).

---

### M-8. Testing gates leave six concrete miscompile classes uncovered
* **Evidence:**
  1. **Volatile optimization bugs:** `c_test_files/qualifiers/volatile_object.c` is 2 lines (`volatile int x = 1; x = 2; return x;`). Differential execution tests cannot detect promoted or deleted `volatile` accesses. **Fix:** Add `--dump=opt`/`--dump=asm` load/store-count tests for `volatile` locals, `volatile` parameters, and `*(volatile T*)p`.
  2. **Callee-saved register clobbers & 16-byte stack alignment:** `R5b`'s symbolic checker (`lane_backend.md:97`) does not assert initial callee-saved register preservation at every `Ret`, and single-TU / integer tests rarely catch a clobbered `r14` or misaligned `rsp` (which only faults in aligned SSE code like `printf("%f", ...)`). **Fix:** Extend `R5b` to check initial `rbx/r12-r15` sentinel identities at every `Ret`, and add a GCC-side canary wrapper in `tests/abi.rs` verifying `rbx/r12-r15`, `rsp % 16 == 8` at entry, `DF=0`, and x87 stack/CW across multi-exit, sret, over-aligned, variadic, and x87 functions.
  3. **Shared objects (`-shared`):** Zero tests link `-shared` (`run.py:545`, `tests/abi.rs:169`), letting `B-7` pass every gate. **Fix:** Add a `-shared` link+run test in `S0`/`S3` covering external, `static`, and `weak` functions with jump tables.
  4. **Post-`R6b` `--self-diff` blind spot:** After `R6b`, `-O0` and `-O1` share the same register allocator and `I7a`/`I7b` selector, so backend bugs produce identical wrong output on both sides of `--self-diff`. **Fix:** Add `--regalloc=stack` vs `--regalloc=linear` diffing to `O2`.
  5. **`I7a`/`I7b`/`I7c` selection semantics:** `R5b` checks allocation *relative to selected ops* (`lane_backend.md:97`), and `B4`'s execution test only checks isolated ops — missing flipped `cmp+jcc` predicates, `imm32` sign-extension bugs (`0x8000_0000`, `0xFFFF_FFFF`), negative SIB indices, and illegal `LoadPtr` folding across stores. **Fix:** Add an `I7` execution oracle covering all 10 `IPred`s (swapped/imm), `imm32` edges, negative SIB indices, and aliasing load-store-op cases.
  6. **Dominance-frontier quadratic stress:** Once `S1` collapses 100k-case switches into one `Switch` block, `lane_ssa.md:663`'s 100k-case switch test no longer exercises Cooper-Harvey-Kennedy dominance frontiers (`lane_ssa.md:346-349`). **Fix:** Add a deep nested `if`/ladder CFG stress test in `B2`/`B3`.

---

### M-9. `B0` `returns_twice` detection & fallback mode have edge gaps (`asm` labels, `qsetjmp`, `I7c` / callee-saves)
* **Evidence:**
  1. Chellsey supports `asm("...")` symbol renaming (`src/sema.rs:1434-1476`). Checking only the C identifier misses `extern int my_sj(jmp_buf) __asm__("_setjmp");`. Also GCC's `special_function_p` includes `qsetjmp` alongside `setjmp`/`sigsetjmp`/`savectx`/`vfork`/`getcontext`.
  2. After `R6b`, `setjmp` callers run in "stack-only mode with slot sharing off" on the new virtual-register backend (`PLAN.org:78`). If that mode ever uses a callee-saved register or runs `I7c` load-op folding across `setjmp`, `longjmp` can corrupt locals/temps.
* **Proposed change to `PLAN.org`:** In `B0`, match `returns_twice` against both C identifier and resolved ELF symbol name (`FuncDecl.name`) and add `qsetjmp`. In `R5a`/`R6b`, explicitly require and test that stack-only mode uses zero callee-saved registers and disables `I7c`.

---

## MINOR Findings

### m-1. Switch jump-table `span` overflow and unnecessary `movabs` on signed clusters
* **Evidence:** `lane_switch_and_baseline.md:147, 153` computes `span = hi - lo + 1 <= 4096`; on a full-width range (`case 0 ... ULLONG_MAX:` or `INT64_MIN ... INT64_MAX`), `hi - lo + 1` wraps to `0` in `u64` (falsely qualifying as dense!). Also `:149` emits `sub $lo_k, %rax` where `lo_k = k(0) = 0x8000_0000_0000_0000` for signed switches like Lua's `0..82`, forcing two 10-byte `movabs` instructions even though `(v - lo) mod 2^64 == (k(v) - k(lo)) mod 2^64` (so `lo = 0` needs no `sub` or `xor` at all!).
* **Proposed change to `PLAN.org`:** In `S3`, compute `diff = k(hi) - k(lo)` (`diff < 4096`) and subtract raw `lo` directly for jump-table indexing.

### m-2. `S1` does not specify `Terminator::Switch` verifier invariants
* **Evidence:** `lane_switch_and_baseline.md:176` mentions "verifier" for `S1` without listing invariants, while `S2`/`S3` rely on non-empty, non-inverted (`lo <= hi` under `signed`), disjoint case ranges and an integer `ty`.
* **Proposed change to `PLAN.org`:** Explicitly require `verify.rs` in `S1` to verify: integer `ty`, int/ptr `scrut`, non-empty `cases` (or explicit handling of empty `Switch` in `B4`/`B6`), `lo <= hi` under `signed`, and pairwise disjoint ranges.

### m-3. Minor cross-lane spec inconsistencies and `eval` float edge cases
* **Evidence:**
  1. `PLAN.org` C1 forbids `f80` block parameters, while `lane_backend.md:52, 114` (`R4a`) budgets `f80` bit copies for block parameters.
  2. `PLAN.org` §7 ("Not doing yet") omits tail calls and large-frame stack probing (`sub rsp, N > 4096` guard-page skip; noted only at `lane_backend.md:136`).
  3. `lane_ssa.md:537` skips NaN for `FToSI`/`FToUI` but doesn't mention skipping NaN for `FExt`/`FTrunc` (where NaN payload/sign may differ) or ensuring `FToUI(-0.5)` folds to `0` (defined in C11 6.3.1.4p1) rather than treating `< 0.0` as out-of-range.
* **Proposed change to `PLAN.org`:** Align `R4a` with C1, list tail calls and stack probing in §7, and tighten `B4`'s float `CastKind` eval spec.

### m-4. Pre-existing `ret_bufs` alignment bug (`select.rs:207`) risks propagation into `R2b`
* **Evidence:** `src/backend/select.rs:207` reserves aggregate call/va_arg return buffers with `reserve(size.next_multiple_of(8), 8)`, ignoring `ret.ty().align()` (under-aligns 16-byte `struct { long double x; }` or `_Alignas(16)` structs).
* **Proposed change to `PLAN.org`:** Note in `R2b` to preserve `ret.ty().align().max(8)` (and route `> 16` via the `rsp` over-aligned region) instead of copying `select.rs:207` verbatim.

---

## Claim Spot-Check Table (35 Claims Checked)

| # | Plan Citation | Claim | Verdict | Actual `file:line` & Evidence |
|---|---|---|---|---|
| 1 | `lane_ssa.md:60,218` | Address of slot only taken via `SlotAddr` (`ir/types.rs:136-141`); `addr_taken` set only at `AddrLocal` (`hir/build.rs:424-436`), dropped at `ir/lower.rs:45` | **CONFIRMED** | `ir/types.rs:136-141`; `verify.rs:866-887` (`inst_slot` only `Load`/`Store`/`SlotAddr`); `hir/build.rs:430` is sole `AddrLocal` emitter; `ir/lower.rs:45` maps `l.ty` only. |
| 2 | `lane_ssa.md:59,242` | Verifier forces `Load`/`Store` `ty == slot ty` (`verify.rs:400-429`, `:408`, `:423`) | **CONFIRMED** | `src/ir/verify.rs:408` (`Load`), `:423` (`Store`). (Does not check `signed` consistency across multiple loads of one slot.) |
| 3 | `lane_ssa.md:61,224` | `volatile` has no BB-IR home, always false upstream (`ir/lower.rs:356-358`, `hir/types.rs:332-341`, `hir/build.rs:245-249`); sema erases qualifiers | **CONFIRMED** | `ir/lower.rs:356-358`, `hir/types.rs:332-341`, `hir/build.rs:245-250`, `sema.rs:8299-8313` (`erase_scalar`). (Note `hir/types.rs:333` comment is stale about `addr_taken`.) |
| 4 | `lane_ssa.md:305` | `IBin`/`ICmp` computed with 64-bit instructions regardless of `ty` (`select.rs:1170-1237`) | **CONFIRMED** | `select.rs:1170-1239` (`IBin`) and `1240-1259` (`ICmp`, omitted from cited range). All 13 `IBinOp`s and 10 `IPred`s emit 64-bit `MInst`s. |
| 5 | `lane_ssa.md:301,546` | hir-gen re-canonicalizes every narrow `IBin` result with `Convert` (`hir/build.rs:794-817`) | **IMPRECISE** | True in `hir/build.rs:794-817` (`emit_int_bin`), **but** `src/ir/lower.rs:226-246` emits narrow `IBin::Sub` (`ty: frame.ty`, e.g. `I32`) for switch case ranges with **no** `Convert`. |
| 6 | `lane_ssa.md:244-246` | Bit-field RMW expands to `LoadPtr`/`StorePtr` on `Agg` record address (`hir/build.rs:497-557`) | **CONFIRMED** | `src/hir/build.rs:493-560` (`load_unit`, `read_bits`, `write_bits`); bit-fields only live in `Agg` records reached via `place_addr`. |
| 7 | `lane_ssa.md:179` | `abi.rs` and `machine.rs` only see `BlockId -> LabelId` (`src/backend/abi.rs:13`, `:336-337`) | **WRONG** | `abi.rs:13` is blank and `:336-337` is `TransportPlan::args()`. The actual lines are **`src/backend/machine.rs:13`** and **`machine.rs:336-340`**. `abi.rs` never mentions `BlockId`/`LabelId`. |
| 8 | `lane_ssa.md:120,143` | `dst_type` can be moved from `select.rs:1703` as the shared register-type lookup | **WRONG** | `src/backend/select.rs:1703-1714` returns `None` for `IBin`/`ICmp`/`FCmp`/`*Addr`/int `Convert`, and `Type::Agg` (not `Ptr`) for aggregate `Call`/`VaArg`. It only detects `F80`. |
| 9 | `lane_ssa.md:188,321` | Prologue stores ABI argument registers into `SlotId(0..N)` (`select.rs:513-560`) | **IMPRECISE** | Parameter homing runs **`select.rs:510-565`** (`reg_args` loop starts at `:510`, `AggStack` ends at `:565`). Line `513` is the closing brace of `reg_args`. |
| 10 | `lane_ssa.md:566` | Aggregate call results keyed by `RegId` in `ret_bufs` (`select.rs:457-469`) | **CONFIRMED** | `src/backend/select.rs:457-471` (also includes aggregate `VaArg` at `:466-470`, not only `Call`). |
| 11 | `lane_ssa.md:186` | "Two scratch registers, values in memory (`select.rs:30-33`, `load_val :825`)" | **IMPRECISE** | `select.rs:31-33` only defines `SPILL_WIDTH`; no scratch-reg constants exist there, and `va_arg` (`select.rs:699-785`) uses 6 scratch GPRs (`rax,rcx,rdx,rsi,rdi,r8`). `load_val` is at `:825`. |
| 12 | `lane_ssa.md:262-265` | `returns_twice` is TBD (`sema.rs:7479-7509`); glibc `<setjmp.h>` omits the attribute on `_setjmp`/`__sigsetjmp` | **CONFIRMED** | `src/sema.rs:7479-7520` (`"returns_twice"` at `:7509`); verified in glibc 2.42 `setjmp.h`: `setjmp`, `_setjmp`, `__sigsetjmp` have only `__THROWNL` (`__nothrow__`). |
| 13 | `lane_ssa.md:517,538` | `ConstVal` (`sema.rs:383-476`); `ConstVal::cmp` (`:411-430`) is literally `IPred::eval` | **CONFIRMED** | `src/sema.rs:353-480` (`ConstVal`); `ConstVal::cmp` at `:411-431` is exact 64-bit `IPred::eval`. |
| 14 | `lane_ssa.md:614-615` | `CHELLSEY_FLAGS` appended to compile at `run.py:535-537` feeds `run_tests.py --matrix --cflags=...` | **WRONG** | `run.py:535-538` is only the single-file path; `--matrix` (`run.py:395,439`) returns at `:509` and never reaches `:535`. Must hook `our_cmd` at `run.py:506`. |
| 15 | `lane_ssa.md:607` | `--dump=ir` (`DumpStage`, `src/main.rs:54-55`) | **IMPRECISE** | `DumpStage` enum is at `src/main.rs:20-27`; lines `54-55` are the `Cli::dump` field. |
| 16 | `lane_ssa.md:599` | `-O1`/`-O2`/`-O3`/`-Os`/`-Og` accepted and ignored (`src/main.rs:222-229`) | **CONFIRMED** | `src/main.rs:222-230` (also ignores `-O`, `-O0`, `-Oz`). |
| 17 | `lane_ssa.md:582,589` | `run_tests.py` builds debug (`:362`); `ir::verify` at `src/main.rs:761` | **CONFIRMED** | `run_tests.py:362` (`cargo build --quiet`); `src/main.rs:761`. |
| 18 | `lane_ssa.md:56,63,64` | Single def (`verify.rs:285-298`), `id == index` (`:288-290`), no branch to `bb0` (`:312-314`), dominance (`:320`, `:792-836`) | **CONFIRMED** | Exact line matches in `src/ir/verify.rs`. |
| 19 | `lane_ssa.md:121` | `InstKind::effect()` mirrors `hir/types.rs:99-121` | **CONFIRMED** (but hazardous) | `src/hir/types.rs:99-121` exists as cited, but classifies trapping `IBin` div/rem as `Effect::Pure`. |
| 20 | `lane_ssa.md:67,183` | `Trap` is an instruction (`ir/types.rs:191-192`); spill frame sized by `max(dst)+1` (`select.rs:99-108`, `debug_assert :266`) | **CONFIRMED** | `src/ir/types.rs:191-192`; `src/backend/select.rs:99-110, 266`. |
| 21 | `lane_backend.md:27,84` | `Reg` has 8 GPRs, `Xmm` has `xmm0-7` (`machine.rs:16-43,112-145`); encoder (`:676-736`) lacks REX.X and needs r12/r13 SIB/disp0 coverage | **IMPRECISE** | `Reg`/`Xmm` and lack of REX.X/indexed-SIB confirmed, **but** `mem_indirect` (`machine.rs:703-717`) **already** implements `r12` (`base&7==4` SIB `0x24`) and `r13` (`base&7==5` `mod=01 disp8=0`). |
| 22 | `lane_backend.md:29` | `va_arg`, float conversions, and FP compares emit internal control flow (`select.rs:662-804, 1050-1121`) | **IMPRECISE** | `va_arg` (`662-806`), `u64_to_float` (`1087-1102`), `float_to_u64` (`1106-1120`), and `convert_x87` (`979-1045`, omitted) emit branches, **but** `fcmp` (`1050-1082`) is completely branchless (`ucomi`+`setcc`+`and`/`or`). |
| 23 | `lane_backend.md:62` | Verifier permits cross-component unreachable uses (`verify.rs:318-334, 1258-1272`) | **IMPRECISE** | `verify.rs:1258-1272` tests unreachable-using-**reachable** (entry) def; disjoint unreachable-to-unreachable uses ARE rejected (`verify.rs:829-834`). |
| 24 | `lane_backend.md:82` | Pointer scaling (`hir/build.rs:837-872`), indirect accesses (`select.rs:1306-1315, 1396-1425`), cmp+branch (`:1240-1257, 1629-1634`) | **IMPRECISE** | `scale_index` is `hir/build.rs:837-867`; `select.rs:1396-1410` is `GlobalAddr` TLS/GOT, not indirect loads/stores (which are `1411-1426`, plus `f80` at `1306-1317`); `CondBr` is `1630-1635`. |
| 25 | `lane_backend.md:58` | Dynamic realignment is one-time prologue mask (`select.rs:183-199, 226-232, 497-504`) | **CONFIRMED** | `src/backend/select.rs:183-200, 226-232, 497-504`. |
| 26 | `lane_backend.md:90` | `MFunc::frame_size` finds `SubRsp` (`machine.rs:533-555`) | **CONFIRMED** | `src/backend/machine.rs:551-556`. |
| 27 | `lane_backend.md:27` | `abi.rs:627-637, 651-659` and `select.rs:579-599` index `Xmm::ALL` directly for ABI args/varargs saves | **CONFIRMED** | `src/backend/abi.rs:633, 656`; `src/backend/select.rs:596`. |
| 28 | `lane_backend.md:99` | Harnesses launch binaries directly without `ulimit -v` (`run.py:129-139`, `tests/abi.rs:34-43, 176-177`) | **CONFIRMED** | `run.py:129-140`, `tests/abi.rs:34-44, 176-177`. |
| 29 | `lane_backend.md:98` | `tests/abi.rs` tests at lines `47, 183, 340, 656, 953, 1262` | **CONFIRMED** | Exact test function start lines in `tests/abi.rs`. |
| 30 | `lane_switch_and_baseline.md:124` | `verify.rs:889-903`, `:308-315`, and `select.rs:1583` are the **only** places matching `Terminator` exhaustively | **WRONG** | Misses `src/ir/types.rs:458-468` (`Display`), `src/ir/verify.rs:303-307` (void `Ret`), and `src/ir/verify.rs:335-349` (`Ret`/`CondBr` operand checks). |
| 31 | `lane_switch_and_baseline.md:126,159` | `.rodata` via `object.rs:66-76`; data relocs hardcoded Absolute/8 at `object.rs:195-208`; readonly+reloc globals forced to `.data` at `select.rs:374-385` | **WRONG** (shifted lines) | `DataSection::Rodata` is `object.rs:80-88`; data reloc Absolute/64 is `object.rs:186-218` (`:210-214`); readonly+reloc -> `.data` is `select.rs:389-398`. |
| 32 | `lane_switch_and_baseline.md:125,160` | Encoder avoids SIB/RIP escapes (`machine.rs:703-717`); `mem()` has a no-SIB invariant (`:6,19`); `LeaSymbol` encoder `:855-858` | **IMPRECISE** | `machine.rs:696-701` (`mem_rsp`) and `:707-710` (`mem_indirect`) already emit SIB `0x24`, and `:711-714` handles RIP-rel escape. `LeaSymbol` encoder is `:851-862`. |
| 33 | `lane_switch_and_baseline.md:123` | `ir/lower.rs:300-335` collects switch markers and `:308-311` preserves fallthrough into cases | **IMPRECISE** | `ir/lower.rs:300-311` is `Goto`/`Label`. `Case`/`CaseRange`/`Default` markers and fallthrough are at **`ir/lower.rs:312-348`**. |
| 34 | `lane_switch_and_baseline.md:161` | Existing fixups patched at `machine.rs:1068-1081` | **IMPRECISE** | `Encoder::finish` fixup loop is at **`machine.rs:1076-1088`** (`1068-1073` are x87 opcodes). |
| 35 | `lane_switch_and_baseline.md:167` | Computed goto rejected at `src/ast/parse.rs:1906` | **CONFIRMED** | `src/ast/parse.rs:1906`: `"computed \`goto\` is not yet supported (TBD)"`. |
