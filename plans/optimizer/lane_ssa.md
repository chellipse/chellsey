# SSA lane plan: IR shape, mem2reg (item 1), SSA cleanup (item 5)

Planner lane: keystone IR-shape decision + mem2reg + small cleanup set.
Worktree base: `6a15883` (agent-crew/claude-code-201). Every claim about the
code cites `file:line` at that commit. Measurements are from a release build of
this tree on Lua 5.4.7 `lvm.c` (`--std gnu17 -DLUA_USE_JUMPTABLE=0`, because
`&&label` is still TBD), analysed by `.probe/ir_stats.py` over `--dump ir`.

---

## 0. Executive summary

* **Evolve the BB IR in place; do not build a second MIR.** The BB IR already
  *is* MIR-STR-4's memory form. Its registers are already single-definition SSA
  values checked for dominance on arbitrary (irreducible) CFGs
  (`src/ir/verify.rs:1-9`, `:792-836`). The only missing pieces are
  **block parameters**, **edge arguments**, a slot `volatile` flag and an
  edge-iteration API. A parallel MIR would duplicate the instruction enum, the
  printer and the verifier. That is the D-8 debt the campaign deferred
  (CODE_DEBT.org "D-8"), and it would break the migration rule "avoid a
  permanent old pipeline plus new pipeline" (CODE_DEBT.org, "Implementation
  order and migration rules").
* **ABI-HIR is not a prerequisite. It is also no longer the direction.**
  hir_design.org §9 and the note at middle_end_design.org:205 put the psABI in
  `src/backend/abi.rs`, at the cliff. mem2reg and the cleanup passes work on
  language-level calls without change.
* **mem2reg is Cytron-style.** It places parameters at the iterated dominance
  frontier, pruned by per-slot liveness, then renames over the dominator tree
  iteratively. It reuses the existing Lengauer-Tarjan code
  (`src/ir/verify.rs:146-250`), moved into a shared analysis module. Braun et
  al. is rejected. The dominator tree already exists, and Braun's minimality on
  irreducible CFGs needs the extra SCC pass. Braun also only pays off when SSA
  is built during elaboration, which would couple `-O0` to promotion.
* **The v1 optimizer is semantics-exact.** It never exploits UB. Traps,
  NaN-producing FP ops and out-of-range conversions are not folded. Shifts fold
  with the backend's 6-bit count masking. As a result, `-O0` and `-O1` agree
  bit-for-bit even on UB programs. That gives a self-differential oracle that
  needs no UB screen.
* **Cleanup set and order:** `cfg-clean → mem2reg → sccp → simplify (incl.
  copy-prop) → dce → cfg-simplify → simplify → dce → renumber`. One module
  holds the passes (`src/ir/opt.rs`) and one holds the shared CFG/SSA
  infrastructure (`src/ir/analysis.rs`). There is no pass trait and no plugin
  registry.
* **Two frontend facts must be carried first:** per-object `volatile`, which
  sema erases today, and `returns_twice` / setjmp-family detection, which does
  not exist today.

---

## A. IR shape (the keystone)

### A.1 What the BB IR is today

| Fact | Evidence |
|---|---|
| Registers are SSA: one def each; a use must be dominated by its def, including on irreducible CFGs | `src/ir/verify.rs:285-298` (single def), `:320` (dominators), `:792-836` (availability) |
| Values already cross blocks: any dominated use is legal; only joins need memory | e.g. the `lvm.c` dump, `luaV_tonumber_`: `%15` defined in `bb4` is used in `bb9` |
| Locals are slots, `slots: Vec<Type>`; the first N are the parameters | `src/ir/types.rs:238-247`, `src/ir/verify.rs:269-280` |
| A slot is accessed only at its own type | `Load`/`Store` `ty == slot ty` enforced, `src/ir/verify.rs:400-429` |
| Escape is syntactically visible: an address only via `SlotAddr` | `src/ir/types.rs:136-141`; HIR's `addr_taken` is set exactly when `AddrLocal` is emitted (`src/hir/build.rs:424-436`), but it is dropped in elaboration (`src/ir/lower.rs:45`) |
| `volatile` has no BB-IR home and is always false upstream | `src/ir/lower.rs:356-358`; `LocalDecl` flags "always false" (`src/hir/types.rs:332-341`); `new_local` hard-codes `volatile: false` (`src/hir/build.rs:245-249`) |
| Terminators carry no edge payload | `src/ir/types.rs:224-228` |
| Entry block has no predecessors | `src/ir/verify.rs:312-314` |
| Blocks are densely numbered, `id == index` | `src/ir/verify.rs:288-290` |
| `switch` is elaborated into a compare chain (no `Switch` terminator) | `src/ir/lower.rs:181-260` |
| Code after a terminator is elaborated into fresh dead blocks | `src/ir/lower.rs:282-292` |
| `Trap` is an instruction, not a terminator | `src/ir/types.rs:191-192` |

### A.2 Decision: evolve in place

The BB IR becomes "MIR". Memory form and SSA form are **the same data type**.
Memory form is simply "no block has parameters". It needs no mode flag:
mem2reg is legal on any input because it only promotes slots, and the verifier
checks the same rules in both forms.

Justification:
1. The SSA verifier (MIR-STR-2's dominance half) already exists and is good:
   linear Lengauer-Tarjan and Euler-tour dominance queries, already sized for
   100k-case switches (`src/ir/verify.rs:102-105`).
2. The backend, ABI plan and printers all consume this type. A second IR
   would need a second printer, verifier and lowering, or a translation that
   copies fields between near-identical enums. That copying is the exact
   pattern D-8 complains about (`src/ir/lower.rs:356-443`).
3. design.org's long-term graph middle-end *lowers into* "normal basic
   blocks". hir_design.org §1 calls today's `src/ir` "the seed of the
   post-graph BB form". An SSA BB form with block parameters is therefore
   needed whatever happens later: the graph→BB elaborator would emit block
   parameters too. Nothing built here is throwaway except possibly mem2reg
   itself, which graph-time promotion would replace (hir_design.org §8.3).
   **Owner sign-off #2.**

### A.3 Exact changes to the data model

All changes are in `src/ir/types.rs`. `src/types.rs` gains only the
evaluation semantics (§C.4), since that is cross-stage: sema shares it.

```rust
pub struct BlockParam { pub reg: RegId, pub ty: Type }          // new
pub struct BlockCall  { pub block: BlockId, pub args: Vec<Value> } // new: one CFG edge

pub enum Terminator {
    Ret(Option<Value>),
    Br(BlockCall),                                   // was Br(BlockId)
    CondBr { cond: Value, then_bb: BlockCall, else_bb: BlockCall },
    // switch lane adds: Switch { val, ty, cases: Vec<(i64, i64, BlockCall)>, default: BlockCall }
}
impl Terminator {
    pub fn edges(&self) -> impl Iterator<Item = &BlockCall>;         // the ONE successor enumeration
    pub fn edges_mut(&mut self) -> impl Iterator<Item = &mut BlockCall>;
    pub fn uses(&self) -> ...; pub fn uses_mut(&mut self) -> ...;   // includes edge args
}

pub struct Block { pub id: BlockId, pub params: Vec<BlockParam>, pub insts: Vec<Inst>, pub term: Terminator }

pub struct Slot { pub ty: Type, pub volatile: bool }                // was bare Type
pub struct Function { pub id, pub slots: Vec<Slot>, pub blocks, pub span }

impl InstKind {
    pub fn uses(&self) -> ...; pub fn uses_mut(&mut self) -> ...;   // moved from verify.rs:839 inst_uses
    pub fn dst_type(&self, decls) -> Option<Type>;                  // moved from select.rs:1703
    pub fn effect(&self) -> Effect;                                 // mirrors hir/types.rs:99-121
}
```

* **Block parameters, not phis** (spec preference, middle_end_design.org:253
  and :470). An edge is a value (`BlockCall`). That makes "parameter counts
  match on every incoming edge" (MIR-STR-2) a local check, and makes edge
  splitting a matter of moving one `BlockCall`. **Owner sign-off #3.**
* **`BlockParam.ty` is the slot type.** Integer parameters carry the same
  contract as any integer register: a 64-bit register. The canonical
  re-extension is explicit at the use (§B.4). Edge-argument checking is
  class-based (int/ptr versus exact float type), mirroring
  `check_store_value` (`src/ir/verify.rs:617-640`), because an edge is
  semantically a store into the parameter.
* **No `Value::Undef`.** Uninitialized promoted reads become `Const(0)` or
  `FConst(0.0)` (§B.5). This keeps the operand enum closed and deterministic
  (XC-3). **Owner sign-off #4.**
* **No `next_reg` field.** A fresh-register counter is computed once per pass
  as `max RegId + 1` (`analysis::reg_bound`). A stored counter could go stale,
  and the backend already derives it the same way (`src/backend/select.rs:99-108`).
* `InstKind::uses/dst_type/effect` move into `types.rs`, so there is one
  owner each. Today there are three ad-hoc copies: `verify.rs:839`
  (`inst_uses`), `verify.rs:866` (`inst_slot`) and `select.rs:1703`
  (`dst_type`), and passes would add a fourth. D-11 permits the verifier to
  use "authoritative operation metadata"; it is still independent from the
  producers it checks.

**What stays:** `Inst`/`InstKind` operations, `Value`, `CastKind` and the
canonical-int contract, `Callee`/`Signature` (language-level calls), the slot
table as MIR-STR-4 memory, the printer (extended with
`bb3(%10: i32, %11: ptr):` and `br bb3(%4, 0)`), and the HIR→BB elaborator.
The elaborator only needs `BlockCall { args: vec![] }` wrappers.

### A.4 New verifier invariants (`src/ir/verify.rs`)

1. Block parameters define registers at block entry. In `def_site` they
   count as "before instruction 0", so they dominate the block's own
   instructions and terminator (extend `DefSite`, `verify.rs:46-50`).
2. Every edge's `args.len()` equals its target's `params.len()`. Each argument
   is available at the *source* block's terminator, as `term_uses` already is
   (`verify.rs:332-334`). Each argument's class matches the parameter type.
3. `bb0` has no parameters. This is implied today because `bb0` has no
   predecessors (`verify.rs:312`), but it is stated explicitly for the day
   function parameters become entry parameters (§B.6).
4. A parameter's register is never also an instruction's `dst`. Parameter
   types are scalar: not `Void` and not `Agg`.
5. A `volatile` slot is never the target of a removed or created access. This
   cannot be verified statically. It is an audit rule (MIR-TY-3), stated in
   the pass module's header and covered by tests.
6. Existing rule kept: every use is dominated by its definition. The
   unreachable-component rule (`verify.rs:829`) already covers parameters.

`verify_fn` becomes `pub(crate)`, so the pass manager can verify one function
after each pass (§D.1).

### A.5 What the backend assumes, and what block parameters break

The backend is `src/backend/select.rs`; `abi.rs` and `machine.rs` only see
`BlockId` → `LabelId` (`src/backend/abi.rs:13`, `:336-337`).

| Assumption | Where | Broken by | Fix (batch) |
|---|---|---|---|
| Spill frame = `max(inst dst) + 1` eight-byte slots | `select.rs:99-108` | parameter registers are not instruction `dst`s, so out-of-bounds spill slots result (`debug_assert`, `select.rs:266`) | count parameters (B1) |
| An f80 register's wide spill slot is chosen from its defining instruction's `dst_type` | `select.rs:1703-1714`, `wide_spills` | parameter types | read `BlockParam.ty` (B1); f80 is not promoted anyway (§B.2) |
| `Br`/`CondBr` emit only `jmp`/`jcc` | `select.rs:1633-1638` | edge arguments need moves | parallel copy on each edge (B1) |
| Two scratch registers, values in memory | `select.rs:30-33`, `load_val` `:825` | parallel-copy semantics: `br hdr(%b, %a)` swaps through memory | two-phase copy through a staging area (B1) |
| Labels past `blocks.len()` for in-instruction branches | `select.rs:473`, `new_label` `:851` | — | reused for machine-level critical-edge stubs (B1) |
| Prologue stores ABI argument registers into parameter slots `SlotId(0..N)` | `select.rs:513-560` | a promoted parameter slot would never be read | mem2reg keeps one entry `load $i` per promoted parameter (§B.6) |
| Every slot gets frame storage | `FrameLayout` locals | promoted slots waste space | mem2reg compacts the slot table (B3) |
| Register ids are dense from HIR temps | frame sized by max id | passes delete registers | `renumber_regs` at the end of the pipeline (B3) |

Values that cross blocks *without* parameters already work under
spill-everything. Each register has a slot for the whole function. So
**mem2reg can land and be differential-tested before the register
allocator**, provided B1 teaches spill-everything to handle edge arguments.
That decoupling is the main scheduling lever (§E).

### A.6 ABI lowering location

Moving ABI lowering into HIR (ABI-HIR) is **not** a prerequisite. It should
**not** be done:
* Calls are language-level by design (`src/ir/types.rs:175-185`,
  hir_design.org §9). `abi.rs` classifies each signature into a
  `TransportPlan` at selection time (`select.rs:427-456`).
* mem2reg never touches calls. SCCP and DCE treat every `Call` as opaque.
* The regalloc lane needs physical-register constraints at call sites. That
  is a machine-level lowering *after* SSA destruction, inside the backend,
  consuming the same `TransportPlan`. It is not HIR-level.

---

## B. mem2reg

### B.1 Is escape information available?

It is computable exactly from the IR, so there is no need to carry
`addr_taken` downstream. A slot escapes **iff** some instruction is
`SlotAddr { slot }`, since that is the only way to take an address
(`src/ir/types.rs:136-141`). `LoadPtr`/`StorePtr`/`Copy`/`Call` see only
addresses produced by it. One scan per function suffices. Carrying HIR's
flag would add a consistency obligation that the HIR verifier does not yet
check (hir_design.org §10 "Current gap").

`volatile` is **not** computable. Sema erases qualifiers at the checked
boundary (THE_PLAN ME-3 status; `src/hir/build.rs:245-249`). It must be
carried, which is batch B0.

### B.2 Promotability rule (per slot)

Promote slot `s` iff **all** of the following hold:

| Condition | Why / evidence |
|---|---|
| `s.ty` is scalar `I8..I64`, `Ptr`, `F32` or `F64` | `Agg` is only reached by address (`verify.rs:402-404`); no SROA in scope |
| `s.ty != F80` | x87 values live in 16-byte wide spills (`select.rs` `wide_spills`). The regalloc lane will not keep f80 in registers, so promotion buys nothing and adds wide parameter copies. **Owner sign-off #7** (cheap to lift later) |
| No `SlotAddr { slot: s }` in any reachable block | escape (§B.1). Unreachable blocks are removed first, so dead `&x` does not pessimize |
| `!s.volatile` | 5.1.2.3p6, MIR-STR-4; needs B0 |
| The function makes no direct call to a `returns_twice` callee | MIR-CALL-2, §B.3 |

What is automatically fine:
* **Mixed widths and types.** Impossible for these slots, because the
  verifier forces access type equal to slot type (`verify.rs:408`, `:423`).
  Punning requires a union (an `Agg`) or a pointer cast (an escape).
* **Bit-field RMW.** hir-gen expands it into `LoadPtr`/`StorePtr` on the
  record's address (`src/hir/build.rs:497-557`). Records are `Agg` and
  address-taken, so it never touches a promotable slot.
* **f32.** It is real binary32 now (memory: compiler-design-decisions; THE_PLAN
  §2.4 "Superseded"). A promoted f32 is an f32 xmm value: `Load f32` /
  `Store f32` move bits with no conversion, so promotion is the identity.
* **Join slots** of `?:`, `&&`, `||` and statement expressions are ordinary
  scalar locals (hir_design.org §6.1). They are the biggest win.

**Measured on `lvm.c`:** 813 slots in total, 808 scalar, **781 promotable**.
In `luaV_execute`: 570 slots, 552 promotable, 1,874 promotable loads and
894 promotable stores, out of 11,837 instructions (23%). Its frame is
81,504 bytes. 9,675 registers × 8 = 77,400 bytes of that is spill slots, not
locals. **mem2reg by itself will not fix the frame.** Removing the loads and
renumbering saves about 15 KB. The real reduction belongs to the regalloc lane.

### B.3 setjmp / returns_twice

* **Today:** `returns_twice` is a TBD attribute (`src/sema.rs:7479-7509`,
  `gnu_attr_is_tbd`). glibc's `<setjmp.h>` declares `_setjmp`/`__sigsetjmp`
  *without* the attribute. gcc recognises them by name (`special_function_p`).
* **B0 adds `FuncDecl.returns_twice: bool`** (`src/types.rs:953`). Sema sets
  it when the attribute is present, which also implements the attribute and
  removes it from the TBD list. It also sets it when the name, with leading
  underscores stripped, is one of `setjmp`, `sigsetjmp`, `savectx`, `vfork`
  or `getcontext`, as gcc does.
* **Policy (sign-off #6):** a function containing a direct `Call` to a
  `returns_twice` callee is **skipped by the whole optimization pipeline**,
  and later by the register allocator. That function stays at `-O0`. A
  precise treatment (an abnormal edge from every call to the setjmp
  continuation) is real work. The payoff is tiny: in Lua only
  `luaD_rawrunprotected` (`ldo.c`, `LUAI_TRY`) calls setjmp. Rationale for
  the regalloc lane: a value that is live across the setjmp but spilled to a
  stack slot that is reused after its apparent death would be read back wrong
  after `longjmp`. `longjmp` restores callee-saved registers, not frame
  slots.
* An indirect call to setjmp through a pointer is undetectable. gcc has the
  same limit. Documented, not handled.

### B.4 The canonical-int invariant across promotion

`Load` re-extends from memory: `sext`/`zext` at `ty` (`src/ir/types.rs:121-129`).
`Store` writes the low bytes (`:130-135`). So the exact meaning of a promoted
load is `load_{w,s}(s) == ext_{w,s}(v)`, where `v` is the reaching stored
register value. It is the identity for 8-byte and float slots.

mem2reg does the following:
* If the reaching value `v` is a direct value (not a parameter) and is
  **known canonical** for `(w, s)`, substitute `v`. Known canonical means: a
  `Convert` of the same or a narrower kind, a `Load`/`LoadPtr` with the same
  extension, a constant `c` with `ext(c) == c`, or an `ICmp`/`FCmp` (0/1).
* Otherwise, rewrite the load **in place** into `%d = sext32 %v`, keeping the
  `dst`. That is exact by construction. The `simplify` pass later removes the
  conversion if a known-extension analysis over block parameters proves it
  redundant (§C.2).

Almost every store is already canonical, because hir-gen wraps each narrow
arithmetic result (`emit_int_bin`, `src/hir/build.rs:794-817`: `IBin` then
`apply_conv`), so the slow path is rare.

**Crucial:** an `IBin` at `I32` is *not* canonical. The backend computes every
`IBin`/`ICmp` with 64-bit instructions on canonical operands
(`src/backend/select.rs:1170-1237`: `Alu`/`Cqo`/`Idiv` on `rax` whatever the
`ty`). The following `Convert` restores canonical form. This is D-9's open
contract (CODE_DEBT.org D-9). §C.4 writes it down as the IR semantics.

### B.5 Uninitialized reads

If no store reaches a load along some path, the value on that path is
`Const(0)` (int/ptr) or `FConst(0.0)` (f32/f64). This is deterministic, needs
no new `Value`, and is only observable in programs with UB (6.3.2.1p2: the
object never had its address taken). The corpus is UB-screened, so it cannot
contain such a read. **Sign-off #4.**

### B.6 Parameters

The parameter slots stay materialised because the prologue writes them
(`select.rs:513-560`). For each promoted parameter slot, mem2reg inserts one
`%p = load [s|z]ext <ty> $i` at the top of `bb0`. Extension comes from
`AbiParam::sign()` (`src/types.rs:917`). That load is the slot's initial
value. Every other access is promoted. The verifier is unchanged. Turning
`(prologue store; entry load)` into a direct argument-register move is the
regalloc lane's coalescing job (contract item R4, §E.3). Making `bb0`'s
parameters the function parameters (A.4 rule 3) is the long-term alternative.
**Sign-off #12.**

### B.7 Algorithm

Input: a verified function with the `returns_twice` check passed. Steps:

1. **cfg-clean** (shared with §C): delete blocks unreachable from `bb0`,
   then renumber densely. This is required because the dominator tree covers
   reachable blocks only, and elaboration creates dead blocks
   (`src/ir/lower.rs:282-292`).
2. **Candidates**: scan for `SlotAddr`, then apply the §B.2 filter.
3. **Liveness per candidate slot** (pruned SSA): find blocks with an
   upward-exposed load (a load before any store in the block). Walk backwards
   over predecessors, stopping at blocks that store the slot. This is
   O(blocks + edges) per slot. Lua's 552 slots × 976 blocks is negligible.
4. **Parameter placement**: the iterated dominance frontier of the slot's
   store blocks, plus `bb0` when it is a parameter slot. Use a Cytron
   worklist, intersected with the live-in set. Dominance frontiers come from
   the Cooper-Harvey-Kennedy runner walk over `idom`, computed once per
   function. That walk is linear in practice. Its worst case is quadratic on
   ladder CFGs, which the switch lane's real `Switch` terminator makes even
   less likely. If a stress test shows a blow-up, swap to Sreedhar-Gao
   per-slot IDF. Placement creates a `BlockParam { reg: fresh, ty: slot.ty }`
   per (block, slot) and records it.
5. **Rename**: a preorder walk of the dominator tree with an explicit stack,
   so a 100k-deep dispatch chain cannot overflow it (`verify.rs:146-150`
   shows the same concern). Keep a per-slot stack of current values. A
   `Store` pushes its value and is deleted. A `Load` is substituted or
   rewritten per §B.4. At each terminator, append the current value of every
   placed slot to the matching edge's args. On an edge to a block that has
   parameters for the slot, an empty stack contributes the §B.5 zero.
   Substitutions go into a `RegId → Value` map, applied to the operands of
   every later instruction and terminator. All uses are dominated, so
   preorder visits them after the definition. Resolve chains with
   find-with-path-compression.
6. **Compact the slot table**: drop promoted non-parameter slots and renumber
   `SlotId`s, keeping parameter slots `0..N` (`verify.rs:272-280`).

Irreducible CFGs need nothing special. Dominance frontiers and IDF are
defined on any CFG (MIR-STR-3), and the dominator computation is already
irreducible-safe (`verify.rs:1161-1200` tests).

Estimated size: ~350 lines plus ~200 lines of tests.

### B.8 Out-of-SSA ownership (interface to the regalloc lane)

The edges carry parallel-copy semantics: all args are read, then all
parameters are written. The work divides as follows:

* **SSA lane provides** (in `src/ir/analysis.rs`):
  * `split_critical_edges(&mut Function)`: an edge from a block with ≥2
    successors to a block with ≥2 predecessors *and* non-empty args gets a
    forwarding block.
  * preds/succs, RPO, the dominator tree, loop-depth estimates from back
    edges (useful for spill weights), and register type lookup
    (`dst_type` + `BlockParam.ty`).
  * The guarantee that IR handed to the backend verifies, has dense
    `RegId`s, and has no dead parameters.
* **Regalloc lane owns**: liveness over SSA (live-in includes block
  parameters; uses at edge args are live-out of the predecessor),
  allocation, **parallel-copy sequentialization** (cycle breaking with a
  scratch register or a swap), and coalescing parameters with args.
* **The spill-everything backend (B1)** uses its own trivial scheme. It
  copies args to a staging area, then into parameter spill slots. It splits
  critical edges at the machine level with local labels
  (`jcc stub; …; stub: copies; jmp`), so the IR is never mutated in the
  backend. This keeps `--passes=mem2reg` with spill-everything available as
  a bisection configuration after regalloc lands.

---

## C. Cleanup passes (item 5)

### C.1 Set and order

```
cfg-clean      remove unreachable blocks, renumber                   (also step 1 of mem2reg)
mem2reg        §B
sccp           sparse conditional constant propagation (Wegman–Zadeck)
simplify       algebraic identities, known-extension Convert elision,
               trivial-parameter removal (= copy propagation), RAUW worklist
dce            mark–sweep from roots; dead block parameters + their edge args
cfg-simplify   condbr same-target→br, forwarding-block bypass, straight-line merge,
               unreachable removal, renumber
simplify, dce  one more cheap round (cfg-simplify exposes new trivial params)
renumber       dense RegIds and SlotIds (frame size under spill-everything)
```

The pipeline is fixed and runs one function at a time. Fixpoint iteration
happens only inside passes (worklists), never at pipeline level. That keeps
compile time predictable and determinism trivial (XC-3: iterate indices, never
a `HashMap` keyed on anything address-like; `RegId`-keyed maps are fine, but
iteration order must come from block/instruction order).

What each pass does, and what it deliberately leaves alone:

* **sccp**: the lattice is ⊤ / `Const(i64|f64-bits)` / ⊥ over registers
  *and* block parameters (meet over executable incoming edges). It tracks
  executable edges. `CondBr` on a constant marks one edge, and later the
  switch lane's `Switch` on a constant marks one case. Rewrite: constant
  registers become `Value::Const`/`FConst`, constant `CondBr` becomes `Br`
  (dropping the dead edge's args), and blocks that never execute are left to
  `cfg-simplify`. Evaluation goes **only** through §C.4. This subsumes
  constant folding, constant propagation and unreachable-branch elimination.
  Evidence of payoff: the `lvm.c` IR is full of unfolded macro constants,
  e.g. `%3 = shl i32 0, 4; %4 = sext32 %3; %5 = or i32 3, %4` (`makevariant`)
  in `luaV_tonumber_`. hir-gen folds only a few ops (`ibin64`,
  `src/hir/build.rs:439-465`).
* **simplify**: a per-instruction rewrite to a value (RAUW) or a cheaper
  instruction:
  * Identities: `x+0`, `x-0`, `x*1`, `x|0`, `x^0`, `x&-1`, `x<<0`, `x>>0`,
    `x*0 → 0`, `x&0 → 0`, `x-x → 0`, `x^x → 0`. `icmp eq/ne` of `x` with
    itself only for integers, never `fcmp`, because of NaN.
  * Extension elision: `ext_k(v)` is removed when `known_ext(v) ⊑ k`.
    `known_ext` is computed optimistically over parameters (meet of the args'
    facts, iterated). It is seeded from `Convert`, typed loads, constants,
    `ICmp`/`FCmp`, and `and x, mask` with a small mask. `IBin` at narrow `ty`
    is **never** a seed (§B.4).
  * Trivial parameters: a parameter whose incoming args are all one value `v`
    (or itself) is replaced by `v`, and the parameter is deleted from the
    block and all edges. That is the copy propagation for this IR, which has
    no move instruction.
* **dce**: the roots are every instruction with effect ≠ `Pure`, plus
  terminators. The exceptions are `Load` of a non-volatile slot, which may be
  deleted, and integer division/remainder, which is a root unless the divisor
  is a constant other than 0 and other than −1 (signed). Rule: **never delete
  a trap**. Mark backwards through operands and through edge args into
  parameters. Delete unmarked instructions, unmarked parameters and their
  args. `LoadPtr`/`StorePtr`/`Copy`/`Call`/`VaArg`/`VaStart`/`Trap` are
  always roots in v1 (§C.5 volatile).
* **cfg-simplify**:
  * `CondBr` with identical `BlockCall`s on both sides becomes `Br`.
  * A block with no instructions and a `Br` whose args are its own
    parameters, or values that dominate, is bypassed: predecessors are
    retargeted, with argument substitution.
  * A block with exactly one predecessor that ends in an unconditional `Br`
    is merged into that predecessor; its parameters become RAUW of the args.
  * Unreachable blocks are removed and the result renumbered.
  * It never touches `bb0`'s identity (`verify.rs:312`). Rules for future
    `block_address` blocks (MIR-CALL-5) are reserved: no merge, no bypass.

**Not in the set, deliberately:** GVN/CSE, LICM, DSE, inlining, jump
threading beyond empty blocks, any loop pass, SROA. A dominator-scoped CSE of
pure instructions is the cheapest high-value follow-up, about 120 lines,
because Lua's IR recomputes `addr $2; add 8` and the like. It is outside the
agreed five, so it is the owner's call (§F).

### C.2 Module layout (deep modules, no sliver files)

| Module | Owns | Est. size |
|---|---|---|
| `src/ir/types.rs` (existing) | data model (§A.3) + `uses`/`uses_mut`/`dst_type`/`effect`/`edges` | +150 |
| `src/ir/analysis.rs` (new) | preds/succs/RPO, Lengauer–Tarjan + `DomTree` (**moved** from `verify.rs:102-250`), dominance frontiers, def/use index, RAUW substitution map, `reg_bound`, CFG edits (remove unreachable, renumber blocks/regs/slots, retarget edges, split critical edges), loop-depth estimate. Used by the verifier, the passes, and the regalloc lane | ~550 (≈150 moved) |
| `src/ir/opt.rs` (new) | `PassConfig`, `optimize(&mut Program, &PassConfig)`, mem2reg, sccp, simplify, dce, cfg-simplify, per-pass verify hook | ~1,500 at the end of the lane |
| `src/types.rs` (existing) | operation evaluation semantics `IBinOp::eval`, `IPred::eval`, `FBinOp::eval`, `FPred::eval`, float `CastKind` eval, next to `CastKind::apply` (`src/types.rs:797-811`) | +150 |

`opt.rs` is one module on purpose. The passes share private helpers
(constant lattice, `known_ext`, the worklist) and are not independently
reusable. If it passes about 2,500 lines, splitting mem2reg out as
`src/ir/ssa.rs` ("entering SSA") is the natural seam. **Sign-off #9.**

Pass manager shape: there is no trait. It is plain functions over
`&mut Function` plus program-level context (`&IdTable<FuncId, FuncDecl>` for
signatures and `returns_twice`):

```rust
pub struct PassConfig { pub passes: Vec<Pass>, pub verify_each: bool }
#[derive(Clone, Copy)] pub enum Pass { CfgClean, Mem2Reg, Sccp, Simplify, Dce, CfgSimplify, Renumber }
pub fn optimize(prog: &mut Program, cfg: &PassConfig) -> Result<(), String>  // Err = internal error (bad IR after pass X)
```

### C.3 Shared utilities

* **Def/use index**: `RegId → (DefSite, Vec<UseSite>)`, built per pass and
  not kept incrementally. Passes either finish with a substitution map
  applied in one sweep, or rebuild. A persistent use list is overkill at this
  scale.
* **Dominator tree**: the single implementation, moved from `verify.rs`. The
  verifier keeps using it; D-11 says the verifier must not just re-run the
  producer, and the dominator tree is an analysis, not the producer. The risk
  that one LT bug corrupts both a pass and its check is covered by a
  **property test**: LT versus naive iterative dataflow dominators on random
  CFGs, including irreducible ones and unreachable components.
* **CFG edit API**: all mutations of `Terminator` go through
  `edges_mut()`, so the switch lane's new variant is covered automatically.
* **Constant folder**: §C.4.

### C.4 Semantics of folding: one owner, and the sema relationship

There **is** an existing evaluator in sema, `ConstVal`
(`src/sema.rs:383-476`). It must not be duplicated with different semantics,
but its context differs. It evaluates **C** operations at `IntTy` with C UB
detection (`exact_int` for signed overflow, shift-count checks, division by
zero; D-12 "context owns admissibility"). The IR folder evaluates **machine**
operations on canonical 64-bit values, with no UB concept. The rule:

* Put the machine semantics in `src/types.rs` beside `CastKind::apply`,
  which already serves both runtime lowering and constant evaluation
  (`src/types.rs:797-811`):
  * `IBinOp::eval(a, b) -> Option<i64>`: 64-bit two's-complement wrapping.
    Shift counts masked `& 63`, which matches `shl rax, cl` in
    `select.rs:1223-1233`. `None` (do not fold) for division or remainder by
    zero and for `SDiv`/`SRem` of `i64::MIN` by −1, because those trap at
    run time.
  * `IPred::eval(a, b) -> bool`.
  * `FBinOp::eval(ty, a, b) -> Option<f64>`: computed in `f32` when
    `ty == F32` and widened exactly. `None` if the result is NaN (see the C.5
    hazard).
  * `FPred::eval`.
  * Float `CastKind` eval: `None` for NaN or out-of-range `FToSI`/`FToUI`.
* Sema's `ConstVal::cmp` (`src/sema.rs:411-430`) is literally `IPred::eval`.
  Switch it over in the same batch, giving one owner. Sema's wrapping
  unsigned paths can call `IBinOp::eval` and then `ty.wrap()`. Its signed
  paths keep `exact_int`, because that is sema's C-level rule (*context*),
  not a different arithmetic.
* **The IR semantics contract, stated in the `IBinOp` doc comment**, partly
  paying D-9: "`IBin`/`ICmp` operate on the full 64-bit canonical register
  values; `ty` names the C operation's width for the backend's benefit. The
  result is defined in all 64 bits by `eval`, and hir-gen re-canonicalizes
  narrow results with an explicit `Convert`." The isel lane must preserve
  this exactly. A 32-bit encoding is legal only where all 64 result bits are
  identical, or the only consumer is the canonicalizing `Convert`. Shifts and
  divisions at `I32` therefore stay 64-bit unless the count/divisor is a
  constant in range. **This is an interface item for the manager (§E.3, R5).**

### C.5 C-specific hazards and the v1 policy (all: never exploit UB)

| Hazard | Policy |
|---|---|
| Signed overflow | Wrap (`UbFlags` stay all-false, `src/types.rs:760-769`). No nsw reasoning. Matches sema's gcc-compatible choice of wrapping signed `<<` in constant expressions (`src/sema.rs:451-454`) and keeps the HIR-UB-3 `-fwrapv` story trivial |
| Division traps | Never fold, never delete, unless the divisor is a constant ∉ {0, −1} |
| Shift count ≥ width | Fold with `& 63`, exactly what the backend executes. If the isel lane emits a 32-bit `shl` for `I32` (count `& 31`), C.4's contract is violated. That has to be resolved jointly (R5) |
| Floating point | `FpMode::Strict` is the only mode (`src/types.rs:750-758`). Folding in round-to-nearest is legal with `FENV_ACCESS` off. **Do not fold results that are NaN.** x86 SSE produces the *negative* default NaN (`0xFFF8…`) while Rust/LLVM constant evaluation of `0.0/0.0` yields the positive one, and glibc prints `-nan` vs `nan`, which is observable. No `x*0 → 0` (NaN, −0), no `x+0 → x` (−0 + 0 = +0), no `x-x → 0` for floats. `FNeg` folds exactly (sign flip). `FCmp` folds with ordered/unordered semantics per `FPred` |
| f80 | Not folded in v1. `F80` soft-float exists (`src/types.rs:428-547`), but x87 precision-control and denormal corner cases need their own tests. Deferred |
| `volatile` | Per-object flag blocks promotion and `Load` deletion of that slot (B0). Per-*access* flags on `LoadPtr`/`StorePtr`/`Copy` (MIR-TY-3) are **not** carried yet (`src/ir/lower.rs:356-358`). Until they are, **no pass may delete, merge, duplicate or reorder pointer memory operations**. The v1 set respects that because DCE treats them as roots |
| Pointer comparisons | Fold only `x == x` / `x != x` on the same register. Never fold comparisons between different `SlotAddr`/`GlobalAddr`/`FuncAddr` values, or against 0. A weak symbol's address may be null (`FuncDecl.weak`, `src/types.rs:960-962`), and provenance reasoning is out of scope |
| `Trap` mid-block | It is a root. Code after it in the same block is harmless. Do not promote it to a terminator in this lane (an `Unreachable` terminator is a separate decision) |
| Calls | Opaque: no purity attributes exist. Never deleted or moved |
| Aggregate call results | A `Call`'s `dst` for an aggregate return is keyed by `RegId` to a frame buffer (`select.rs:457-469`, `ret_bufs`). Renumbering must happen *before* selection and needs no special case, since it is just a register. DCE never deletes calls |
| Infinite loops | Empty loops are not deleted. C11 6.8.5p6 permits it, but it breaks `-O0 ≡ -O1` |

The payoff of the "exact" policy is that a chellsey `-O0` binary and a
chellsey `-O1` binary must behave identically **for every input program**, UB
or not. Fuzz output can then be self-differenced without the UB screen
(§D.3). **Sign-off #5.**

---

## D. Verification and testing

### D.1 Verifier after every pass

* `optimize` calls `verify_fn` after each pass when `cfg.verify_each` is set.
  It defaults to `cfg!(debug_assertions)`, giving MIR-STR-2's "debug builds".
  `run_tests.py` builds **debug** (`run_tests.py:362`,
  `cargo build --quiet`), so the whole corpus runs with per-pass
  verification for free. A private flag `--verify-each` forces it in
  release.
* The error names the pass: `internal compiler error: invalid IR after
  sccp in @luaV_execute: …`.
* The existing whole-program `ir::verify` after elaboration
  (`src/main.rs:761`) stays. One more whole-program verify runs after
  `optimize`, in every build.

### D.2 Flags (`src/main.rs`)

* `-O0` (and the default) runs today's pipeline **byte-for-byte**. Done-when
  for every batch: `-O0` objects are identical to the pre-change tree on the
  whole corpus. Compare `.o` hashes; the debt campaign did the same
  (CODE_DEBT.org "Campaign": "identical objects for every test").
* `-O1`/`-O2`/`-O3`/`-Os`/`-Og` are accepted and ignored today
  (`src/main.rs:222-229`). The proposal is to map all of them to the one
  pipeline, **but only in the last batch**, after the corpus passes with it
  forced on. Until then the pipeline is reachable only through
  `--passes=<list>`, a private and comma-separated option, e.g.
  `--passes=mem2reg,sccp` or `--passes=default`. Reason: Lua's and zlib's
  makefiles pass `-O2`, so honoring it early would silently switch real
  builds to an unproven optimizer. **Sign-off #8.**
* `--dump=opt` prints the IR after `optimize`, next to the existing
  `--dump=ir` before it (`DumpStage`, `src/main.rs:54-55`).
* The regalloc lane's switch (spill-everything vs. allocator) is theirs.
  Recommend it stays independently selectable, so mem2reg and regalloc
  miscompiles can be bisected separately.

### D.3 Use of the differential corpus

* `run.py` gains `CHELLSEY_FLAGS` (env), appended to our compile at
  `run.py:535-537`. `run_tests.py` gains `--cflags=…`, which sets it. CI and
  each batch's done-when then run the full suite twice: default, and with
  `--cflags=--passes=default` (later `-O1`). The 515 files, with their 23
  split-file diagnostic suites, are unaffected by passes except for
  execution files.
* `run_tests.py --matrix --cflags=…` repeats the six-mode gcc/clang matrix
  under the optimizer. The batch gate is `--fail-on-alone` (no new
  category-(b) cells).
* **Self-differential mode** (new, cheap): `run.py --self-diff` compiles
  with chellsey at `-O0` and at `--passes=default` and compares the two
  executions. It needs no reference compiler and no UB screen, thanks to
  §C.5. Feed it the existing `fuzz/` generator output (`fuzz/fuzz.py`,
  `fuzz/gen`) as a nightly job.
* **Real programs** (cJSON, zlib, bzip2, Lua 5.4.7): build each at
  `--passes=default`, run its own test, and record `luaV_execute`'s frame
  size and Lua benchmark time per batch. The harness lives in `.probe/`
  (untracked), as these builds are today. The safety rule applies:
  `( ulimit -v 4194304; timeout 60 ./prog )`.

### D.4 IR-level unit tests

There is no textual IR parser (D-11 deferred it: "no consumer yet"). Pass
tests are now a consumer. Two options:
* (a) **Recommended for this lane:** a `#[cfg(test)]` IR builder in
  `analysis.rs` tests (e.g. `fb.block(&[I32]).load(..).br(b2, &[v])`).
  Assertions are golden `Display` strings, using the printer that already
  exists (`src/ir/types.rs:256-469`). Cost is about 120 lines, with no
  parser to maintain.
* (b) The XC-2 textual parser (about 400 lines), which would give
  FileCheck-style tests from text. It is worth doing once the regalloc lane
  wants it too. **Owner call (sign-off #10).**

Required unit tests:
* Verifier positive/negative:
  * arg-count mismatch;
  * class mismatch;
  * parameters on `bb0`;
  * a parameter's register redefined by an instruction;
  * a use of a parameter not dominated;
  * an edge argument not available at the source terminator.
* mem2reg golden outputs:
  * straight line; diamond; loop with a carried value; a swap
    `(a,b) = (b,a)` in a loop;
  * irreducible two-entry loop via goto; a load with no store on one path
    (zero arg);
  * a narrow slot with a non-canonical stored value (gets a `Convert`); a
    parameter slot (entry load);
  * escaped, volatile and returns_twice slots (all untouched);
  * a 100k-case switch chain (time bound).
* SCCP:
  * constant `CondBr` folding and edge pruning; a parameter meeting a
    constant over only executable edges;
  * division by zero not folded; `0.0/0.0` not folded; `shl` by 65 folds
    with `& 63`.
* `eval` versus the backend: the IR-execution harness. Build IR in Rust,
  run select→encode→ELF, link with `cc` as `tests/abi.rs` does, run under
  `ulimit -v`, and check that every op on edge operands
  (0, ±1, `i32::MIN`, `u32::MAX`, `i64::MIN`, counts 31/32/63/64) matches
  `IBinOp::eval`. This pins C.4's contract to what the machine does, and
  re-runs when the isel lane changes encodings.
* Dominators: the LT versus naive-dataflow property test.

### D.5 New targeted C tests (`c_test_files/opt/`, UB-free per repo rule)

Each must pass gcc `-O2` + UBSan/ASan and gcc's aliasing/bounds warnings
(memory: test-files-no-ub).

| File | Exercises |
|---|---|
| `loop_carried_swap.c` | `t=a;a=b;b=t` and 3-rotations in loops (parallel-copy cycles on back edges) |
| `irreducible_goto.c` | goto into the middle of a loop; two-entry cycles; locals live around them |
| `switch_fallthrough_locals.c` | Duff's device, fallthrough accumulators, `case` ranges, `default` in the middle |
| `assigned_all_paths.c` | locals assigned on every if/else/switch path, then read after the join |
| `narrow_locals.c` | `char`/`signed char`/`unsigned char`/`short`/`_Bool` locals in loops; wraparound on store (`unsigned char c = 300`), sign at re-read, values crossing joins (the canonical-int contract through parameters) |
| `float_locals.c` | f32 vs f64 accumulators across loops; `-0.0` through joins; NaN computed at run time and printed (sign of NaN); `long double` locals (not promoted, still correct) |
| `params_modified.c` | narrow and wide parameters reassigned in the body, 7+ parameters (stack-passed slots) |
| `addr_taken_mixed.c` | some locals escape via `&` to a call, others not, in the same loop |
| `volatile_local.c` | volatile locals in loops (behaviour only; promotion blocked) |
| `setjmp_locals.c` | `setjmp`/`longjmp` with volatile modified locals and non-modified non-volatile locals (7.13.2.1p3), `sigsetjmp` |
| `const_fold_edges.c` | run-time-unknowable constant expressions that SCCP folds: unsigned wrap, `(signed char)200`, `-1 < 0u`, `%` of negatives, shifts by 31/63 on 64-bit types, comparisons after conversions |
| `dead_effects.c` | unused call results with side effects; reads through `volatile` pointers whose values are discarded; unused divisions by run-time values known non-zero |
| `many_locals.c` | hundreds of locals, deep nesting, long `?:`/`&&` chains (join slots) |
| `stmt_expr_locals.c` | GNU statement expressions yielding values across branches |

The corpus already has `qualifiers/volatile_object.c` and `volatile_ptr.c`.
Re-check them under the optimizer, but they do not cover the cases above.

---

## E. Staging (commit-sized batches)

Each batch: <~500 net lines including tests, tree green after it (cargo tests,
`run_tests.py` default and, from B3 on, with `--cflags=--passes=default`),
`-O0` objects identical to the previous tree, and review gate before the next
(memory: commit-sized-batches).

### B0: carry `volatile` objects and `returns_twice` (frontend facts)

* **Goal:** the two facts promotion legality needs.
* **Files:**
  * `src/sema.rs`: record top-level `volatile` on each local object before
    erasure, and set `returns_twice` from the attribute or a setjmp-family
    name. Remove the attribute from `gnu_attr_is_tbd` (`:7509`).
  * `src/checked.rs`: an object-info field.
  * `src/types.rs`: `FuncDecl.returns_twice`.
  * `src/hir/build.rs`: `new_local(ty, volatile)`.
  * `src/ir/types.rs`: `slots: Vec<Slot>`.
  * `src/ir/lower.rs`, `src/ir/verify.rs`, `src/backend/select.rs`:
    `slots[i].ty`.
  * HIR/IR printers: `$3: volatile i32`.
* **Size:** ~250.
* **Done when:** `--dump=hir`/`ir` show volatile slots and
  `returns_twice` decls; `__attribute__((returns_twice))` is accepted;
  `-O0` objects are identical; new tests `volatile_local.c` and
  `setjmp_locals.c` pass at `-O0`.
* **Lanes:** none.

### B1: block parameters in the IR, verifier, and spill-everything backend

* **Goal:** the §A.3 data model plus the §A.4 invariants plus §A.5 backend
  support. Nothing produces parameters yet.
* **Files:**
  * `src/ir/types.rs`: `BlockParam`, `BlockCall`, `Terminator::edges*`,
    `InstKind::uses*`/`dst_type`/`effect`, printer.
  * `src/ir/lower.rs`: `BlockCall` wrappers.
  * `src/ir/verify.rs`: new rules; use the moved `uses`/`edges`.
  * `src/backend/select.rs`: parameter registers in frame sizing and wide
    spills; edge copies via staging; machine-level critical-edge stubs.
  * Tests: verifier negatives, plus the IR-execution harness with
    hand-built parameter IR (a loop swap through parameters), linked and
    run.
* **Size:** ~450.
* **Done when:** all of the above tests pass; `-O0` objects are identical.
* **Lanes:** **the switch lane should build its `Switch` terminator on
  `BlockCall` + `edges()`** (R1). If the switch lane lands first, B1 adapts
  it.

### B2: `src/ir/analysis.rs`

* **Goal:** the shared CFG/SSA infrastructure (§C.3).
* **Contents:**
  * moved Lengauer-Tarjan + `DomTree`;
  * preds, RPO, dominance frontiers;
  * def/use index, substitution map;
  * `reg_bound`;
  * remove-unreachable, renumber, `split_critical_edges`;
  * loop-depth estimate;
  * the `#[cfg(test)]` IR builder;
  * the LT property test.
* **Files:** the new module, plus `verify.rs` switching to it.
* **Size:** ~500 (≈150 moved).
* **Done when:** the verifier's behaviour is unchanged (all existing
  verifier tests pass); the property test passes on 10k random CFGs.
* **Lanes:** **the regalloc lane consumes** RPO, dominators, loop depth,
  `split_critical_edges` and register types (R2). Ideally it lands before
  their liveness work starts.

### B3: mem2reg, pipeline skeleton, driver hooks

* **Goal:** §B end to end, behind `--passes`.
* **Files:**
  * `src/ir/opt.rs`: `PassConfig`, `optimize`, `cfg-clean`, `mem2reg`,
    `renumber`.
  * `src/main.rs`: `--passes`, `--dump=opt`, `--verify-each`.
  * `run.py` / `run_tests.py`: `CHELLSEY_FLAGS` and `--cflags`.
  * mem2reg unit tests.
  * The §D.5 files `loop_carried_swap`, `irreducible_goto`,
    `assigned_all_paths`, `narrow_locals`, `params_modified`,
    `addr_taken_mixed`.
* **Size:** ~500.
* **Done when:**
  * the full corpus is green with `--cflags=--passes=mem2reg`, in the
    default mode and the matrix (`--fail-on-alone`);
  * cJSON, zlib, bzip2 and Lua build and pass their own tests with it;
  * the `luaV_execute` frame size is recorded (expect ~65 KB under
    spill-everything);
  * the 100k-case stress case stays within 2× of the current compile time.
* **Lanes:** none blocking. This makes SSA input available to the regalloc
  lane for testing.

### B4: operation evaluation semantics + SCCP

* **Goal:** §C.4 + sccp.
* **Files:**
  * `src/types.rs`: `eval` functions with doc-comment contract.
  * `src/sema.rs`: `ConstVal::cmp` → `IPred::eval`.
  * `src/ir/opt.rs`: sccp.
  * The `eval`-versus-backend execution test.
  * `const_fold_edges.c`, `float_locals.c`.
* **Size:** ~450.
* **Done when:** corpus green with `--passes=mem2reg,sccp`; sema
  diagnostics are identical (the `errors/` suite); the execution test
  agrees for every op/operand pair.
* **Lanes:** **R5 (isel lane): agree the 64-bit `IBin` contract before
  either lane relies on it.**

### B5: simplify + DCE

* **Goal:** the §C.1 rules, including known-extension elision and
  trivial-parameter removal.
* **Files:** `src/ir/opt.rs`; tests; `dead_effects.c`, `many_locals.c`,
  `stmt_expr_locals.c`.
* **Size:** ~450.
* **Done when:** corpus green with `--passes=mem2reg,sccp,simplify,dce`;
  the self-diff over the corpus plus one fuzz batch is clean; the IR
  instruction count of `lvm.c` is recorded.
* **Lanes:** none.

### B6: cfg-simplify + default pipeline + `-O` mapping

* **Goal:** §C.1 cfg-simplify, the final order, `--passes=default`, and
  (only after the owner says so) `-O1..3/s/g` → default pipeline.
* **Files:** `src/ir/opt.rs`, `src/main.rs`, tests,
  `switch_fallthrough_locals.c`.
* **Size:** ~350.
* **Done when:** corpus and matrix green at `-O1`; real programs pass at
  their own `-O2`; `-O0` objects are identical; a timing table for Lua
  (spill-everything + passes, and later + regalloc) is recorded in the
  batch note.
* **Lanes:** if the switch lane's `Switch` exists, cfg-simplify handles it
  (a switch with all targets identical → `Br`), and SCCP folds a constant
  scrutinee.

Total: about 2,450 lines over seven batches. B0 and B1 are independent and
can be reviewed in either order. B2 can proceed in parallel with B1.

### E.3 Interface items for the manager to reconcile across lanes

* **R1 (switch lane).**
  * Every successor is a `BlockCall` reached through
    `Terminator::edges()`/`edges_mut()`. No code outside `types.rs` may
    match terminator variants to find successors.
  * A jump-table edge with args gets split in out-of-SSA, like any other
    critical edge.
  * The switch lane also replaces the elaborator's compare chain
    (`src/ir/lower.rs:205-257`). mem2reg/SCCP only need the edge API.
* **R2 (regalloc lane).** The analysis services in B2. SSA destruction
  belongs to them (§B.8): critical-edge split via `analysis`, then
  parallel-copy sequentialization, coalescing, and liveness that includes
  parameters and edge args.
* **R3 (regalloc lane).** The IR handed to the backend after `optimize` has
  dense `RegId`s, no dead parameters, no unreachable blocks, and verifies.
  Parameters are never `Agg`/`Void`/`F80` (v1).
* **R4 (regalloc lane).** Promoted parameters appear as a `load $i` at the
  top of `bb0`, after the prologue's store. Coalescing this pair into a
  register move is theirs. Alternatively, agree to move to entry-block
  parameters later (A.4 rule 3).
* **R5 (isel lane).** The integer semantics contract in §C.4: 64-bit
  `IBin`/`ICmp` on canonical values, shift `& 63`, traps kept. Narrow
  encodings only where provably identical, or when feeding the
  canonicalizing `Convert`. This keeps `-O0 ≡ -O1` and keeps the folder
  honest.
* **R6 (regalloc lane).** Functions that call `returns_twice` are excluded
  from allocation, using the same predicate as `optimize` (`FuncDecl` flag,
  B0).

### E.4 Decisions needing the owner's sign-off

1. Evolve the BB IR in place into MIR; no separate MIR (§A.2).
2. Classical BB-level SSA passes as the near-term middle end, ahead of
   design.org's aegraph direction. The SSA BB form survives the graph;
   mem2reg might not (§A.2).
3. Block parameters (not phi nodes), with `BlockCall` edges (§A.3).
4. Uninitialized promoted reads become 0 / +0.0; no `undef` (§B.5).
5. The optimizer is semantics-exact: no UB exploitation, traps and NaN
   results never folded, `-O0 ≡ -O1` for all programs (§C.5).
6. Functions calling a `returns_twice` callee (attribute or setjmp-family
   name) skip optimization and regalloc entirely (§B.3).
7. `long double` (`F80`) locals are not promoted in v1 (§B.2).
8. Flag surface: private `--passes=`, `--dump=opt`, `--verify-each`;
   `-O1+` honored only in B6 (§D.2).
9. Module layout: `src/ir/analysis.rs` + `src/ir/opt.rs` (§C.2).
10. Test infrastructure: a test-only IR builder now, the textual IR parser
    (D-11/XC-2) later (§D.4).
11. Per-access volatile (MIR-TY-3) is deferred. Until it lands, no pass
    touches pointer memory operations (§C.5).
12. Parameter promotion via an entry `load` (interim) vs. entry-block
    parameters (§B.6).
13. A dominator-scoped CSE as a sixth pass, outside the agreed five (§C.1, §F).

---

## F. Risks, and what not to do yet

### Risks

* **Expectations about the frame.** mem2reg + cleanup removes about 25% of
  `luaV_execute`'s instructions, but the frame is dominated by one spill
  slot per register (77 KB of 81 KB). The stack-overflow symptom in memory
  ("Lua's luaV_execute overflows the default 8 MB stack on deep recursion")
  is fixed by the regalloc lane, not this one. Say so in the merged plan, so
  that B3's done-when is not read as "frame fixed".
* **Hidden dependence on memory-resident locals.** Code that worked only
  because every local lived in memory: an uninitialized-read UB, a setjmp
  without `volatile`, a local modified through an out-of-bounds pointer
  into a neighbouring slot. The UB screen excludes these from the corpus,
  but real programs may contain them. Mitigations: the self-diff, the
  returns_twice skip, and the zero-initialization of uninit reads.
* **`volatile` is erased today.** B0 is a hard prerequisite for B3.
  Shipping mem2reg first would promote `volatile` locals, a silent
  conformance bug that no differential test catches.
* **The canonical-int contract is not verified.** The verifier checks
  register classes, not extension state. mem2reg's §B.4 rule is exact
  without relying on the contract, but `simplify`'s extension elision does
  rely on `known_ext` seeds being right. Keep the seed list short, and
  cover it with the B4 execution test.
* **Cross-lane drift on IR integer semantics (R5).** This is the largest
  correctness risk in the whole effort. A single source of truth
  (`src/types.rs` `eval`) plus the execution test makes drift a test
  failure rather than a miscompile.
* **Verifier gaps (D-11):** the ignored unreachable-def gap
  (`verify.rs:829`) becomes moot because `cfg-clean` removes unreachable
  blocks before any pass.
* **Future `&&label`/computed goto (MIR-CALL-5).** `indirect_br` edges
  cannot carry args. Block-address targets must therefore have no
  parameters. mem2reg must then refuse to place a parameter at such a block
  (not promoting the slot), or route through a dispatch block. Reserve the
  rule now (cfg-simplify must not merge them), and implement it with
  labels-as-values.
* **Compile time on pathological CFGs** (100k-case switch, deep nesting):
  every algorithm here is iterative and near-linear, except that the
  dominance-frontier size can be quadratic on ladders. A stress test is in
  the done-when, and Sreedhar-Gao is the fallback.

### Deliberately NOT doing yet

* A separate MIR type, ABI-HIR, or moving the psABI out of `abi.rs`.
* SROA or promotion of aggregates and struct members; promotion of
  address-taken locals via escape analysis; f80 promotion.
* Any UB-exploiting optimization (nsw, `noreturn`-based pruning, infinite-loop
  deletion, null-check deletion); `-ffast-math` modes.
* GVN, LICM, DSE, inlining, loop passes, load/store forwarding through
  pointers. All of them need per-access volatile (MIR-TY-3) and alias facts
  first.
* An `Unreachable` terminator, `__builtin_constant_p` late folding
  (MIR-LATE-1), and branch weights.
* Precise setjmp handling (abnormal edges).
* The textual IR parser, unless the owner opts in (#10).
* The design.org aegraph middle end. This plan's SSA BB form is its lowering
  target, not a competitor.
