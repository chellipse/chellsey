use std::fmt;

use crate::diagnostic::Span;
// The machine-type lattice, ids, signatures, and operator vocabulary are
// cross-stage (`src/types.rs`); re-exported so this module stays the one-stop
// import for IR consumers.
pub use crate::types::{
    AbiParam, CastKind, FBinOp, FPred, FpMode, FuncDecl, FuncId, IBinOp, IPred, IdMap, IdTable,
    NarrowInt, Signature, Signedness, Type, UbFlags,
};

/// An SSA register identity (`%{n}`) within one function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegId(pub u32);

/// An IR operand: an immediate, a defined SSA register, or a float immediate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Const(i64),
    Reg(RegId),
    FConst(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockId(pub u32);

/// A local's stack slot in the memory form (MIR-STR-4): an index into its
/// function's slot table. `mem2reg` later promotes unescaped slots to SSA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotId(pub u32);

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
            | InstKind::LoadPtr { dst, .. } => Some(*dst),
            InstKind::Call { dst, .. } => *dst,
            InstKind::Store { .. } | InstKind::StorePtr { .. } | InstKind::Copy { .. } => None,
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
    // A `void` call defines no register.
    Call {
        dst: Option<RegId>,
        callee: Callee,
        args: Vec<Value>,
    },
}

/// What a `Call` invokes: a declared function, or the function a pointer
/// value addresses, called with the signature it carries.
#[derive(Debug)]
pub enum Callee {
    Direct(FuncId),
    Indirect { ptr: Value, sig: Signature },
}

impl Callee {
    /// The signature this call passes arguments by, if its declaration exists.
    pub fn sig<'a>(&'a self, decls: &'a IdTable<FuncId, FuncDecl>) -> Option<&'a Signature> {
        match self {
            Callee::Direct(id) => decls.get(*id).map(|d| &d.sig),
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
    pub slots: Vec<Type>,
    pub blocks: Vec<Block>,
    // the definition's body, for function-level diagnostics (e.g. frame size)
    pub span: Span,
}

/// A file-scope datum (global / string literal). Populated by ME-11; defined
/// here so `Program`'s shape is final.
#[derive(Debug)]
#[allow(dead_code)]
pub struct DataItem {
    pub name: String,
    pub bytes: Vec<u8>,
    pub align: usize,
    pub readonly: bool,
}

#[derive(Debug)]
pub struct Program {
    pub decls: IdTable<FuncId, FuncDecl>,
    pub funcs: Vec<Function>,
    pub data: Vec<DataItem>,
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
        if printed_decl && !self.funcs.is_empty() {
            writeln!(f)?;
        }
        for func in &self.funcs {
            fmt_func(f, &self.decls, func)?;
            writeln!(f)?;
        }
        Ok(())
    }
}

fn fmt_func(
    f: &mut fmt::Formatter<'_>,
    decls: &IdTable<FuncId, FuncDecl>,
    func: &Function,
) -> fmt::Result {
    match decls.get(func.id) {
        Some(decl) => writeln!(f, "fn @{}{} {{", decl.name, decl.sig)?,
        None => writeln!(f, "fn {} {{", func.id)?,
    }
    for (i, ty) in func.slots.iter().enumerate() {
        writeln!(f, "    ${i}: {ty}")?;
    }
    for block in &func.blocks {
        fmt_block(f, decls, block)?;
        writeln!(f)?;
    }
    write!(f, "}}")
}

fn fmt_block(
    f: &mut fmt::Formatter<'_>,
    decls: &IdTable<FuncId, FuncDecl>,
    block: &Block,
) -> fmt::Result {
    writeln!(f, "{}:", block.id)?;
    for inst in &block.insts {
        write!(f, "    ")?;
        fmt_inst(f, decls, &inst.kind)?;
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
        }
    }
}

fn fmt_inst(
    f: &mut fmt::Formatter<'_>,
    decls: &IdTable<FuncId, FuncDecl>,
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
        InstKind::Call { dst, callee, args } => {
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
                        Callee::Direct(id) => write!(f, " @{}(", decls[*id].name)?,
                        Callee::Indirect { ptr, .. } => write!(f, " [{ptr}](")?,
                    }
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        if let Some(param) = sig.params.get(i) {
                            write!(f, "{param} {a}")?;
                        } else {
                            write!(f, "{a}")?;
                        }
                    }
                    write!(f, ")")
                }
                None => {
                    let Callee::Direct(callee) = callee else {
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
