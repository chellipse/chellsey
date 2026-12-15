# Baseline measurements + switch-lowering plan (chellsey)

Worktree crew-pi-211, release chellsey (`nix develop --command cargo build --release`, gcc 15.2 in same shell).
No tracked files changed (`git status`: only untracked `.probe/`). All test-binary runs wrapped
`( ulimit -v 4194304; ulimit -s 262144; timeout 60 … )`, sequential only. Reproduce:
`nix develop --command bash .probe/bench/run_bench.sh` — **full run 5m41s** (builds + 5-run medians +
analysis; `SKIP_BUILD=1` reuses `.probe/build`, ~3m). Raw log: `.probe/bench/run1.log`.

## Part 1 — Baselines

### Workloads
- **big.txt** 25,218,371 B deterministic (repo+probe `.c/.h/.rs` sources repeated with counter banners,
  `.probe/bench/gen_data.py`). bzip2 `-1` compress+decompress; minigzip gz+gunzip (round-trip verified vs input for all variants).
- **big.json** 3,042,541 B (20,000 objects, sha256-chained). `cjson_bench.c`: parse→PrintUnformatted→delete ×20.
- **Lua scripts** (`.probe/bench/{fib,numeric,churn,sort}.lua`), sized gcc-O2 ≈0.14–0.45 s each
  (deliberately < the suggested 1–3 s/script: at chellsey's 7–23× slowdown, 1–3 s gcc scripts would make
  5-run medians dominate the session for no extra information; ratios are what matter below).

### a. Runtime — medians of 5 (s)

| workload | chellsey | gcc -O0 | gcc -O1 | gcc -O2 | ch/O0 | ch/O2 |
|---|---|---|---|---|---|---|
| bzip2 `-1` c+d, 24 MiB | 8.822 | 3.194 | 1.491 | 1.499 | 2.8× | 5.9× |
| minigzip gz+gunzip | 3.416 | 1.213 | 0.746 | 0.719 | 2.8× | 4.8× |
| cJSON parse/print ×20 | 3.832 | 1.787 | 1.847 | 1.856 | 2.1× | 2.1× |
| lua fib | 3.191 | 0.679 | 0.143 | 0.139 | 4.7× | 23.0× |
| lua numeric | 5.568 | 1.590 | 0.358 | 0.311 | 3.5× | 17.9× |
| lua churn | 3.255 | 0.919 | 0.471 | 0.448 | 3.5× | 7.3× |
| lua sort | 2.796 | 0.841 | 0.319 | 0.275 | 3.3× | 10.2× |

Notes: cJSON is malloc/libc-bound — gcc -O0≈-O2 (1.0×) and chellsey is only 2.1× behind both.
Preliminary churn/sort chellsey runs bimodal (2.7 vs 3.3 s) — shared-machine noise; medians reported as-is.
Reference: gcc-O2 `-DLUA_USE_JUMPTABLE=1` vs `=0` differs ≤1.06× on all four scripts (0.137/0.294/0.441/0.276 s):
at -O2 the dispatch is already a 6-instruction jump-table sequence (below), so computed-goto replication buys ~nothing there.

### b. Code size — `.text` bytes (`size -A`)

| program | chellsey | gcc -O0 | gcc -O1 | gcc -O2 | ch/O0 | ch/O1 |
|---|---|---|---|---|---|---|
| bzip2 | 546,343 | 106,531 | 64,023 | 72,757 | 5.1× | 8.5× |
| minigzip (zlib) | 557,547 | 87,822 | 57,210 | 62,946 | 6.3× | 9.7× |
| lua | 1,335,038 | 267,206 | 168,325 | 205,155 | 5.0× | 7.9× |
| cJSON bench | 114,647 | 22,147 | 13,965 | 15,729 | 5.2× | 8.2× |
| **total** | **2,553,575** | 483,706 | 303,523 | 356,587 | 5.3× | 8.4× |

Uniform ~5× vs -O0 across all four — consistent with spill-everything (~60% stack memops, §e) rather than program-specific bloat.

### c. Stack frames — largest `sub $N,%rsp` per function (objdump -d)

Top-15 chellsey vs gcc -O0 (full lists in run1.log); histogram = bucket counts over all functions in binary.

- **bzip2**: ch max 45,616 (`BZ2_decompress`; next `sendMTFValues` 37,072, `uncompressStream` 11,520, `mainSort` 11,264, `fallbackSort` 6,176) vs gcc-O0 max 4,096 (five 4,096 `char buf[4096]`-style frames; `mainSort` 3,456, `BZ2_decompress` 384).
  Hist ch `{>8k:7, 1k-8k:27, 257-1k:17, 65-256:55, 1-64:52, 0:44}` vs gcc-O0 `{1k-8k:8, 257-1k:3, 65-256:14, 1-64:49, 0:82}`.
- **minigzip**: ch max 21,648 (`inflate`) vs gcc-O0 max 4,096 (`gz_compress`/`gz_uncompress`); `deflate` 11,152 vs 80; `longest_match` frame small both (not in top-15 either).
  Hist ch `{>8k:5, 1k-8k:40, 257-1k:56, 65-256:87, 1-64:66, 0:38}` vs gcc `{1k-8k:4, 65-256:11, 1-64:108, 0:73}`.
- **lua**: ch `luaV_execute` **81,504** (confirms brief) vs gcc-O0 3,072, gcc-O2-JT 120. Next ch: `luaL_loadfilex` 9,232, `llex` 3,792.
  Hist ch `{>8k:2, 1k-8k:76, 257-1k:419, 65-256:526, 1-64:156, 0:99}` vs gcc-O0 `{1k-8k:23, 257-1k:9, 65-256:97, 1-64:837, 0:222}` — chellsey has *zero* small-frame economy: 419 functions sit in 257 B–1 KiB.
- **cJSON**: ch max 1,968 (`parse_object`) vs gcc-O0 max 112. Hist ch `{1k-8k:10, 257-1k:30, 65-256:47, 1-64:27, 0:36}` vs gcc `{65-256:6, 1-64:80, 0:58}`.

Frame size ≈ 8 B × (#SSA regs) (`src/backend/select.rs:265-271` `spill()` = `-8*(reg+1)`, `:94-160` FrameLayout reserves per-reg slots, never reused).

### d. Compile time + peak RSS (single-shot whole-program compile, GNU time; `.probe/bench/compile_time.py`)

| program | chellsey | gcc -O0 | gcc -O2 |
|---|---|---|---|
| cJSON bench (2 TU) | 0.15 s / 14.1 MiB | 0.19 s / 45.4 MiB | 0.49 s / 55.7 MiB |
| bzip2 (8 TU) | 0.43 s / 23.8 MiB | 0.52 s / 46.8 MiB | 2.17 s / 81.8 MiB |
| zlib minigzip (16 TU) | 0.73 s / 42.9 MiB | 0.84 s / 43.4 MiB | 2.09 s / 55.9 MiB |
| lua (33 TU) | **1.81 s / 83.7 MiB** | 2.00 s / 60.0 MiB | 5.56 s / 81.2 MiB |

chellsey is already the fastest compiler here and lean except lua (83.7 MiB — the 81 KiB-frame IR for `luaV_execute` plus 33 TUs held before encoding). No compile-time work needed for items 1–5; watch that regalloc doesn't regress lua RSS.

### e. Hot functions (perf-confirmed: bzip2 gcc-O2 profile mainSort 46% + mainGtU 21%; minigzip longest_match 62% + deflate_slow 27%; lua numeric luaV_execute 56%)

Stack-memop share = instructions with `(%rbp)`/`(%rsp)` operand (`.probe/bench/analyze.py`):

| function | chellsey insns / stack% | gcc -O1 insns / stack% |
|---|---|---|
| bzip2 `mainSort` | 3670 / **63.8%** | 1058 / 18.1% |
| bzip2 `fallbackSort` | 2045 / 60.1% | 723 / 8.9% |
| zlib `longest_match` | 1144 / **61.5%** | 156 / 10.3% |
| zlib `deflate_slow` | 2787 / 60.1% | 351 / 0.6% |
| lua `luaV_execute` | 36890 / **60.3%** | 3731 / 13.6% |
| cJSON `cJSON_ParseWithLengthOpts` | 524 / 54.6% | 111 / 21.6% |

Inefficiency classes (counts from the same pass):

1. **Spill/reload round-trip for every SSA value** (dominant, ~60% of all instructions): each result is stored to its slot then immediately reloaded by its consumer. E.g. chellsey `longest_match` computing `s->window + 0xbc`: `mov -0x840(%rbp),%rax; mov %rax,-0x8(%rbp); mov -0x8(%rbp),%rax; mov $0xbc,%rcx; add %rcx,%rax; mov %rax,-0x10(%rbp); mov -0x10(%rbp),%rcx; mov (%rcx),%eax; mov %rax,-0x18(%rbp); mov -0x18(%rbp),%rax; mov %eax,-0x848(%rbp)` — 11 insns for a folded `mov 0xbc(%r12),%esi` in gcc-O1 (1 insn, register-resident base).
2. **Compare materialized to 0/1, stored, reloaded, re-tested**: `ICmp`→`cmp/setcc/movzbq/store` then `CondBr`→`load/test/jne` (setcc counts: mainSort 45, luaV_execute 373, longest_match 33 in chellsey; ~0 in gcc-O1 which branches on flags directly). ~10 insns per comparison where gcc needs 2.
3. **Address arithmetic not folded**: every `base+const` and `base+idx*scale` is a separate IBin on spilled temps (`imul $4` via rcx materialization, `add`, store, reload — see mainSort excerpt in run1 analysis); no `(%base,%idx,4)` or displacement folding, hence `movslq`+`imul` chains.
4. **Linear switch chains** (see Part 2): Lua dispatch executes **30–46 compares/opcode dynamically** (instrumented build, `.probe/bench/instr_lua.py`: 83 cases, avg position fib 46.3 / numeric 30.8 / churn 29.8 / sort 33.9; 15.0M–73.1M Lua ops per script). At ~10 insns/compare that is ~300–460 of the ~911 dynamic insns/opcode (perf: chellsey numeric 66.6B insns / 73.1M ops = 911; gcc-O2 6.09B/73.1M = 83).
5. **Redundant canonical-extension churn**: narrow loads/stores re-extend (`movslq -0x1e90(%rbp),%rax; mov %rax,-0x8(%rbp); mov -0x8(%rbp),%rax`) because each `Convert` is also spilled.

Excerpts (abridged, full disasm reproducible via objdump commands in run1.log session):

chellsey mainSort (compare-then-test + spill chain):
```
movslq -0x1e90(%rbp),%rax ; mov %rax,-0x8(%rbp) ; mov -0x8(%rbp),%rax
mov $0x4,%rcx ; cmp %rcx,%rax ; setge %al ; movzbq %al,%rax
mov %rax,-0x10(%rbp) ; mov -0x10(%rbp),%rax ; test %rax,%rax ; jne …
```
gcc-O1 mainSort: `cmp $0x3,%r9d ; jg …` (flags straight to branch, args in callee-saved regs).

chellsey luaV_execute dispatch (per case):
```
mov -0x78(%rbp),%rax        ; reload scrutinee spill
mov $0x0,%rcx ; cmp %rcx,%rax ; setne %al ; movzbq %al,%rax
mov %rax,-0x80(%rbp) ; mov -0x80(%rbp),%rax ; test %rax,%rax ; jne target
jmp next_compare_block
```
gcc-O2 luaV_execute dispatch (both JT=0 and =1; 6 insns):
```
mov (%r14),%r10d ; and $0x7f,%eax ; cmp $0x51,%eax ; ja default
movslq (%r12,%rax,4),%rax ; add %r12,%rax ; jmp *%rax     ; 4-byte table-relative entries
```
gcc-O2 JT=1 computed-goto form: `jmp *(%r12,%rax,8)` (8-byte absolute entries, dispatch replicated at each case tail).

## Part 2 — Switch lowering plan

### Current representation (file:line)
- HIR: markers, not arms — `Item::Case{value:i64}` / `CaseRange{lo,hi}` / `Default` (`src/hir/types.rs:304-306`), inside `RegionKind::Switch{ty, scrut, body}` (`:329`); Duff's-device legal at any depth. Built in `src/hir/build.rs:1243-1256` (`lower_switch`), markers at `:1155`.
- Sema already did the hard parts: promoted discriminant type, case values converted to it and (wide bit-field) truncated to N bits (`src/sema.rs:4305-4333` `eval_case_const`, acc at `:305-313`, narrow set at `:4630-4638`); duplicates/overlaps rejected with ranges in i128 math (`:323-345`); empty GNU ranges dropped (`:4364-4367`, never reach HIR).
- IR lowering: `src/ir/lower.rs:53-60` `SwitchFrame{cases: Vec<(lo, Option<hi>, BlockId)>, default}` collected during body walk (`:181-211`, `:300-335`); dispatch built **after** body as a linear chain of `ICmp Eq` (+ range: `Sub`+`ULe` unsigned trick, `:212-255`) each in its own block ending in `CondBr`. Fallthrough into case blocks preserved (`:308-311`).
- IR types: `Terminator::{Ret,Br,CondBr}` only (`src/ir/types.rs:221-229` — comment literally anticipates `Switch`); verifier `term_uses`/`term_targets` (`src/ir/verify.rs:889-903`) + target checks (`:308-315`) are the only places pattern-matching terminators exhaustively (plus `select.rs:1583` `term()`).
- Backend today: `Mem::{Frame,Incoming,Outgoing,Indirect(Reg)}` (`src/backend/machine.rs:346-352`) — no indexed/SIB-with-index operand; encoder explicitly avoids SIB/RIP escapes for plain `[reg]` (`:703-717`). `Jmp(LabelId)`/`JmpCc` exist (`:488-489`); `CallIndirect{target:Reg}` = `FF /2` exists, no `FF /4` jmp-indirect. `LeaSymbol` (RIP-rel by symbol name, PcRel32) exists (`:470-471`, encoder `:855-858`). Fresh synthetic labels available: `FuncSel.next_label` (`select.rs:473,493,852`).
- Object writer: `.rodata` via `DataSection::Rodata` (`object.rs:66-76`); data relocs are **hardcoded 8-byte Absolute** (`object.rs:195-208`) and readonly-with-relocs globals are forced to `.data` for PIE (`select.rs:374-385` comment+code). No PC-relative data-reloc kind.
- Spec (`middle_end_design.org`, read-only): MIR must have abstract `switch` terminator, "strategy selection deferred to backend" (`:384-385`), boundary table "Jump table vs compare tree | backend" (`:421`); computed goto → `indirect_br` over `block_address` (`:332-336`, MIR-CALL-5).

### Decision: abstract `Switch` terminator in IR, strategy in backend `select`
Add to `src/ir/types.rs:224`:
```rust
Switch { scrut: Value, ty: Type, signed: bool,
         default: BlockId, cases: Vec<(i64, i64, BlockId)> }  // (lo,hi,target), hi==lo for plain case
```
- `lower.rs` stops emitting the chain: dispatch block gets this terminator (frame already collects exactly this; range entries keep `hi` instead of `Option`+sub trick). Body elaboration, Duff fallthrough, nested switches untouched.
- Why backend strategy, not IR compare-tree: (1) spec mandates it (above); (2) mem2reg/regalloc planners (items 1/2) get one clean terminator with a single use (`scrut`) instead of O(n) synthetic blocks to liveness-analyze; (3) strategy needs machine facts backend owns (table in .rodata, SIB encoding, label patching); (4) `select::term()` already materializes scrut into a register — binary search and jump table are both local code-sequence choices with synthetic labels (`next_label`).
- Why not backend-only (keep chain in IR, optimize in select): select would have to pattern-match O(n) CondBr blocks — fragile, and every later pass pays for the chain. Rejected.
- `signed` must be threaded: HIR `Switch{ty}` is signless machine `Type` (`hir/build.rs:1255` `disc.ty().machine_ty()`); add `signed: bool` there from sema's promoted `IntTy` (available at `hir/build.rs:1248` via disc type), through HIR region → IR frame → terminator. Case `i64`s are already converted in sema (`eval_case_const`), so no width logic moves.

### Strategy selection (in `select::term`, per Switch)
Normalize first: map each case to order-preserving `u64` key `k(v) = (v as u64) ^ (signed ? 1<<63 : 0)`; sort by `k(lo)`. Ranges stay intervals `[k(lo),k(hi)]`. All runtime tests then operate on `k(scrut)` computed by one `xor $signbit` (signed only) — or equivalently bias-subtract per cluster. This handles signed/unsigned/64-bit uniformly and matches sema's i128 ordering (ranges verified non-overlapping there).

Day-one (ship together, all in select):
1. **0 cases** → `Br(default)` (preserves today's default-only/empty behavior at IR level instead: lower emits plain Br; keep terminator only when ≥1 case — verifier-friendly).
2. **1–3 cases, or sparse** → existing chain shape but emitted directly (cmp+jcc, no materialized blocks). Keep as fallback.
3. **Balanced binary search tree**, depth ⌈log2(n+1)⌉ — the big safe win: Lua 83 cases: 30–46 avg compares → ≤7. No tables, no relocs, no encoder changes beyond synthetic labels. Use when jump-table density test fails.
4. **Jump table per dense cluster**: cluster sorted keys greedily; a cluster qualifies when `span ≤ max(16, 4·count)` and `span ≤ 4096` entries (tune; gcc-like). Clusters connected to the search tree: binary-search over cluster ranges, each dense cluster entered via:
   ```
   mov scrut,%rax ; sub $lo_k,%rax ; cmp $span-1,%rax ; ja default_or_next_cluster
   lea table(%rip),%rcx ; movslq (%rcx,%rax,4),%rax ; add %rcx,%rax ; jmp *%rax
   ```
   (immediates via existing MovImm-to-reg pattern on the spill backend; `cmp imm` fusion comes free later with item 3.)
5. Case ranges: a range is a naturally dense interval — if `hi-lo ≤ 4096` it becomes a cluster filled with one target; larger ranges stay as interval nodes in the search tree (`cmp lo / cmp hi` unsigned after bias). Empty ranges cannot occur (sema drops them).
6. Bit-test trick (small sparse sets ≤64 values in a ≤64-wide window: `mov $mask,%rcx; bt %rax,%rcx; jc target`): **later** — micro-win, extra encoder form (`0F A3`), only worth it after regalloc. Stretch-goal.

### Jump-table representation: 4-byte table-relative in .rodata (recommended)
Entries `i32 = target_addr − table_base_addr`, PIC-friendly, zero dynamic relocs — exactly gcc -O1/-O2's JT=0 form quoted above (`movslq (%r12,%rax,4)`). Rejected for day-one: 8-byte absolute `R_X86_64_64` entries (`jmp *table(,%rax,8)`) — needs writable `.data.rel.ro` + `R_X86_64_RELATIVE` dyn relocs under PIE (cf. `select.rs:385` routing readonly+reloc globals to `.data`), and in a relocatable `.o` forces per-entry relocs against the function symbol with label-offset addends known only after encoding.
Mechanics for 4-byte form:
- Table is generated data, not a C global: synthesize in `encode_program` (`machine.rs:1099`) **after** each func is encoded (label offsets known then). Backend carries in `MFunc` a side list `jump_tables: Vec<(table_name, Vec<LabelId>)>` recorded when select emits a table reference; encoder returns label offsets; `encode_program` builds `EncodedData{section: Rodata, align: 4, bytes: zeros(4n), relocs: PcRel32-to-func-symbol}` with addend `label_off + 4·i` (derivation: PC32 value `S+A−P` with `S`=func symbol addr, `P`=entry addr ⇒ `target−table_base` iff `A = label_off + 4i`; table's own .rodata offset cancels). Needs: new `DataRelocRecord.kind` (today `object.rs:195-208` hardcodes Absolute/8) → add `PcRel32` variant mapped to `RelocationKind::Relative, size:32`, and a `size` field on data relocs (or two record types). Table symbol name: internal, collision-proof (`__chellsey_jt_<funcidx>_<n>`), referenced by existing `LeaSymbol` (PcRel32 vs symbol — already supported).
- Encoder additions: indexed load `movslq disp(base,index,4)` (SIB: scale=2; new `Mem::Indexed{base,index,scale}` or dedicated `MInst::MovsxdIndexed` — dedicated is less invasive: `mem()`'s no-SIB invariant at `machine.rs:6,19` stays for other forms), `JmpIndirectReg` (`FF /4`, mirror `CallIndirect` `FF /2`), existing `JmpCc` for bounds `ja`. AsmRenderer must handle both new forms (exhaustive match — compiler forces it).
- Fallback if PC32-to-func-symbol sizing hits `object`-crate friction: emit the table at the tail of the function's own `.text` bytes in `Encoder::finish` (entries patched like existing fixups `:1068-1081`, no relocs at all) — slightly unusual (data in text, still RX/readable) but zero object-writer change. Decide with a 30-line spike before committing to the .rodata path.

### Interaction with items 1/2/3 (mem2reg, regalloc, isel)
**Ships first, standalone — confirmed by Part 1.** Binary-search stage needs nothing new (cmp/jcc/synthetic labels exist). Jump-table stage needs only the two new MInst forms + table synthesis; on today's spill backend the sequence is ~10 insns total vs ~300–460 avg dispatch insns today (30–46 compares × ~10). Estimated ceiling on Lua scripts: dispatch is ~1/3 of dynamic insns (911/opcode total, §e.4) → up to ~25–30% on interpreter-bound scripts, ~80% of that from binary search alone. Caveat: after regalloc+isel (item 3) each compare drops to ~2 insns and dispatch share shrinks; the jump table then matters less (gcc JT on/off = 1.0× at -O2) — another reason to land the cheap 80% (search tree) immediately and the table as stage 2. No dependency on liveness (scrut is a terminator use; `term_uses` extension is one line).

### Computed goto (`&&label`, `goto *p`): not free, but ~half the machinery is shared
Frontend today hard-rejects it: `src/ast/parse.rs:1906` "computed `goto` is not yet supported (TBD)" — no `&&` label-address expression, no void*-label semantics in sema. What switch work gives for free: `JmpIndirectReg`, label-offset→address reloc plumbing (the PC32 table math is the same trick), `indirect_br` successors enumeration (`term_targets`). Still needed: parse/sema for `&&label`/`goto *expr`, a `BlockAddress` const/IR value, verifier rule that taken-address blocks aren't merged (spec MIR-CALL-5), and static/local label-pointer tables (Lua's `ljumptab.h` stores absolute `void*` entries — relocatable form is a design question). Estimate as its own item after switch stage 2; Lua JT=1 build is the acceptance test.

### Tests
Existing coverage to keep green: `c_test_files/switch/*.c` (basic, case_conversions, case_ranges, const_label{,_unsigned}, default{,_middle}, duff_interleaving, fallthrough, in_loop, many_labels, no_match) — run via the harness after every stage. Add: dense 0..80 switch (Lua-shaped, no default), sparse huge-value switch (binary search path), negative+unsigned-64 discriminants (`0xFFFF…` cases), wide range `case 0 ... 100000`, default-only, empty switch, switch-in-loop, nested switches, Duff + jump table combined, wide bit-field discriminant switch (sema N-bit regression), snapshot tests for `--dump-ir` Switch printing, encoder tests (SIB `movslq`, `FF /4`) in `machine.rs` style (`:1515` gnu-as comparison harness), object test: readelf shows `.rodata` table + PC32 relocs, PIE-linked binary runs.

### Staging (each <~500 net lines, tree green, in order)
| # | goal | files | size | done-when |
|---|---|---|---|---|
| S0 | spike: 4B-entry PC32 reloc math + SIB encoding in a scratch prog | .probe only | ~0 tracked | linked PIE exec jumps correctly / fallback-to-.text-tail decided |
| S1 | thread `signed` HIR→IR; add `Terminator::Switch` + verifier + dump | `hir/{types,build}.rs`, `ir/{types,lower,verify}.rs` | ~250 | IR snapshots show `switch`; chain still emitted by backend-as-tree? No — S1 keeps old chain via backend lowering of Switch (linear, select) so behavior identical |
| S2 | backend binary-search-tree lowering (replaces linear chain) | `backend/select.rs` term() | ~200 | switch tests green; lua bench dispatch insns/opcode drops (measure via instr_lua avg→≤7) |
| S3 | jump-table clusters + `MovsxdIndexed`/`JmpIndirectReg` + table synthesis + object PcRel32 data relocs | `backend/{machine,select,object}.rs` | ~450 | dense-switch tests + Lua-shaped test green; readelf `.rodata` table; lua numeric ≥15% faster |
| S4 | tuning: cluster thresholds, bit-test trick, `cmp imm` fusion point | `backend/select.rs(,machine.rs)` | ~150 | bench table re-run; no regressions in c_test_files |

S1's trick — lower `Switch` in select as today's linear chain first — keeps every stage independently revertible and lets S2/S3 be pure select changes.
