//! The HIR data model (hir_design.org §3–§6): the frontend's terminal form.
//! A function body is a tree of *regions* whose leaves are flat, totally
//! ordered instruction sequences. Two value namespaces split the work:
//!
//! * *Temps* (`%n`) — single-assignment, and forbidden from crossing a
//!   control-flow join or loop back-edge (the verifier enforces both). They
//!   map 1:1 onto value-graph nodes later and spill as canonical 8-byte values.
//! * *Locals* (`$n`) — explicit storage: every C object and every
//!   compiler-materialized slot (the `?:`/`&&` join slots). Anything that must
//!   cross control flow lives in a local, so HIR is phi-free by construction.
//!   A local's machine type supplies its size and alignment: a scalar, or an
//!   `Agg` blob (an array) that is only ever reached through `AddrLocal`.
//!   Object storage is distinct from temporary spills.

use std::fmt;

use crate::diagnostic::Span;
// The machine-type lattice, ids, signatures, and operator vocabulary are
// cross-stage (`src/types.rs`); re-exported so this module stays the one-stop
// import for HIR consumers.
pub use crate::types::{
    AbiParam, AtomicOrder, AtomicRmwOp, CastKind, DataChunk, DataReloc, Effect, F80, FBinOp, FPred,
    FileAsm, FpMode, FuncDecl, FuncId, GlobalDecl, GlobalId, GlobalInit, IBinOp, IPred, IdMap,
    IdTable, InlineAsmMeta, LabelId, Linkage, NarrowInt, Signature, Signedness, Type, UbFlags,
};

/// A single-assignment temporary, `%n`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TempId(pub u32);

/// A storage slot, `$n`: an index into its function's `locals` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalId(pub u32);

/// A region's identity, `r{n}` — the target namespace of `Break`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegionId(pub u32);

/// An HIR operand: an immediate, a temp, or a float immediate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Const(i64),
    I128Const(i128),
    Temp(TempId),
    // a floating immediate; at `f32` it holds an exactly representable value,
    // at `f80` it stands for its exact (widened) value
    FConst(f64),
    // an `f80` immediate, for values no `f64` holds
    F80Const(F80),
    // a binary128 immediate (its stored bits, for values no `f64` holds)
    F128Const(u128),
}

/// One instruction, carrying its source location (HIR-SRC-1) so the
/// diagnostic path and the codegen path share one data structure.
#[derive(Debug)]
pub struct Inst {
    pub kind: InstKind,
    pub span: Span,
    pub fenv_access: bool,
}

impl Inst {
    /// The temp this instruction defines, if any.
    #[allow(dead_code)]
    pub fn dst(&self) -> Option<TempId> {
        match &self.kind {
            InstKind::IBin { dst, .. }
            | InstKind::ICmp { dst, .. }
            | InstKind::FBin { dst, .. }
            | InstKind::FCmp { dst, .. }
            | InstKind::FNeg { dst, .. }
            | InstKind::Convert { dst, .. }
            | InstKind::LoadLocal { dst, .. }
            | InstKind::AddrLocal { dst, .. }
            | InstKind::FuncAddr { dst, .. }
            | InstKind::LabelAddr { dst, .. }
            | InstKind::FrameAddr { dst }
            | InstKind::AddrGlobal { dst, .. }
            | InstKind::LoadPtr { dst, .. }
            | InstKind::AtomicLoad { dst, .. }
            | InstKind::AtomicXchg { dst, .. }
            | InstKind::AtomicCmpXchg { dst, .. }
            | InstKind::VaArg { dst, .. }
            | InstKind::Inline { dst, .. }
            | InstKind::Allocation { dst, .. }
            | InstKind::Alloca { dst, .. }
            | InstKind::StackSave { dst } => Some(*dst),
            InstKind::Call { dst, .. } | InstKind::AtomicRmw { dst, .. } => *dst,
            InstKind::StoreLocal { .. }
            | InstKind::StorePtr { .. }
            | InstKind::AtomicStore { .. }
            | InstKind::SpeculationBarrier
            | InstKind::AtomicFence { .. }
            | InstKind::Copy { .. }
            | InstKind::Trap
            | InstKind::InlineAsm { .. }
            | InstKind::VaStart { .. }
            | InstKind::StackRestore { .. } => None,
        }
    }
}

impl InstKind {
    #[allow(dead_code)]
    pub fn effect(&self) -> Effect {
        match self {
            InstKind::IBin {
                op: IBinOp::SDiv | IBinOp::UDiv | IBinOp::SRem | IBinOp::URem,
                ..
            } => Effect::MayTrap,
            InstKind::FCmp { pred, .. } if pred.signaling() => Effect::MayTrap,
            InstKind::IBin { .. }
            | InstKind::ICmp { .. }
            | InstKind::FBin { .. }
            | InstKind::FCmp { .. }
            | InstKind::FNeg { .. }
            | InstKind::Convert { .. }
            | InstKind::AddrLocal { .. }
            | InstKind::FuncAddr { .. }
            | InstKind::LabelAddr { .. }
            | InstKind::FrameAddr { .. }
            | InstKind::Inline { .. }
            | InstKind::Allocation { .. }
            | InstKind::AddrGlobal { .. } => Effect::Pure,
            InstKind::LoadLocal { .. } | InstKind::LoadPtr { .. } => Effect::Read,
            InstKind::StoreLocal { .. } | InstKind::StorePtr { .. } | InstKind::VaStart { .. } => {
                Effect::Write
            }
            // reads `src` as well, but the write is what orders it
            InstKind::Copy { .. } => Effect::Write,
            InstKind::Call { .. }
            | InstKind::VaArg { .. }
            | InstKind::Trap
            | InstKind::InlineAsm { .. }
            | InstKind::AtomicLoad { .. }
            | InstKind::AtomicStore { .. }
            | InstKind::AtomicXchg { .. }
            | InstKind::AtomicCmpXchg { .. }
            | InstKind::AtomicRmw { .. }
            | InstKind::SpeculationBarrier
            | InstKind::AtomicFence { .. }
            | InstKind::Alloca { .. }
            | InstKind::StackSave { .. }
            | InstKind::StackRestore { .. } => Effect::Opaque,
        }
    }
}

#[derive(Debug)]
pub enum InstKind {
    // Identity on the address, with the size promised by alloc_size.
    Allocation {
        dst: TempId,
        ptr: Value,
        size: Value,
    },
    Inline {
        dst: TempId,
        op: crate::types::InlineOp,
        arg: Option<Value>,
    },
    // `%dst = <op> <ty> lhs, rhs`
    IBin {
        dst: TempId,
        op: IBinOp,
        lhs: Value,
        rhs: Value,
        ty: Type,
        flags: UbFlags,
    },
    // `%dst = icmp <pred> <ty> lhs, rhs` — `ty` is the operand type; the
    // result is a 0/1 `int`.
    ICmp {
        dst: TempId,
        pred: IPred,
        lhs: Value,
        rhs: Value,
        ty: Type,
    },
    // `%dst = <op> <ty> lhs, rhs` — floating arithmetic at `f32`/`f64` (ME-6)
    FBin {
        dst: TempId,
        op: FBinOp,
        lhs: Value,
        rhs: Value,
        ty: Type,
        mode: FpMode,
    },
    // `%dst = fcmp <pred> <ty> lhs, rhs` — the result is a 0/1 `int`
    FCmp {
        dst: TempId,
        pred: FPred,
        lhs: Value,
        rhs: Value,
        ty: Type,
        mode: FpMode,
    },
    // `%dst = fneg <ty> val` — flips the sign bit; `0 - x` would turn `-0.0`
    // into `+0.0`
    FNeg {
        dst: TempId,
        val: Value,
        ty: Type,
        mode: FpMode,
    },
    // `%dst = <kind> val` — the explicit value conversion (HIR-EXP-1); the
    // one instruction that changes a value's type/width (ME-4).
    Convert {
        dst: TempId,
        kind: CastKind,
        val: Value,
    },
    // `%dst = load [sext|zext] <ty> $local` — an explicit lvalue-to-rvalue
    // read (HIR-EXP-2). `ty` is the access width; `signed` chooses extension
    // to the canonical 64-bit result and is ignored for full-width loads.
    // Volatility is a property of the access (HIR-TY-2).
    LoadLocal {
        dst: TempId,
        local: LocalId,
        ty: Type,
        signed: bool,
        volatile: bool,
    },
    // `store <ty> val, $local` — every store is explicit; defines no temp.
    StoreLocal {
        local: LocalId,
        val: Value,
        ty: Type,
        volatile: bool,
    },
    // `%dst = addr $local` — the address of a local's slot: the pure value
    // behind `&x` (its emission marks the local address-taken).
    AddrLocal {
        dst: TempId,
        local: LocalId,
    },
    // `%dst = addr @func` — the address of a declared or defined function:
    // the value behind a function designator's decay (N3220 6.3.2.1p4).
    FrameAddr {
        dst: TempId,
    },
    FuncAddr {
        dst: TempId,
        func: FuncId,
    },
    LabelAddr {
        dst: TempId,
        label: LabelId,
    },
    // `%dst = addr @global` — the address of a static-storage object or string
    // literal in `Program.globals`.
    AddrGlobal {
        dst: TempId,
        global: GlobalId,
    },
    // `%dst = load [sext|zext] <ty> [addr]` — a pointer read, with the same
    // access-width and canonical-extension semantics as `LoadLocal`.
    LoadPtr {
        dst: TempId,
        addr: Value,
        ty: Type,
        signed: bool,
        volatile: bool,
    },
    // `store <ty> val, [addr]` — a write through a pointer value.
    StorePtr {
        addr: Value,
        val: Value,
        ty: Type,
        volatile: bool,
    },
    // `copy size, [dst], [src]` — an aggregate move (structure assignment,
    // hir_design.org §6.1): `size` bytes from `src` to `dst`, which are
    // either identical or disjoint.
    Copy {
        dst: Value,
        src: Value,
        size: usize,
        volatile: bool,
    },
    // `%dst = call <ret> @callee(<param> arg, ...)` — language-level
    // (hir_design.org §9): a call's signature lives in the call itself,
    // for a direct callee as for an indirect one, because the type
    // visible at the call site can differ from the entity's final
    // composite (a call through `()` before a later prototype).
    // A `void` call defines no temp: `dst` is present iff `sig.ret` is `Some`.
    // `varargs` types the arguments past a variadic callee's fixed parameters.
    Call {
        dst: Option<TempId>,
        callee: Callee,
        args: Vec<Value>,
        varargs: Vec<AbiParam>,
        forward_varargs: bool,
    },
    // `va_start [ap]` — initialize the `va_list` tag at `ap` for the
    // enclosing variadic function; its layout is the backend ABI's
    VaStart {
        ap: Value,
    },
    // `trap` — `__builtin_unreachable`/`__builtin_trap` (ud2)
    Trap,
    InlineAsm {
        asm: Box<InlineAsmMeta>,
        args: Vec<Value>,
    },
    // Atomic 1/2/4/8-byte scalar memory operations and fences (C17 7.17).
    // Allowed types are `I8`, `I16`, `I32`, `I64`, `Ptr`.
    #[allow(dead_code)]
    AtomicLoad {
        dst: TempId,
        addr: Value,
        ty: Type,
        signed: bool,
        order: AtomicOrder,
    },
    #[allow(dead_code)]
    AtomicStore {
        addr: Value,
        val: Value,
        ty: Type,
        order: AtomicOrder,
    },
    #[allow(dead_code)]
    AtomicXchg {
        dst: TempId,
        addr: Value,
        val: Value,
        ty: Type,
        signed: bool,
        order: AtomicOrder,
    },
    // Returns the observed previous value at `[addr]`; equality with
    // `expected` decides success.
    #[allow(dead_code)]
    AtomicCmpXchg {
        dst: TempId,
        addr: Value,
        expected: Value,
        desired: Value,
        ty: Type,
        signed: bool,
        success: AtomicOrder,
        failure: AtomicOrder,
    },
    // Atomic read-modify-write; `dst = Some` fetches the previous value,
    // `dst = None` discards it (allowing `lock <op>` without a CAS loop).
    #[allow(dead_code)]
    AtomicRmw {
        dst: Option<TempId>,
        op: AtomicRmwOp,
        addr: Value,
        val: Value,
        ty: Type,
        signed: bool,
        order: AtomicOrder,
    },
    #[allow(dead_code)]
    SpeculationBarrier,
    AtomicFence {
        order: AtomicOrder,
        signal: bool,
    },
    // `%dst = va_arg <param> [ap]` — fetch the next variadic argument, of
    // the ABI type `param` (never narrower than `int`), through the tag at
    // `ap` and advance it. A scalar's value is canonical as after `LoadPtr`;
    // an aggregate's is the address of storage holding it, as for a call.
    VaArg {
        dst: TempId,
        ap: Value,
        param: AbiParam,
    },
    // `%dst = alloca size, align` — `size` bytes of fresh, `align`-aligned
    // stack memory, live until a `stackrestore` of a value saved before it
    // or the function's return (a VLA's storage, `__builtin_alloca`)
    Alloca {
        dst: TempId,
        size: Value,
        align: u32,
    },
    // `%dst = stacksave` / `stackrestore val` — the stack pointer before a
    // VLA scope's first allocation, and its reset when the scope is left
    StackSave {
        dst: TempId,
    },
    StackRestore {
        val: Value,
    },
}

/// What a `Call` invokes: a declared function, or the function a pointer
/// value addresses, called with the signature of the pointer's type. A
/// direct callee's signature is the one its arguments were checked
/// against at the call site.
#[derive(Debug)]
pub enum Callee {
    Direct(FuncId, Signature),
    // An asm-name declaration of the external symbol behind an inline-only body.
    Symbol(FuncId, Signature),
    Indirect { ptr: Value, sig: Signature },
}

impl Callee {
    /// The signature this call passes arguments by. A direct callee's
    /// exists only if its declaration does.
    pub fn sig<'a>(&'a self, decls: &'a IdTable<FuncId, FuncDecl>) -> Option<&'a Signature> {
        match self {
            Callee::Direct(id, sig) | Callee::Symbol(id, sig) => decls.get(*id).map(|_| sig),
            Callee::Indirect { sig, .. } => Some(sig),
        }
    }
}

/// One entry in a region's body. `Break` is the only structured-jump
/// primitive: it exits the targeted *enclosing* region (`continue` desugars to
/// a `Break` of the block wrapping the loop body). `goto`/labels stay direct —
/// C's goto is irreducible-capable, don't structure it (HIR-CF-1).
#[derive(Debug)]
pub enum Item {
    Inst(Inst),
    Region(Region),
    Break(RegionId),
    Goto(LabelId),
    IndirectGoto {
        target: Value,
        targets: Vec<LabelId>,
    },
    AsmGoto {
        asm: Box<InlineAsmMeta>,
        args: Vec<Value>,
        targets: Vec<(LabelId, Vec<Item>)>,
        span: Span,
    },
    Label(LabelId),
    // `case value:` — a dispatch target of the innermost enclosing switch.
    // Kept as a marker item, not a structured arm: C permits case labels at
    // any statement depth inside the body (Duff's device), and execution
    // falls through markers exactly like labels.
    Case {
        value: i128,
    },
    CaseRange {
        lo: i128,
        hi: i128,
    },
    Default,
    Ret(Option<Value>),
}

#[derive(Debug)]
pub struct Region {
    pub id: RegionId,
    pub kind: RegionKind,
    pub span: Span,
}

#[derive(Debug)]
pub enum RegionKind {
    // a lexical scope; also `continue`'s desugar target inside loops
    Block { body: Vec<Item> },
    // the one canonical loop (design.org): repeats forever, exits only by
    // `Break` of its id; `while`/`do`/`for` are desugarings (§6.1)
    Loop { body: Vec<Item> },
    // both arms always exist (an absent `else` is an empty arm), so every
    // `if` has exactly two successors for elaboration and the graph
    If { cond: Value, then: Vec<Item>, els: Vec<Item> },
    // dispatches over the `Case`/`Default` markers in its body (at any
    // depth); `ty`/`signed` name the discriminant's promoted operand type
    // (machine `Type` carries no signedness); `Break(id)` exits
    Switch { ty: Type, signed: bool, scrut: Value, body: Vec<Item> },
}

/// One storage slot with the per-object facts needed to block promotion.
#[derive(Debug)]
pub struct LocalDecl {
    pub ty: Type,
    #[allow(dead_code)]
    pub addr_taken: bool,
    pub volatile: bool,
}

#[derive(Debug)]
pub struct Function {
    pub id: FuncId,
    // the first `decls[id].sig.params.len()` locals are the parameters, in order
    pub locals: Vec<LocalDecl>,
    // how many temps hir-gen handed out; elaboration numbers its own fresh
    // values from here
    pub temps: u32,
    pub addr_taken_labels: Vec<LabelId>,
    pub body: Region,
}

#[derive(Debug)]
pub struct Program {
    pub decls: IdTable<FuncId, FuncDecl>,
    pub globals: IdTable<GlobalId, GlobalDecl>,
    pub funcs: Vec<Function>,
    pub file_asm: Vec<FileAsm>,
}

// ----- textual form (--dump-hir) -------------------------------------------

const INDENT: usize = 4;

// The indentation of a region `depth` levels deep, capped below the largest
// width a format string accepts (`u16::MAX`): nesting may run that deep.
fn indent(depth: usize) -> usize {
    (depth * INDENT).min(usize::from(u16::MAX) - INDENT)
}

impl fmt::Display for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut defined: IdMap<FuncId, ()> = IdMap::new();
        for func in &self.funcs {
            defined.insert(func.id, ());
        }
        let mut printed_decl = false;
        for (id, decl) in self.decls.iter() {
            if !defined.contains(id) {
                writeln!(f, "{decl}")?;
                printed_decl = true;
            }
        }
        for (_, global) in self.globals.iter() {
            writeln!(f, "{global}")?;
            printed_decl = true;
        }
        if printed_decl && !self.funcs.is_empty() {
            writeln!(f)?;
        }
        for func in &self.funcs {
            fmt_func(f, &self.decls, &self.globals, func)?;
            writeln!(f)?;
        }
        Ok(())
    }
}

fn fmt_func(
    f: &mut fmt::Formatter<'_>,
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
    func: &Function,
) -> fmt::Result {
    let params_len = match decls.get(func.id) {
        Some(decl) => {
            if decl.linkage == Linkage::Internal {
                write!(f, "static ")?;
            }
            if decl.returns_twice {
                write!(f, "returns_twice ")?;
            }
            write!(f, "fn @{}(", decl.name)?;
            for (i, param) in decl.sig.params.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                let qualifier = if func.locals.get(i).is_some_and(|local| local.volatile) {
                    "volatile "
                } else {
                    ""
                };
                write!(f, "${i}: {qualifier}{param}")?;
            }
            write!(f, ") -> ")?;
            match decl.sig.ret {
                Some(ret) => writeln!(f, "{ret} {{")?,
                None => writeln!(f, "void {{")?,
            }
            decl.sig.params.len()
        }
        None => {
            writeln!(f, "fn {} {{", func.id)?;
            0
        }
    };
    for (i, local) in func.locals.iter().enumerate().skip(params_len) {
        let qualifier = if local.volatile { "volatile " } else { "" };
        writeln!(f, "{:INDENT$}${i}: {qualifier}{}", "", local.ty)?;
    }
    fmt_region(f, decls, globals, &func.body, 1)?;
    write!(f, "\n}}")
}

/// Print a region at `depth` (no trailing newline; the caller writes it).
fn fmt_region(
    f: &mut fmt::Formatter<'_>,
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
    region: &Region,
    depth: usize,
) -> fmt::Result {
    let pad = indent(depth);
    write!(f, "{:pad$}{}: ", "", region.id)?;
    match &region.kind {
        RegionKind::Block { body } => {
            writeln!(f, "block {{")?;
            fmt_items(f, decls, globals, body, depth + 1)?;
        }
        RegionKind::Loop { body } => {
            writeln!(f, "loop {{")?;
            fmt_items(f, decls, globals, body, depth + 1)?;
        }
        RegionKind::If { cond, then, els } => {
            writeln!(f, "if {cond} {{")?;
            fmt_items(f, decls, globals, then, depth + 1)?;
            if !els.is_empty() {
                writeln!(f, "{:pad$}}} else {{", "")?;
                fmt_items(f, decls, globals, els, depth + 1)?;
            }
        }
        RegionKind::Switch { ty, signed, scrut, body } => {
            let sign = if *signed { "s" } else { "u" };
            writeln!(f, "switch {sign}{ty} {scrut} {{")?;
            fmt_items(f, decls, globals, body, depth + 1)?;
        }
    }
    write!(f, "{:pad$}}}", "")
}

fn fmt_items(
    f: &mut fmt::Formatter<'_>,
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
    items: &[Item],
    depth: usize,
) -> fmt::Result {
    let pad = indent(depth);
    for item in items {
        match item {
            Item::Inst(inst) => {
                write!(f, "{:pad$}", "")?;
                fmt_inst(f, decls, globals, &inst.kind)?;
                writeln!(f)?;
            }
            Item::Region(region) => {
                fmt_region(f, decls, globals, region, depth)?;
                writeln!(f)?;
            }
            Item::Break(r) => writeln!(f, "{:pad$}break {r}", "")?,
            Item::Goto(l) => writeln!(f, "{:pad$}goto {l}", "")?,
            Item::IndirectGoto { target, targets } => {
                write!(f, "{:pad$}goto *{target} [", "")?;
                for (i, l) in targets.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{l}")?;
                }
                writeln!(f, "]")?;
            }
            Item::AsmGoto { asm, targets, .. } => {
                write!(f, "{:pad$}asm_goto {:?} [", "", asm.template)?;
                for (i, (l, _)) in targets.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{l}")?;
                }
                writeln!(f, "]")?;
            }
            // labels and case markers out-dent, like C convention
            Item::Label(l) => writeln!(f, "{:pad$}{l}:", "", pad = pad - INDENT / 2)?,
            Item::Case { value } => {
                writeln!(f, "{:pad$}case {value}:", "", pad = pad - INDENT / 2)?
            }
            Item::CaseRange { lo, hi } => {
                writeln!(f, "{:pad$}case {lo} ... {hi}:", "", pad = pad - INDENT / 2)?
            }
            Item::Default => writeln!(f, "{:pad$}default:", "", pad = pad - INDENT / 2)?,
            Item::Ret(None) => writeln!(f, "{:pad$}ret void", "")?,
            Item::Ret(Some(v)) => writeln!(f, "{:pad$}ret {v}", "")?,
        }
    }
    Ok(())
}

impl fmt::Display for TempId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "%{}", self.0)
    }
}

impl fmt::Display for LocalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "${}", self.0)
    }
}

impl fmt::Display for RegionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "r{}", self.0)
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Const(c) => write!(f, "{c}"),
            Value::I128Const(c) => write!(f, "{c}i128"),
            Value::Temp(t) => write!(f, "{t}"),
            // `{:?}` keeps the `.0` that tells `1.0` from the integer `1`
            Value::FConst(x) => write!(f, "{x:?}"),
            Value::F80Const(x) => write!(f, "{x}"),
            Value::F128Const(b) => write!(f, "0x{b:032x}"),
        }
    }
}

fn fmt_inst(
    f: &mut fmt::Formatter<'_>,
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
    kind: &InstKind,
) -> fmt::Result {
    match kind {
        InstKind::IBin { dst, op, lhs, rhs, ty, .. } => {
            write!(f, "{dst} = {op} {ty} {lhs}, {rhs}")
        }
        InstKind::ICmp { dst, pred, lhs, rhs, ty } => {
            write!(f, "{dst} = icmp {pred} {ty} {lhs}, {rhs}")
        }
        InstKind::FBin { dst, op, lhs, rhs, ty, .. } => {
            write!(f, "{dst} = {op} {ty} {lhs}, {rhs}")
        }
        InstKind::FCmp { dst, pred, lhs, rhs, ty, .. } => {
            write!(f, "{dst} = fcmp {pred} {ty} {lhs}, {rhs}")
        }
        InstKind::FNeg { dst, val, ty, .. } => write!(f, "{dst} = fneg {ty} {val}"),
        InstKind::Convert { dst, kind, val } => write!(f, "{dst} = {kind} {val}"),
        InstKind::LoadLocal { dst, local, ty, signed, volatile } => {
            let v = if *volatile { "volatile " } else { "" };
            let ext = if ty.size() >= 8 || ty.is_float() {
                ""
            } else if *signed {
                "sext "
            } else {
                "zext "
            };
            write!(f, "{dst} = load {v}{ext}{ty} {local}")
        }
        InstKind::StoreLocal { local, val, ty, volatile } => {
            let v = if *volatile { "volatile " } else { "" };
            write!(f, "store {v}{ty} {val}, {local}")
        }
        InstKind::AddrLocal { dst, local } => write!(f, "{dst} = addr {local}"),
        InstKind::FrameAddr { dst } => write!(f, "{dst} = frame_addr"),
        InstKind::FuncAddr { dst, func } => match decls.get(*func) {
            Some(decl) => write!(f, "{dst} = addr @{}", decl.name),
            None => write!(f, "{dst} = addr {func}"),
        },
        InstKind::LabelAddr { dst, label } => write!(f, "{dst} = addr {label}"),
        InstKind::AddrGlobal { dst, global } => match globals.get(*global) {
            Some(g) => write!(f, "{dst} = addr @{}", g.name),
            None => write!(f, "{dst} = addr {global}"),
        },
        InstKind::VaStart { ap } => write!(f, "va_start [{ap}]"),
        InstKind::Trap => write!(f, "trap"),
        InstKind::InlineAsm { asm, args } => {
            write!(f, "asm {:?}", asm.template)?;
            if !args.is_empty() {
                write!(f, " (")?;
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{a}")?;
                }
                write!(f, ")")?;
            }
            Ok(())
        }
        InstKind::AtomicLoad { dst, addr, ty, signed, order } => {
            let ext = ext_label(*ty, *signed);
            write!(f, "{dst} = atomic_load {order} {ext}{ty} [{addr}]")
        }
        InstKind::AtomicStore { addr, val, ty, order } => {
            write!(f, "atomic_store {order} {ty} {val}, [{addr}]")
        }
        InstKind::AtomicXchg { dst, addr, val, ty, signed, order } => {
            let ext = ext_label(*ty, *signed);
            write!(f, "{dst} = atomic_xchg {order} {ext}{ty} [{addr}], {val}")
        }
        InstKind::AtomicCmpXchg { dst, addr, expected, desired, ty, signed, success, failure } => {
            let ext = ext_label(*ty, *signed);
            write!(
                f,
                "{dst} = atomic_cmpxchg {success}/{failure} {ext}{ty} [{addr}], {expected}, {desired}"
            )
        }
        InstKind::AtomicRmw { dst, op, addr, val, ty, signed, order } => {
            if let Some(dst) = dst {
                write!(f, "{dst} = ")?;
            }
            let ext = ext_label(*ty, *signed);
            write!(f, "atomic_{op} {order} {ext}{ty} [{addr}], {val}")
        }
        InstKind::SpeculationBarrier => write!(f, "speculation_barrier"),
        InstKind::AtomicFence { order, signal } => {
            let kind = if *signal { "signal_fence" } else { "fence" };
            write!(f, "atomic_{kind} {order}")
        }
        InstKind::Inline { dst, op, arg } => write!(f, "{dst} = {op:?} {arg:?}"),
        InstKind::Allocation { dst, ptr, size } => write!(f, "{dst} = allocation {ptr}, {size}"),
        InstKind::VaArg { dst, ap, param } => write!(f, "{dst} = va_arg {param} [{ap}]"),
        InstKind::Alloca { dst, size, align } => write!(f, "{dst} = alloca {size}, {align}"),
        InstKind::StackSave { dst } => write!(f, "{dst} = stacksave"),
        InstKind::StackRestore { val } => write!(f, "stackrestore {val}"),
        InstKind::LoadPtr { dst, addr, ty, signed, volatile } => {
            let v = if *volatile { "volatile " } else { "" };
            let ext = if ty.size() >= 8 || ty.is_float() {
                ""
            } else if *signed {
                "sext "
            } else {
                "zext "
            };
            write!(f, "{dst} = load {v}{ext}{ty} [{addr}]")
        }
        InstKind::StorePtr { addr, val, ty, volatile } => {
            let v = if *volatile { "volatile " } else { "" };
            write!(f, "store {v}{ty} {val}, [{addr}]")
        }
        InstKind::Copy { dst, src, size, volatile } => {
            let v = if *volatile { "volatile " } else { "" };
            write!(f, "copy {v}{size}, [{dst}], [{src}]")
        }
        InstKind::Call { dst, callee, args, varargs, forward_varargs } => {
            if let Some(dst) = dst {
                write!(f, "{dst} = ")?;
            }
            match callee.sig(decls) {
                Some(sig) => {
                    write!(f, "call ")?;
                    match sig.ret {
                        Some(ret) => write!(f, "{ret}")?,
                        None => f.write_str("void")?,
                    }
                    match callee {
                        Callee::Direct(id, _) | Callee::Symbol(id, _) => {
                            write!(f, " @{}(", decls[*id].name)?
                        }
                        Callee::Indirect { ptr, .. } => write!(f, " [{ptr}](")?,
                    }
                    let fixed = sig.params.len();
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        let param = sig.params.get(i);
                        if let Some(param) = param.or_else(|| varargs.get(i - fixed)) {
                            write!(f, "{param} {a}")?;
                        } else {
                            write!(f, "{a}")?;
                        }
                    }
                    if *forward_varargs {
                        write!(f, ", va_arg_pack")?;
                    }
                    write!(f, ")")
                }
                None => {
                    let (Callee::Direct(callee, _) | Callee::Symbol(callee, _)) = callee else {
                        unreachable!("an indirect callee carries its signature")
                    };
                    write!(f, "call {callee}(")?;
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{a}")?;
                    }
                    write!(f, ")")
                }
            }
        }
    }
}

fn ext_label(ty: Type, signed: bool) -> &'static str {
    if ty.size() >= 8 {
        ""
    } else if signed {
        "sext "
    } else {
        "zext "
    }
}
