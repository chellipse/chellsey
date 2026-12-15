# S0 spike result: jump tables — `.rodata` table-relative vs in-text

Scratch only under `.probe/spike/`; no tracked files changed. gcc 15.2 + binutils 2.46 (nix shell).
Evidence files: `gcc/gcc_evidence2.txt`, `enc/enc_table.txt`, `link_matrix.txt`; reproduce link matrix with
`.probe/spike/run_spike.sh` (builds the standalone `object`-crate project **offline** — worked from the
existing registry cache, no `as` fallback needed).

## Decision: `.rodata`, 4-byte table-relative entries, PC32 relocs against the `.text` SECTION symbol

In-text tables are unnecessary — the `.rodata` path works in every link mode tested, including the two
the reviewer (B-7) flagged. Keep in-text only as fallback if a future object-writer change gets stuck.

## 1. What gcc emits (dense 16-case switch with side-effecting cases, `-O2`)

Source: `.probe/spike/gcc/jtg_{global,static,weak}.c` (cases call `ext()`, update a global — prevents
the value-table collapse seen in the first attempt, `jt_*.c`, kept in `gcc_evidence.txt`).

| mode | table location | entry | `.rela.rodata` (all 16 entries) | dispatch |
|---|---|---|---|---|
| `-fno-pie -fno-pic` (global) | `.rodata`, align 8, 128 B | 8-byte absolute | `R_X86_64_64 .text + <target_off>` | `cmp $0xf,%edi; ja; jmp *0x0(,%rdi,8)` + `R_X86_64_32S .rodata` |
| `-fPIC` (global) | `.rodata`, align 4, 64 B | 4-byte `target − table` | `R_X86_64_PC32 .text + <target_off + 4i>` | `lea .rodata(%rip),%rdx; movslq (%rdx,%rdi,4),%rax; add %rdx,%rax; jmp *%rax` |
| `-fPIC` (static fn) | identical | identical | identical (`.text + 60`, `+ 84`, …) | identical |
| `-fPIC` (`__attribute__((weak))`) | identical | identical | identical | identical |
| default (PIE) | identical to `-fPIC` | | | |

Key facts: (a) relocations are **never** against the function symbol — always the local `.text`
section symbol, in both PIC and non-PIC forms; (b) the `lea` is `R_X86_64_PC32 .rodata − 4`
(section symbol, addend −4) when the table is at `.rodata` offset 0; (c) PIC form needs no dynamic
relocations at all.

**Addend re-derivation.** PC32 stores `S + A − P` (S = symbol final addr, P = field addr).
Want `stored_i = target_i − table_base`, with `P_i = rodata_base + table_off + 4i` and target at
`.text` offset `t_i` (in the containing function placed at `.text` offset `F`: `t_i = F + label_off_i`):
`S=.text_base` ⇒ `A = t_i + 4i = F + label_off_i + 4i`. Spot-check vs gcc: entry 14 → target
`.text+0x20`, addend shown `.text + 58` = `0x20 + 4·14` ✓; entry 1 → `0x80+4 = 0x84` ✓.
With the *function* symbol instead (`S = .text_base + F`): `A = label_off_i + 4i` (my lane plan's
formula — arithmetically right, but the symbol choice is wrong, §2).

## 2. `object`-crate spike (`.probe/spike/objspike/`, object 0.37.3 as in Cargo.lock)

Hand-encoded `dispatch(int)` (8 cases, returns `10·i`, default −5):
`mov %edi,%eax; cmp $7,%rax; ja default; lea table(%rip),%rcx; movslq (%rcx,%rax,4),%rax; add %rcx,%rax; jmp *%rax; case_i: mov $10i,%eax; ret`.
Emitted with the same Object/SectionId/add_symbol idioms as `src/backend/object.rs`;
`.text` section symbol via `obj.section_symbol(text)` (object 0.37.3 `write/mod.rs:568`).
Readelf of the section variant is shape-identical to gcc's: `.rela.rodata` 8×
`R_X86_64_PC32 .text + <case_off + 4i>` (func at `.text`+0: `+1c,+26,+30,…`), `.rela.text`
`R_X86_64_PC32 .rodata − 4` for the `lea`.

Link/run matrix (driver `.probe/spike/driver.c`, 12 inputs incl. negatives; all runs under
`( ulimit -v 4194304; timeout 60 … )`; full log `link_matrix.txt`):

| variant | PIE exe | `-shared` (+driver) | weak PIE | weak `-shared` | `-no-pie` |
|---|---|---|---|---|---|
| **`.text` section symbol** | PASS | PASS | PASS | PASS | PASS |
| function symbol | PASS | **FAIL** | PASS | **FAIL** | (not needed) |

Exact linker output for the function-symbol variant (both global and weak), confirming B-7:
```
ld.bfd: func_global.o: warning: relocation against `dispatch' in read-only section `.rodata'
ld.bfd: func_global.o: relocation R_X86_64_PC32 against symbol `dispatch' can not be used when making a shared object; recompile with -fPIC
ld.bfd: final link failed: bad value        (collect2: error, ld rc=1)
```
PIE executables accept the function-symbol form (defined symbols are non-preemptible there) — which is
exactly why this bug would survive PIE-only testing. **S3 must relocate against the section symbol.**

## 3. Encodings (byte-exact vs `as`; full 81-row table in `enc/enc_table.txt`)

**`movslq (%base,%index,4),%dst`** = REX.W + `63`, ModRM `mod=00, reg=dst, rm=100`, SIB
`scale=10 (4), index, base`. REX bits: 0x48 base; +4 (0x4c) dst≥r8 [REX.R]; +2 (0x4a) index≥r8
[REX.X]; +1 (0x49) base≥r8 [REX.B]; additive (e.g. all-extended = 0x4f, verified by construction).
Examples: `(%rcx,%rax,4),%rax` = `48 63 04 81` (the dispatch form); dst=r8 `4c 63 04 91`;
index=r12 `4a 63 04 a1`; base=r8 `49 63 04 88`. Scales 1/2/4/8 = SIB scale bits 00/01/10/11
(`48 63 04 11/51/91/d1` for `(%rcx,%rdx,s),%rax`).
Special cases: **base=rsp** = `48 63 04 8c` (SIB base=100 is fine with mod=00 — no disp needed);
**base=rbp/r13** = mod=01 + disp8 0 (`48 63 44 8d 00` / `49 63 44 8d 00`); **index=rsp is
unencodable** (`as`: "`(%rcx,%rsp,4)' is not a valid base/index expression" — SIB index=100 means
"no index" unless REX.X, which makes it r12).

**`jmp *%reg`** = `FF /4`: `ff e0..e7` for rax..rdi; `41 ff e0..e7` for r8..r15 (REX.B only).
**Bounds check:** `cmp $imm,%rax`: imm8-sign-extended `48 83 f8 ib` if −128≤imm≤127 (`$7`→`48 83 f8 07`),
else imm32 `48 3d id` (accumulator special form; `cmp $0x1234,%r15` = `49 81 ff 34 12 00 00`, `/7` group);
`ja` = `0f 87 rel32` (or `77 rel8` when close — our encoder's JmpCc always emits rel32, fine).

**Reuse in `src/backend/machine.rs`:** `rex()` (`:676-681`) already computes REX.R/B from codes ≥8 but
has **no REX.X parameter** — genuinely missing, needed for index≥r8. `mem_rsp` (`:691-695`, corrected
per review spot-check #32) already emits SIB `0x24`; `mem_indirect` (`:703-717`) already handles the
`base&7==4` (SIB) and `==5` (mod=01 disp8=0) escapes — the indexed encoder should follow its pattern
(modrm rm=4, then SIB byte, then disp8=0 iff base&7==5). `Extend` already emits reg-reg `movsxd`
(opcode 0x63, `movx_opcode`) — the memory form is the same opcode with rm=100+SIB.
Genuinely missing: (1) REX.X in `rex()`; (2) indexed-mem encoding path (new `Mem::Indexed` or a
dedicated `MInst::MovsxdIndexed` — dedicated is less invasive to the current no-SIB invariant for
plain `[reg]`, machine.rs:6,19); (3) `MInst::JmpIndirect{target:Reg}` (`FF /4`, mirror
`CallIndirect`'s `FF /2`); (4) `cmp $imm` (today `AluOp::Cmp` is reg-reg only, `:381,392` — materialize
via `MovImm` day-one, add imm form with I7a). Note today's `Reg` excludes rsp/rbp/rbx/r12–r15
(`:22-31`), so day-one dispatch (base=rcx, index=rax, dst=rax) triggers **none** of the special cases;
they matter when R2a widens the register set — index=rsp must be rejected/panicked there.

## 4. Minimal changes S3 needs (recipe)

1. **Table synthesis point:** label offsets exist only after `Encoder::finish` patches fixups
   (`machine.rs:1076-1088`, review-corrected). So: select records tables on `MFunc`
   (e.g. `jump_tables: Vec<Vec<LabelId>>`, set alongside the `LeaSymbol{table_name}` it emits);
   the encoder resolves them to offsets (new field on `EncodedFunc`, filled in `finish()`);
   **`encode_program` (`machine.rs:1099-1108`) synthesizes `EncodedData`** per table after encoding
   funcs: name `__chellsey_jt_<funcidx>_<n>`, `Linkage::Internal`, `DataSection::Rodata`, align 4,
   bytes `4·n` zeros, relocs per §1 formula. Appended to `program.data` → object writer places it in
   `.rodata` (`object.rs:80-88`) and the existing `LeaSymbol` PcRel32-by-name path (`machine.rs:851-862`,
   addend −4) resolves via `sym_of` with no change.
2. **Data-reloc record:** today `DataRelocRecord{offset, symbol:String, addend}` (`machine.rs:560-564`)
   and the writer hardcodes `Generic{Absolute, size:64}` (`object.rs:186-218`, spot-check #31 corrected
   lines; hardcoded block at `:210-214`). Minimal change: add a kind field, e.g.
   `pub enum DataRelocKind { Absolute64, PcRel32TextSection }` on the record (existing `select_data`
   sites at `select.rs:389-398` use `Absolute64` — one-line mechanical update).
   In the writer's data-reloc loop match on kind: `Absolute64` → current code;
   `PcRel32TextSection` → `symbol = obj.section_symbol(text)` (the `text` SectionId is already in
   scope in `emit_object`), flags `Generic{Relative, size:32}`,
   `addend = func_base(func_name) + stored_addend` where `stored_addend = label_off + 4i` and
   `func_base` comes from pass 1 (build a name→base map alongside `func_bases`; the section offset is
   *not* knowable in the encoder, which doesn't do placement). Record needs the func name:
   reuse the `symbol` field for it in this variant (documented), or add `func: String`.
   Section-symbol lookup must bypass the `sym_of.entry(...).or_insert(undefined)` fallback, which
   would otherwise invent an undefined `.text` symbol.
3. **select:** emit bounds-check (`cmp` via MovImm+Cmp day-one, or new CmpImm), `LeaSymbol{table}`,
   `MovsxdIndexed`, `AluOp::Add` (exists), `JmpIndirect`; register the table on `MFunc`.
   Per merged PLAN §3/C6, entries must name final edge stubs after R3c/R4a — S3 is written against
   whichever selector is current when it runs; the reloc recipe is backend-agnostic.
4. **Tests:** `-shared` link+run test with global/static/weak dispatch functions (reviewer M-8.3);
   readelf assertion that `.rela.rodata` entries are PC32 vs `.text`, never vs the function symbol.

Decision stands even though the virtual-register backend (R3c) will change *where* sequences are
emitted: the table format, reloc kind, and synthesis-after-encode recipe carry over unchanged.
