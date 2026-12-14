use std::fmt;

use crate::diagnostic::Span;
// The machine-type lattice, ids, signatures, and operator vocabulary are
// cross-stage (`src/types.rs`); re-exported so this module stays the one-stop
// import for IR consumers.
pub use crate::types::{
    AbiParam, CastKind, DataReloc, F80, FBinOp, FPred, FpMode, FuncDecl, FuncId, GlobalDecl,
    GlobalId, GlobalInit, IBinOp, IPred, IdMap, IdTable, Linkage, NarrowInt, Signature, Signedness,
    Type, UbFlags,
};

/// An SSA register identity (`%{n}`) within one function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegId(pub u32);

/// An IR operand: an immediate, a defined SSA register, or a float immediate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Const(i64),
    Reg(RegId),
    // exact in its type; at `f80` the widened value
    FConst(f64),
    F80Const(F80),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockId(pub u32);

/// A local's stack slot in the memory form (MIR-STR-4): an index into its
/// function's slot table. `mem2reg` later promotes unescaped slots to SSA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotId(pub u32);

#[derive(Debug, Clone, Copy)]
pub struct Slot {
    pub ty: Type,
    pub volatile: bool,
}

#[cfg(test)]
impl From<Type> for Slot {
    fn from(ty: Type) -> Self {
        Self { ty, volatile: false }
    }
}

/// One instruction, carrying a source location (ME-1 design update, MIR-MD-1)
/// so the diagnostic path and the codegen path share one data structure.
#[derive(Debug)]
pub struct Inst {
    pub kind: InstKind,
    pub span: Span,
}

impl Inst {
    /// The SSA register this instruction defines, if any. Lets the backend size
    /// the frame without matching each kind.
    pub fn dst(&self) -> Option<RegId> {
        match &self.kind {
            InstKind::IBin { dst, .. }
            | InstKind::ICmp { dst, .. }
            | InstKind::FBin { dst, .. }
            | InstKind::FCmp { dst, .. }
            | InstKind::FNeg { dst, .. }
            | InstKind::Convert { dst, .. }
            | InstKind::Load { dst, .. }
            | InstKind::SlotAddr { dst, .. }
            | InstKind::FuncAddr { dst, .. }
            | InstKind::GlobalAddr { dst, .. }
            | InstKind::LoadPtr { dst, .. }
            | InstKind::VaArg { dst, .. } => Some(*dst),
            InstKind::Call { dst, .. } => *dst,
            InstKind::Store { .. }
            | InstKind::StorePtr { .. }
            | InstKind::Copy { .. }
            | InstKind::Trap
            | InstKind::VaStart { .. } => None,
        }
    }
}

#[derive(Debug)]
pub enum InstKind {
    // `%dst = <op> <ty> lhs, rhs`
    IBin {
        dst: RegId,
        op: IBinOp,
        lhs: Value,
        rhs: Value,
        ty: Type,
        flags: UbFlags,
    },
    // `%dst = icmp <pred> <ty> lhs, rhs` — `ty` is the operand type; the
    // result is a 0/1 `int`.
    ICmp {
        dst: RegId,
        pred: IPred,
        lhs: Value,
        rhs: Value,
        ty: Type,
    },
    // `%dst = <op> <ty> lhs, rhs` — floating arithmetic at `f32`/`f64` (ME-6)
    FBin {
        dst: RegId,
        op: FBinOp,
        lhs: Value,
        rhs: Value,
        ty: Type,
        mode: FpMode,
    },
    // `%dst = fcmp <pred> <ty> lhs, rhs` — the result is a 0/1 `int`
    FCmp {
        dst: RegId,
        pred: FPred,
        lhs: Value,
        rhs: Value,
        ty: Type,
        mode: FpMode,
    },
    // `%dst = fneg <ty> val` — a sign-bit flip
    FNeg {
        dst: RegId,
        val: Value,
        ty: Type,
        mode: FpMode,
    },
    // `%dst = <kind> val` — a value conversion / canonical re-extension (ME-4).
    Convert {
        dst: RegId,
        kind: CastKind,
        val: Value,
    },
    // `%dst = load [sext|zext] <ty> $slot` — read a stack object (MIR-STR-4).
    // `ty` is the access width; `signed` chooses extension to a canonical
    // 64-bit result and is ignored for full-width loads.
    Load {
        dst: RegId,
        slot: SlotId,
        ty: Type,
        signed: bool,
    },
    // `store <ty> val, $slot` — write a stack slot; defines no register.
    Store {
        slot: SlotId,
        val: Value,
        ty: Type,
    },
    // `%dst = addr $slot` — the address of a stack slot: pointers into the
    // frame come from here (the backend's `lea`).
    SlotAddr {
        dst: RegId,
        slot: SlotId,
    },
    // `%dst = addr @func` — the address of a function in `Program.decls`,
    // defined here or not (the backend's GOT-relative load).
    FuncAddr {
        dst: RegId,
        func: FuncId,
    },
    // `%dst = addr @global` — the address of a static-storage object or string
    // literal in `Program.globals`.
    GlobalAddr {
        dst: RegId,
        global: GlobalId,
    },
    // `%dst = load [sext|zext] <ty> [addr]` — a pointer read, with the same
    // access-width and canonical-extension semantics as `Load`.
    LoadPtr {
        dst: RegId,
        addr: Value,
        ty: Type,
        signed: bool,
    },
    // `store <ty> val, [addr]` — a write through a pointer value.
    StorePtr {
        addr: Value,
        val: Value,
        ty: Type,
    },
    // `copy size, [dst], [src]` — move `size` bytes between identical or
    // disjoint memory (an aggregate copy).
    Copy {
        dst: Value,
        src: Value,
        size: usize,
    },
    // `%dst = call <ret> @callee(<param> arg, ...)` — a direct call, whose
    // callee's name and signature live in `Program.decls[callee]`, or
    // `call <ret> [ptr](...)` through a pointer carrying its own signature.
    // A `void` call defines no register. `varargs` types the arguments past
    // a variadic callee's fixed parameters.
    Call {
        dst: Option<RegId>,
        callee: Callee,
        args: Vec<Value>,
        varargs: Vec<AbiParam>,
    },
    // `va_start [ap]` / `%dst = va_arg <ty> [ap]` — the backend owns the
    // `va_list` tag's layout and the register save area it points into
    VaStart {
        ap: Value,
    },
    // `trap` — `__builtin_unreachable`/`__builtin_trap` (ud2)
    Trap,
    VaArg {
        dst: RegId,
        ap: Value,
        param: AbiParam,
    },
}

/// What a `Call` invokes: a declared function, or the function a pointer
/// value addresses, called with the signature it carries. A direct
/// callee's signature is the one its arguments were checked against at
/// the call site.
#[derive(Debug)]
pub enum Callee {
    Direct(FuncId, Signature),
    Indirect { ptr: Value, sig: Signature },
}

impl Callee {
    /// The signature this call passes arguments by. A direct callee's
    /// exists only if its declaration does.
    pub fn sig<'a>(&'a self, decls: &'a IdTable<FuncId, FuncDecl>) -> Option<&'a Signature> {
        match self {
            Callee::Direct(id, sig) => decls.get(*id).map(|_| sig),
            Callee::Indirect { sig, .. } => Some(sig),
        }
    }
}

/// A basic block's exit. Defined as an enum so `Br`/`CondBr`/`Switch` slot in
/// later (ME-7) without reshaping.
#[derive(Debug)]
pub enum Terminator {
    Ret(Option<Value>),
    Br(BlockId),
    CondBr { cond: Value, then_bb: BlockId, else_bb: BlockId },
}

#[derive(Debug)]
pub struct Block {
    pub id: BlockId,
    pub insts: Vec<Inst>,
    pub term: Terminator,
}

#[derive(Debug)]
pub struct Function {
    pub id: FuncId,
    // One object per local (a scalar, or an `Agg` blob reached only by
    // address): its type supplies size and alignment. The first
    // `decls[id].sig.params.len()` slots are the parameters, in order.
    pub slots: Vec<Slot>,
    pub blocks: Vec<Block>,
    // the definition's body, for function-level diagnostics (e.g. frame size)
    pub span: Span,
}

impl Function {
    /// Whether this function directly calls a declaration marked returns_twice.
    pub fn calls_returns_twice(&self, decls: &IdTable<FuncId, FuncDecl>) -> bool {
        self.blocks
            .iter()
            .flat_map(|block| &block.insts)
            .any(|inst| {
                matches!(&inst.kind, InstKind::Call { callee: Callee::Direct(id, _), .. }
                if decls.get(*id).is_some_and(|decl| decl.returns_twice))
            })
    }
}

#[derive(Debug)]
pub struct Program {
    pub decls: IdTable<FuncId, FuncDecl>,
    pub globals: IdTable<GlobalId, GlobalDecl>,
    pub funcs: Vec<Function>,
}

// ----- textual form (--dump-ir) --------------------------------------------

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
    match decls.get(func.id) {
        Some(decl) => {
            if decl.linkage == Linkage::Internal {
                write!(f, "static ")?;
            }
            if decl.returns_twice {
                write!(f, "returns_twice ")?;
            }
            writeln!(f, "fn @{}{} {{", decl.name, decl.sig)?
        }
        None => writeln!(f, "fn {} {{", func.id)?,
    }
    for (i, slot) in func.slots.iter().enumerate() {
        let qualifier = if slot.volatile { "volatile " } else { "" };
        writeln!(f, "    ${i}: {qualifier}{}", slot.ty)?;
    }
    for block in &func.blocks {
        fmt_block(f, decls, globals, block)?;
        writeln!(f)?;
    }
    write!(f, "}}")
}

fn fmt_block(
    f: &mut fmt::Formatter<'_>,
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
    block: &Block,
) -> fmt::Result {
    writeln!(f, "{}:", block.id)?;
    for inst in &block.insts {
        write!(f, "    ")?;
        fmt_inst(f, decls, globals, &inst.kind)?;
        writeln!(f)?;
    }
    write!(f, "    {}", block.term)
}

impl fmt::Display for RegId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "%{}", self.0)
    }
}

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bb{}", self.0)
    }
}

impl fmt::Display for SlotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "${}", self.0)
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Const(c) => write!(f, "{c}"),
            Value::Reg(id) => write!(f, "{id}"),
            Value::FConst(x) => write!(f, "{x:?}"),
            Value::F80Const(x) => write!(f, "{x}"),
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
        InstKind::Load { dst, slot, ty, signed } => {
            let ext = if ty.size() == 8 || ty.is_float() {
                ""
            } else if *signed {
                "sext "
            } else {
                "zext "
            };
            write!(f, "{dst} = load {ext}{ty} {slot}")
        }
        InstKind::Store { slot, val, ty } => write!(f, "store {ty} {val}, {slot}"),
        InstKind::SlotAddr { dst, slot } => write!(f, "{dst} = addr {slot}"),
        InstKind::FuncAddr { dst, func } => match decls.get(*func) {
            Some(decl) => write!(f, "{dst} = addr @{}", decl.name),
            None => write!(f, "{dst} = addr {func}"),
        },
        InstKind::GlobalAddr { dst, global } => match globals.get(*global) {
            Some(g) => write!(f, "{dst} = addr @{}", g.name),
            None => write!(f, "{dst} = addr {global}"),
        },
        InstKind::LoadPtr { dst, addr, ty, signed } => {
            let ext = if ty.size() == 8 || ty.is_float() {
                ""
            } else if *signed {
                "sext "
            } else {
                "zext "
            };
            write!(f, "{dst} = load {ext}{ty} [{addr}]")
        }
        InstKind::StorePtr { addr, val, ty } => write!(f, "store {ty} {val}, [{addr}]"),
        InstKind::Copy { dst, src, size } => write!(f, "copy {size}, [{dst}], [{src}]"),
        InstKind::VaStart { ap } => write!(f, "va_start [{ap}]"),
        InstKind::Trap => write!(f, "trap"),
        InstKind::VaArg { dst, ap, param } => write!(f, "{dst} = va_arg {param} [{ap}]"),
        InstKind::Call { dst, callee, args, varargs } => {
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
                        Callee::Direct(id, _) => write!(f, " @{}(", decls[*id].name)?,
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
                    write!(f, ")")
                }
                None => {
                    let Callee::Direct(callee, _) = callee else {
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

impl fmt::Display for Terminator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Terminator::Ret(None) => f.write_str("ret void"),
            Terminator::Ret(Some(v)) => write!(f, "ret {v}"),
            Terminator::Br(bb) => write!(f, "br {bb}"),
            Terminator::CondBr { cond, then_bb, else_bb } => {
                write!(f, "condbr {cond}, {then_bb}, {else_bb}")
            }
        }
    }
}
