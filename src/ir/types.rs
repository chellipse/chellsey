use std::fmt;

use crate::diagnostic::Span;
// The machine-type lattice, ids, signatures, and operator vocabulary are
// cross-stage (`src/types.rs`); re-exported so this module stays the one-stop
// import for IR consumers.
pub use crate::types::{
    AbiParam, AtomicOrder, AtomicRmwOp, CastKind, DataChunk, DataReloc, Effect, F80, FBinOp, FPred,
    FileAsm, FpMode, FuncDecl, FuncId, GlobalDecl, GlobalId, GlobalInit, IBinOp, IPred, IdMap,
    IdTable, InlineAsmMeta, Linkage, NarrowInt, Signature, Signedness, Type, UbFlags,
};

/// An SSA register identity (`%{n}`) within one function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegId(pub u32);

/// An IR operand: an immediate, a defined SSA register, or a float immediate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Const(i64),
    I128Const(i128),
    Reg(RegId),
    // exact in its type; at `f80` the widened value
    FConst(f64),
    F80Const(F80),
    F128Const(u128),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockId(pub u32);

/// A local's stack slot in the memory form (MIR-STR-4): an index into its
/// function's slot table. `mem2reg` later promotes unescaped slots to SSA.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
#[derive(Debug, Clone)]
pub struct Inst {
    pub kind: InstKind,
    pub span: Span,
    pub fenv_access: bool,
}

impl Inst {
    /// These operations read the rounding mode or may update exception flags.
    pub fn accesses_fenv(&self) -> bool {
        self.fenv_access
            && match self.kind {
                InstKind::FBin { .. } | InstKind::FCmp { .. } | InstKind::FNeg { .. } => true,
                InstKind::Convert { kind, .. } => kind.float_sides() != (None, None),
                _ => false,
            }
    }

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
            | InstKind::BlockAddr { dst, .. }
            | InstKind::FrameAddr { dst }
            | InstKind::GlobalAddr { dst, .. }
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
            InstKind::Store { .. }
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

// The walkers below are exhaustive over `InstKind`, so a new instruction
// must state its operands, slot, result type and effect here, once, for the
// verifier, the backend and every later pass.
impl InstKind {
    /// The operands this instruction reads, in operand order (an indirect
    /// callee before its arguments).
    pub fn uses(&self) -> impl Iterator<Item = &Value> {
        let (fixed, rest): ([Option<&Value>; 3], &[Value]) = match self {
            InstKind::IBin { lhs, rhs, .. }
            | InstKind::ICmp { lhs, rhs, .. }
            | InstKind::FBin { lhs, rhs, .. }
            | InstKind::FCmp { lhs, rhs, .. } => ([Some(lhs), Some(rhs), None], &[]),
            InstKind::Convert { val, .. }
            | InstKind::FNeg { val, .. }
            | InstKind::Store { val, .. }
            | InstKind::LoadPtr { addr: val, .. }
            | InstKind::AtomicLoad { addr: val, .. }
            | InstKind::VaStart { ap: val }
            | InstKind::VaArg { ap: val, .. }
            | InstKind::Alloca { size: val, .. }
            | InstKind::StackRestore { val } => ([Some(val), None, None], &[]),
            InstKind::StorePtr { addr, val, .. }
            | InstKind::AtomicStore { addr, val, .. }
            | InstKind::AtomicXchg { addr, val, .. }
            | InstKind::AtomicRmw { addr, val, .. } => ([Some(addr), Some(val), None], &[]),
            InstKind::AtomicCmpXchg { addr, expected, desired, .. } => {
                ([Some(addr), Some(expected), Some(desired)], &[])
            }
            InstKind::Copy { dst, src, .. } => ([Some(dst), Some(src), None], &[]),
            InstKind::Inline { arg, .. } => ([arg.as_ref(), None, None], &[]),
            InstKind::Allocation { ptr, size, .. } => ([Some(ptr), Some(size), None], &[]),
            InstKind::Load { .. }
            | InstKind::SlotAddr { .. }
            | InstKind::FuncAddr { .. }
            | InstKind::BlockAddr { .. }
            | InstKind::FrameAddr { .. }
            | InstKind::GlobalAddr { .. }
            | InstKind::SpeculationBarrier
            | InstKind::AtomicFence { .. }
            | InstKind::StackSave { .. }
            | InstKind::Trap => ([None, None, None], &[]),
            InstKind::Call { callee: Callee::Direct(..) | Callee::Symbol(..), args, .. }
            | InstKind::InlineAsm { args, .. } => ([None, None, None], args),
            InstKind::Call { callee: Callee::Indirect { ptr, .. }, args, .. } => {
                ([Some(ptr), None, None], args)
            }
        };
        fixed.into_iter().flatten().chain(rest)
    }

    /// `uses`, for rewriting operands in place.
    #[allow(dead_code)]
    pub fn uses_mut(&mut self) -> impl Iterator<Item = &mut Value> {
        let (fixed, rest): ([Option<&mut Value>; 3], &mut [Value]) = match self {
            InstKind::IBin { lhs, rhs, .. }
            | InstKind::ICmp { lhs, rhs, .. }
            | InstKind::FBin { lhs, rhs, .. }
            | InstKind::FCmp { lhs, rhs, .. } => ([Some(lhs), Some(rhs), None], &mut []),
            InstKind::Convert { val, .. }
            | InstKind::FNeg { val, .. }
            | InstKind::Store { val, .. }
            | InstKind::LoadPtr { addr: val, .. }
            | InstKind::AtomicLoad { addr: val, .. }
            | InstKind::VaStart { ap: val }
            | InstKind::VaArg { ap: val, .. }
            | InstKind::Alloca { size: val, .. }
            | InstKind::StackRestore { val } => ([Some(val), None, None], &mut []),
            InstKind::StorePtr { addr, val, .. }
            | InstKind::AtomicStore { addr, val, .. }
            | InstKind::AtomicXchg { addr, val, .. }
            | InstKind::AtomicRmw { addr, val, .. } => ([Some(addr), Some(val), None], &mut []),
            InstKind::AtomicCmpXchg { addr, expected, desired, .. } => {
                ([Some(addr), Some(expected), Some(desired)], &mut [])
            }
            InstKind::Copy { dst, src, .. } => ([Some(dst), Some(src), None], &mut []),
            InstKind::Inline { arg, .. } => ([arg.as_mut(), None, None], &mut []),
            InstKind::Allocation { ptr, size, .. } => ([Some(ptr), Some(size), None], &mut []),
            InstKind::Load { .. }
            | InstKind::SlotAddr { .. }
            | InstKind::FuncAddr { .. }
            | InstKind::BlockAddr { .. }
            | InstKind::FrameAddr { .. }
            | InstKind::GlobalAddr { .. }
            | InstKind::SpeculationBarrier
            | InstKind::AtomicFence { .. }
            | InstKind::StackSave { .. }
            | InstKind::Trap => ([None, None, None], &mut []),
            InstKind::Call { callee: Callee::Direct(..) | Callee::Symbol(..), args, .. }
            | InstKind::InlineAsm { args, .. } => ([None, None, None], args),
            InstKind::Call { callee: Callee::Indirect { ptr, .. }, args, .. } => {
                ([Some(ptr), None, None], args)
            }
        };
        fixed.into_iter().flatten().chain(rest)
    }

    /// The stack slot this instruction names directly, if any: a scalar
    /// access, or `SlotAddr` (the only way a slot's address escapes).
    pub fn slot(&self) -> Option<SlotId> {
        match self {
            InstKind::Load { slot, .. }
            | InstKind::Store { slot, .. }
            | InstKind::SlotAddr { slot, .. } => Some(*slot),
            InstKind::IBin { .. }
            | InstKind::ICmp { .. }
            | InstKind::FBin { .. }
            | InstKind::FCmp { .. }
            | InstKind::FNeg { .. }
            | InstKind::Convert { .. }
            | InstKind::FuncAddr { .. }
            | InstKind::BlockAddr { .. }
            | InstKind::FrameAddr { .. }
            | InstKind::GlobalAddr { .. }
            | InstKind::LoadPtr { .. }
            | InstKind::StorePtr { .. }
            | InstKind::AtomicLoad { .. }
            | InstKind::AtomicStore { .. }
            | InstKind::AtomicXchg { .. }
            | InstKind::AtomicCmpXchg { .. }
            | InstKind::AtomicRmw { .. }
            | InstKind::SpeculationBarrier
            | InstKind::AtomicFence { .. }
            | InstKind::Copy { .. }
            | InstKind::VaStart { .. }
            | InstKind::VaArg { .. }
            | InstKind::Inline { .. }
            | InstKind::Allocation { .. }
            | InstKind::Alloca { .. }
            | InstKind::StackSave { .. }
            | InstKind::StackRestore { .. }
            | InstKind::Trap
            | InstKind::InlineAsm { .. }
            | InstKind::Call { .. } => None,
        }
    }

    /// `slot`, for renumbering slots in place.
    #[allow(dead_code)] // first non-test consumer: mem2reg (B3)
    pub fn slot_mut(&mut self) -> Option<&mut SlotId> {
        match self {
            InstKind::Load { slot, .. }
            | InstKind::Store { slot, .. }
            | InstKind::SlotAddr { slot, .. } => Some(slot),
            InstKind::IBin { .. }
            | InstKind::ICmp { .. }
            | InstKind::FBin { .. }
            | InstKind::FCmp { .. }
            | InstKind::FNeg { .. }
            | InstKind::Convert { .. }
            | InstKind::FuncAddr { .. }
            | InstKind::BlockAddr { .. }
            | InstKind::FrameAddr { .. }
            | InstKind::GlobalAddr { .. }
            | InstKind::LoadPtr { .. }
            | InstKind::StorePtr { .. }
            | InstKind::AtomicLoad { .. }
            | InstKind::AtomicStore { .. }
            | InstKind::AtomicXchg { .. }
            | InstKind::AtomicCmpXchg { .. }
            | InstKind::AtomicRmw { .. }
            | InstKind::SpeculationBarrier
            | InstKind::AtomicFence { .. }
            | InstKind::Copy { .. }
            | InstKind::VaStart { .. }
            | InstKind::VaArg { .. }
            | InstKind::Inline { .. }
            | InstKind::Allocation { .. }
            | InstKind::Alloca { .. }
            | InstKind::StackSave { .. }
            | InstKind::StackRestore { .. }
            | InstKind::Trap
            | InstKind::InlineAsm { .. }
            | InstKind::Call { .. } => None,
        }
    }

    /// The register this instruction defines (`Inst::dst`), for renaming it.
    #[allow(dead_code)] // first non-test consumer: mem2reg (B3)
    pub fn dst_mut(&mut self) -> Option<&mut RegId> {
        match self {
            InstKind::IBin { dst, .. }
            | InstKind::ICmp { dst, .. }
            | InstKind::FBin { dst, .. }
            | InstKind::FCmp { dst, .. }
            | InstKind::FNeg { dst, .. }
            | InstKind::Convert { dst, .. }
            | InstKind::Load { dst, .. }
            | InstKind::SlotAddr { dst, .. }
            | InstKind::FuncAddr { dst, .. }
            | InstKind::BlockAddr { dst, .. }
            | InstKind::FrameAddr { dst }
            | InstKind::GlobalAddr { dst, .. }
            | InstKind::LoadPtr { dst, .. }
            | InstKind::AtomicLoad { dst, .. }
            | InstKind::AtomicXchg { dst, .. }
            | InstKind::AtomicCmpXchg { dst, .. }
            | InstKind::VaArg { dst, .. }
            | InstKind::Inline { dst, .. }
            | InstKind::Allocation { dst, .. }
            | InstKind::Alloca { dst, .. }
            | InstKind::StackSave { dst } => Some(dst),
            InstKind::Call { dst, .. } | InstKind::AtomicRmw { dst, .. } => dst.as_mut(),
            InstKind::Store { .. }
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

    /// The machine type of the register this instruction defines, present
    /// exactly when `Inst::dst` is: the operation's result type. A 0/1
    /// comparison is an `i32` (C's `int`); a conversion yields its target,
    /// whose integer side is the canonical 64-bit form (`i64`); an address,
    /// and an aggregate call result or `va_arg` (which travel as their
    /// storage's address), are `ptr`.
    pub fn dst_type(&self) -> Option<Type> {
        let agg_as_ptr = |ty: Type| if ty.is_agg() { Type::Ptr } else { ty };
        match self {
            InstKind::IBin { ty, .. }
            | InstKind::FBin { ty, .. }
            | InstKind::FNeg { ty, .. }
            | InstKind::Load { ty, .. }
            | InstKind::LoadPtr { ty, .. }
            | InstKind::AtomicLoad { ty, .. }
            | InstKind::AtomicXchg { ty, .. }
            | InstKind::AtomicCmpXchg { ty, .. } => Some(*ty),
            InstKind::AtomicRmw { dst: Some(_), ty, .. } => Some(*ty),
            InstKind::AtomicRmw { dst: None, .. } => None,
            InstKind::ICmp { .. } | InstKind::FCmp { .. } => Some(Type::I32),
            InstKind::Convert { kind, .. } => Some(match kind {
                CastKind::Sext8 | CastKind::Zext8 => Type::I8,
                CastKind::Sext16 | CastKind::Zext16 => Type::I16,
                CastKind::Sext32 | CastKind::Zext32 => Type::I32,
                CastKind::Sext64To128 | CastKind::Zext64To128 => Type::I128,
                CastKind::Trunc128To64 | CastKind::FToSI(_) | CastKind::FToUI(_) => Type::I64,
                CastKind::SIToF(to)
                | CastKind::UIToF(to)
                | CastKind::FExt(_, to)
                | CastKind::FTrunc(_, to) => *to,
            }),
            InstKind::SlotAddr { .. }
            | InstKind::FuncAddr { .. }
            | InstKind::BlockAddr { .. }
            | InstKind::FrameAddr { .. }
            | InstKind::GlobalAddr { .. }
            | InstKind::Alloca { .. }
            | InstKind::Allocation { .. }
            | InstKind::StackSave { .. } => Some(Type::Ptr),
            InstKind::Call { dst: None, .. } => None,
            InstKind::Call { dst: Some(_), callee, .. } => {
                let (Callee::Direct(_, sig)
                | Callee::Symbol(_, sig)
                | Callee::Indirect { sig, .. }) = callee;
                sig.ret.map(|ret| agg_as_ptr(ret.ty()))
            }
            InstKind::VaArg { param, .. } => Some(agg_as_ptr(param.ty())),
            InstKind::Inline { op, .. } => Some(op.ty()),
            InstKind::Store { .. }
            | InstKind::StorePtr { .. }
            | InstKind::AtomicStore { .. }
            | InstKind::SpeculationBarrier
            | InstKind::AtomicFence { .. }
            | InstKind::Copy { .. }
            | InstKind::VaStart { .. }
            | InstKind::StackRestore { .. }
            | InstKind::Trap
            | InstKind::InlineAsm { .. } => None,
        }
    }

    /// The instruction's effect class. Signaling comparisons can raise
    /// FE_INVALID even if the result is unused.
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
            | InstKind::SlotAddr { .. }
            | InstKind::FuncAddr { .. }
            | InstKind::BlockAddr { .. }
            | InstKind::FrameAddr { .. }
            | InstKind::Inline { .. }
            | InstKind::Allocation { .. }
            | InstKind::GlobalAddr { .. } => Effect::Pure,
            InstKind::Load { .. } | InstKind::LoadPtr { .. } => Effect::Read,
            // `copy` reads `src` as well, but the write is what orders it
            InstKind::Store { .. }
            | InstKind::StorePtr { .. }
            | InstKind::Copy { .. }
            | InstKind::VaStart { .. } => Effect::Write,
            // the stack operations move the stack pointer: nothing may be
            // removed or reordered across them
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

#[derive(Debug, Clone)]
pub enum InstKind {
    Allocation {
        dst: RegId,
        ptr: Value,
        size: Value,
    },
    Inline {
        dst: RegId,
        op: crate::types::InlineOp,
        arg: Option<Value>,
    },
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
    FrameAddr {
        dst: RegId,
    },
    FuncAddr {
        dst: RegId,
        func: FuncId,
    },
    BlockAddr {
        dst: RegId,
        block: BlockId,
    },
    // `%dst = addr @global` — the address of a static-storage object or string
    // literal in `Program.globals`.
    GlobalAddr {
        dst: RegId,
        global: GlobalId,
    },
    // `%dst = load [volatile] [sext|zext] <ty> [addr]` — a pointer read, with
    // the same access-width and canonical-extension semantics as `Load`. A
    // volatile access is never removed, merged or reordered against another.
    LoadPtr {
        dst: RegId,
        addr: Value,
        ty: Type,
        signed: bool,
        volatile: bool,
    },
    // `store [volatile] <ty> val, [addr]` — a write through a pointer value.
    StorePtr {
        addr: Value,
        val: Value,
        ty: Type,
        volatile: bool,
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
        forward_varargs: bool,
    },
    // `va_start [ap]` / `%dst = va_arg <ty> [ap]` — the backend owns the
    // `va_list` tag's layout and the register save area it points into
    VaStart {
        ap: Value,
    },
    // `trap` — `__builtin_unreachable`/`__builtin_trap` (ud2)
    Trap,
    InlineAsm {
        asm: Box<InlineAsmMeta>,
        args: Vec<Value>,
    },
    // Atomic 1/2/4/8-byte scalar memory operations and fences.
    AtomicLoad {
        dst: RegId,
        addr: Value,
        ty: Type,
        signed: bool,
        order: AtomicOrder,
    },
    AtomicStore {
        addr: Value,
        val: Value,
        ty: Type,
        order: AtomicOrder,
    },
    AtomicXchg {
        dst: RegId,
        addr: Value,
        val: Value,
        ty: Type,
        signed: bool,
        order: AtomicOrder,
    },
    AtomicCmpXchg {
        dst: RegId,
        addr: Value,
        expected: Value,
        desired: Value,
        ty: Type,
        signed: bool,
        success: AtomicOrder,
        failure: AtomicOrder,
    },
    AtomicRmw {
        dst: Option<RegId>,
        op: AtomicRmwOp,
        addr: Value,
        val: Value,
        ty: Type,
        signed: bool,
        order: AtomicOrder,
    },
    SpeculationBarrier,
    AtomicFence {
        order: AtomicOrder,
        signal: bool,
    },
    VaArg {
        dst: RegId,
        ap: Value,
        param: AbiParam,
    },
    // `%dst = alloca size, align` — `size` bytes of fresh stack memory at
    // `align` (a power of two), below everything allocated before. It lives
    // until a `stackrestore` to a value saved before it, or the return.
    Alloca {
        dst: RegId,
        size: Value,
        align: u32,
    },
    // `%dst = stacksave` / `stackrestore val` — the stack pointer, read for
    // a later restore, which frees every `alloca` made since
    StackSave {
        dst: RegId,
    },
    StackRestore {
        val: Value,
    },
}

/// What a `Call` invokes: a declared function, or the function a pointer
/// value addresses, called with the signature it carries. A direct
/// callee's signature is the one its arguments were checked against at
/// the call site.
#[derive(Debug, Clone)]
pub enum Callee {
    Direct(FuncId, Signature),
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

/// One CFG edge: the successor block and the values it passes to that
/// block's parameters, one per parameter in order. The edge assigns them
/// all at once (a parallel copy): every argument is read before any
/// parameter is written, so `br bb1(%b, %a)` into `bb1(%a, %b)` swaps.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockCall {
    pub block: BlockId,
    pub args: Vec<Value>,
}

impl BlockCall {
    pub fn new(block: BlockId) -> Self {
        Self { block, args: Vec::new() }
    }
}

/// A basic block's exit. Its successors are reached only through `edges`,
/// so adding a terminator variant teaches every CFG walk at once.
#[derive(Debug, Clone)]
pub enum Terminator {
    Ret(Option<Value>),
    Unreachable,
    Br(BlockCall),
    CondBr {
        cond: Value,
        then_bb: BlockCall,
        else_bb: BlockCall,
    },
    // `cases` holds inclusive `(lo, hi, edge)` ranges in the discriminant's
    // promoted type (`hi == lo` for a plain case); ranges do not overlap
    // under the signed/unsigned order `signed` selects. Strategy (linear
    // chain, search tree, jump table) is the backend's choice.
    Switch {
        scrut: Value,
        ty: Type,
        signed: bool,
        cases: Vec<(i128, i128, BlockCall)>,
        default: BlockCall,
    },
    IndirectBr {
        target: Value,
        targets: Vec<BlockCall>,
    },
    AsmGoto {
        asm: Box<InlineAsmMeta>,
        args: Vec<Value>,
        fallthrough: BlockCall,
        targets: Vec<BlockCall>,
        span: Span,
    },
}

impl Terminator {
    pub fn br(block: BlockId) -> Self {
        Terminator::Br(BlockCall::new(block))
    }

    pub fn cond_br(cond: Value, then_bb: BlockId, else_bb: BlockId) -> Self {
        Terminator::CondBr {
            cond,
            then_bb: BlockCall::new(then_bb),
            else_bb: BlockCall::new(else_bb),
        }
    }

    /// The edge (in `edges` order) a switch takes for a discriminant
    /// value: the case whose range holds it under the switch's signed or
    /// unsigned order, else the default. `None` for other terminators.
    pub fn switch_edge(&self, value: i128) -> Option<usize> {
        let Terminator::Switch { ty, signed, cases, .. } = self else {
            return None;
        };
        let key = |v: i128| {
            if *ty == Type::I128 {
                if *signed {
                    (v as u128) ^ (1u128 << 127)
                } else {
                    v as u128
                }
            } else if *signed {
                (i128::from(v as i64) as u128) ^ (1u128 << 127)
            } else {
                u128::from(v as u64)
            }
        };
        let v = key(value);
        let hit = cases
            .iter()
            .position(|&(lo, hi, _)| key(lo) <= v && v <= key(hi));
        Some(hit.unwrap_or(cases.len()))
    }

    // The edges leaving the block, in successor order (a switch's cases in
    // order, then its default): the one enumeration of a block's successors.
    pub fn edges(&self) -> impl Iterator<Item = &BlockCall> {
        let (fixed, cases, targets, default): (
            [Option<&BlockCall>; 2],
            &[(i128, i128, BlockCall)],
            &[BlockCall],
            Option<&BlockCall>,
        ) = match self {
            Terminator::Ret(_) | Terminator::Unreachable => ([None, None], &[], &[], None),
            Terminator::Br(edge) => ([Some(edge), None], &[], &[], None),
            Terminator::CondBr { then_bb, else_bb, .. } => {
                ([Some(then_bb), Some(else_bb)], &[], &[], None)
            }
            Terminator::Switch { cases, default, .. } => ([None, None], cases, &[], Some(default)),
            Terminator::IndirectBr { targets, .. } => ([None, None], &[], targets, None),
            Terminator::AsmGoto { fallthrough, targets, .. } => {
                ([Some(fallthrough), None], &[], targets, None)
            }
        };
        fixed
            .into_iter()
            .flatten()
            .chain(cases.iter().map(|(_, _, edge)| edge))
            .chain(targets)
            .chain(default)
    }

    #[allow(dead_code)]
    pub fn edges_mut(&mut self) -> impl Iterator<Item = &mut BlockCall> {
        let (fixed, cases, targets, default): (
            [Option<&mut BlockCall>; 2],
            &mut [(i128, i128, BlockCall)],
            &mut [BlockCall],
            Option<&mut BlockCall>,
        ) = match self {
            Terminator::Ret(_) | Terminator::Unreachable => ([None, None], &mut [], &mut [], None),
            Terminator::Br(edge) => ([Some(edge), None], &mut [], &mut [], None),
            Terminator::CondBr { then_bb, else_bb, .. } => {
                ([Some(then_bb), Some(else_bb)], &mut [], &mut [], None)
            }
            Terminator::Switch { cases, default, .. } => {
                ([None, None], cases, &mut [], Some(default))
            }
            Terminator::IndirectBr { targets, .. } => ([None, None], &mut [], targets, None),
            Terminator::AsmGoto { fallthrough, targets, .. } => {
                ([Some(fallthrough), None], &mut [], targets, None)
            }
        };
        fixed
            .into_iter()
            .flatten()
            .chain(cases.iter_mut().map(|(_, _, edge)| edge))
            .chain(targets)
            .chain(default)
    }

    // The values the terminator reads: its own operand (returned value,
    // branch condition or switch discriminant), then every edge's arguments.
    pub fn uses(&self) -> impl Iterator<Item = &Value> {
        let (own, extra): (Option<&Value>, &[Value]) = match self {
            Terminator::Ret(v) => (v.as_ref(), &[]),
            Terminator::Br(_) | Terminator::Unreachable => (None, &[]),
            Terminator::CondBr { cond, .. }
            | Terminator::Switch { scrut: cond, .. }
            | Terminator::IndirectBr { target: cond, .. } => (Some(cond), &[]),
            Terminator::AsmGoto { args, .. } => (None, args),
        };
        own.into_iter()
            .chain(extra)
            .chain(self.edges().flat_map(|edge| &edge.args))
    }

    #[allow(dead_code)]
    pub fn uses_mut(&mut self) -> impl Iterator<Item = &mut Value> {
        // Allocation-free, like `edges_mut`: the terminator's own operand
        // first, then every edge's arguments in edge order. Each arm borrows
        // disjoint fields apart.
        let (own, extra, fixed, cases, targets, default): (
            Option<&mut Value>,
            &mut [Value],
            [Option<&mut BlockCall>; 2],
            &mut [(i128, i128, BlockCall)],
            &mut [BlockCall],
            Option<&mut BlockCall>,
        ) = match self {
            Terminator::Ret(v) => (v.as_mut(), &mut [], [None, None], &mut [], &mut [], None),
            Terminator::Unreachable => (None, &mut [], [None, None], &mut [], &mut [], None),
            Terminator::Br(edge) => (None, &mut [], [Some(edge), None], &mut [], &mut [], None),
            Terminator::CondBr { cond, then_bb, else_bb } => (
                Some(cond),
                &mut [],
                [Some(then_bb), Some(else_bb)],
                &mut [],
                &mut [],
                None,
            ),
            Terminator::Switch { scrut, cases, default, .. } => (
                Some(scrut),
                &mut [],
                [None, None],
                cases,
                &mut [],
                Some(default),
            ),
            Terminator::IndirectBr { target, targets } => {
                (Some(target), &mut [], [None, None], &mut [], targets, None)
            }
            Terminator::AsmGoto { args, fallthrough, targets, .. } => (
                None,
                args,
                [Some(fallthrough), None],
                &mut [],
                targets,
                None,
            ),
        };
        own.into_iter()
            .chain(extra)
            .chain(fixed.into_iter().flatten().flat_map(|edge| &mut edge.args))
            .chain(cases.iter_mut().flat_map(|(_, _, edge)| &mut edge.args))
            .chain(targets.iter_mut().flat_map(|edge| &mut edge.args))
            .chain(default.into_iter().flat_map(|edge| &mut edge.args))
    }
}

/// A block parameter: a register of scalar type `ty` (never `f80`, `void`
/// or an aggregate) defined on entry to its block by the matching argument
/// of whichever edge entered it. The SSA form's join; the entry block has
/// none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockParam {
    pub reg: RegId,
    pub ty: Type,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub id: BlockId,
    pub params: Vec<BlockParam>,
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
    pub label_blocks: Vec<(crate::types::LabelId, BlockId)>,
    // the definition's body, for function-level diagnostics (e.g. frame size)
    pub span: Span,
}

impl Function {
    pub fn is_addr_taken(&self, block: BlockId) -> bool {
        self.label_blocks.iter().any(|&(_, b)| b == block)
    }
    /// Whether this function directly calls a declaration marked returns_twice.
    pub fn calls_returns_twice(&self, decls: &IdTable<FuncId, FuncDecl>) -> bool {
        self.blocks
            .iter()
            .flat_map(|block| &block.insts)
            .any(|inst| {
                matches!(&inst.kind, InstKind::Call { callee: Callee::Direct(id, _) | Callee::Symbol(id, _), .. }
                if decls.get(*id).is_some_and(|decl| decl.returns_twice))
            })
    }
}

#[derive(Debug)]
pub struct Program {
    pub decls: IdTable<FuncId, FuncDecl>,
    pub globals: IdTable<GlobalId, GlobalDecl>,
    pub funcs: Vec<Function>,
    pub file_asm: Vec<FileAsm>,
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
    write!(f, "{}", block.id)?;
    if !block.params.is_empty() {
        f.write_str("(")?;
        for (i, p) in block.params.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{}: {}", p.reg, p.ty)?;
        }
        f.write_str(")")?;
    }
    writeln!(f, ":")?;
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
            Value::I128Const(c) => write!(f, "{c}i128"),
            Value::Reg(id) => write!(f, "{id}"),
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
        InstKind::Load { dst, slot, ty, signed } => {
            let ext = if ty.size() >= 8 || ty.is_float() {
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
        InstKind::FrameAddr { dst } => write!(f, "{dst} = frame_addr"),
        InstKind::FuncAddr { dst, func } => match decls.get(*func) {
            Some(decl) => write!(f, "{dst} = addr @{}", decl.name),
            None => write!(f, "{dst} = addr {func}"),
        },
        InstKind::BlockAddr { dst, block } => write!(f, "{dst} = addr {block}"),
        InstKind::GlobalAddr { dst, global } => match globals.get(*global) {
            Some(g) => write!(f, "{dst} = addr @{}", g.name),
            None => write!(f, "{dst} = addr {global}"),
        },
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
        InstKind::Copy { dst, src, size } => write!(f, "copy {size}, [{dst}], [{src}]"),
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

// `bb3`, or `bb3(%1, 0)` with arguments
impl fmt::Display for BlockCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.block)?;
        if self.args.is_empty() {
            return Ok(());
        }
        f.write_str("(")?;
        for (i, arg) in self.args.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{arg}")?;
        }
        f.write_str(")")
    }
}

impl fmt::Display for Terminator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Terminator::Ret(None) => f.write_str("ret void"),
            Terminator::Unreachable => f.write_str("unreachable"),
            Terminator::Ret(Some(v)) => write!(f, "ret {v}"),
            Terminator::Br(bb) => write!(f, "br {bb}"),
            Terminator::CondBr { cond, then_bb, else_bb } => {
                write!(f, "condbr {cond}, {then_bb}, {else_bb}")
            }
            Terminator::Switch { scrut, ty, signed, cases, default } => {
                let sign = if *signed { "s" } else { "u" };
                write!(f, "switch {sign}{ty} {scrut}, default {default}")?;
                for (lo, hi, edge) in cases {
                    if lo == hi {
                        write!(f, ", {lo} -> {edge}")?;
                    } else {
                        write!(f, ", {lo}..{hi} -> {edge}")?;
                    }
                }
                Ok(())
            }
            Terminator::IndirectBr { target, targets } => {
                write!(f, "indirectbr {target} [")?;
                for (i, edge) in targets.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{edge}")?;
                }
                f.write_str("]")
            }
            Terminator::AsmGoto { asm, fallthrough, targets, .. } => {
                write!(f, "asm_goto {:?} fall {fallthrough} [", asm.template)?;
                for (i, edge) in targets.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{edge}")?;
                }
                f.write_str("]")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(n: u32) -> Value {
        Value::Reg(RegId(n))
    }

    fn targets(term: &Terminator) -> Vec<BlockId> {
        term.edges().map(|e| e.block).collect()
    }

    #[test]
    fn terminator_edges_and_uses() {
        let ret = Terminator::Ret(Some(reg(4)));
        assert_eq!(targets(&ret), vec![]);
        assert_eq!(ret.uses().collect::<Vec<_>>(), vec![&reg(4)]);
        assert_eq!(Terminator::Ret(None).uses().count(), 0);

        let br = Terminator::br(BlockId(3));
        assert_eq!(targets(&br), vec![BlockId(3)]);
        assert_eq!(br.uses().count(), 0);
        assert_eq!(br.to_string(), "br bb3");

        let cond = Terminator::cond_br(reg(1), BlockId(2), BlockId(5));
        assert_eq!(targets(&cond), vec![BlockId(2), BlockId(5)]);
        assert_eq!(cond.uses().collect::<Vec<_>>(), vec![&reg(1)]);
        assert_eq!(cond.to_string(), "condbr %1, bb2, bb5");

        // a switch enumerates its case edges in order, then the default,
        // and reads only its discriminant (plus any edge arguments)
        let mut switch = Terminator::Switch {
            scrut: reg(2),
            ty: Type::I32,
            signed: true,
            cases: vec![
                (0, 0, BlockCall::new(BlockId(3))),
                (1, 3, BlockCall { block: BlockId(4), args: vec![reg(9)] }),
            ],
            default: BlockCall::new(BlockId(5)),
        };
        assert_eq!(targets(&switch), vec![BlockId(3), BlockId(4), BlockId(5)]);
        assert_eq!(
            switch.uses().copied().collect::<Vec<_>>(),
            vec![reg(2), reg(9)]
        );
        assert_eq!(
            switch.to_string(),
            "switch si32 %2, default bb5, 0 -> bb3, 1..3 -> bb4(%9)"
        );
        for v in switch.uses_mut() {
            *v = Value::Const(7);
        }
        assert_eq!(
            switch.to_string(),
            "switch si32 7, default bb5, 0 -> bb3, 1..3 -> bb4(7)"
        );
        switch.edges_mut().for_each(|edge| edge.block = BlockId(6));
        assert_eq!(targets(&switch), vec![BlockId(6), BlockId(6), BlockId(6)]);

        // edge arguments are uses too, after the terminator's own operand
        let mut cond = Terminator::CondBr {
            cond: reg(1),
            then_bb: BlockCall { block: BlockId(2), args: vec![reg(7)] },
            else_bb: BlockCall { block: BlockId(5), args: vec![Value::Const(0), reg(8)] },
        };
        let uses: Vec<_> = cond.uses().copied().collect();
        assert_eq!(uses, vec![reg(1), reg(7), Value::Const(0), reg(8)]);
        assert_eq!(cond.to_string(), "condbr %1, bb2(%7), bb5(0, %8)");
        for v in cond.uses_mut() {
            *v = Value::Const(9);
        }
        for edge in cond.edges_mut() {
            edge.block = BlockId(6);
        }
        assert_eq!(cond.to_string(), "condbr 9, bb6(9), bb6(9, 9)");
    }

    #[test]
    fn instruction_uses_in_operand_order() {
        let store =
            InstKind::StorePtr { addr: reg(1), val: reg(2), ty: Type::I32, volatile: false };
        assert_eq!(store.uses().collect::<Vec<_>>(), vec![&reg(1), &reg(2)]);
        assert_eq!(store.dst_type(), None);
        assert_eq!(store.effect(), Effect::Write);

        let load = InstKind::Load { dst: RegId(0), slot: SlotId(3), ty: Type::I16, signed: true };
        assert_eq!(load.uses().count(), 0);
        assert_eq!(load.slot(), Some(SlotId(3)));
        assert_eq!(load.effect(), Effect::Read);

        let sig = Signature { params: vec![AbiParam::i64()], ret: None, variadic: false };
        let mut call = InstKind::Call {
            dst: None,
            callee: Callee::Indirect { ptr: reg(5), sig },
            args: vec![reg(6)],
            varargs: vec![],
            forward_varargs: false,
        };
        assert_eq!(call.uses().collect::<Vec<_>>(), vec![&reg(5), &reg(6)]);
        assert_eq!(call.slot(), None);
        assert_eq!(call.dst_type(), None);
        assert_eq!(call.effect(), Effect::Opaque);
        for v in call.uses_mut() {
            *v = Value::Const(0);
        }
        assert!(call.uses().all(|v| *v == Value::Const(0)));
    }

    #[test]
    fn result_types_and_effects() {
        let ibin = |op| InstKind::IBin {
            dst: RegId(0),
            op,
            lhs: reg(1),
            rhs: reg(2),
            ty: Type::I32,
            flags: UbFlags::default(),
        };
        assert_eq!(ibin(IBinOp::Add).dst_type(), Some(Type::I32));
        assert_eq!(ibin(IBinOp::Add).effect(), Effect::Pure);
        for op in [IBinOp::SDiv, IBinOp::UDiv, IBinOp::SRem, IBinOp::URem] {
            assert_eq!(ibin(op).effect(), Effect::MayTrap);
        }

        let icmp = InstKind::ICmp {
            dst: RegId(0),
            pred: IPred::Eq,
            lhs: reg(1),
            rhs: reg(2),
            ty: Type::I64,
        };
        assert_eq!(icmp.dst_type(), Some(Type::I32));

        let convert = |kind| InstKind::Convert { dst: RegId(0), kind, val: reg(1) };
        assert_eq!(convert(CastKind::Zext8).dst_type(), Some(Type::I8));
        assert_eq!(convert(CastKind::Sext32).dst_type(), Some(Type::I32));
        assert_eq!(
            convert(CastKind::FToSI(Type::F64)).dst_type(),
            Some(Type::I64)
        );
        assert_eq!(
            convert(CastKind::FExt(Type::F64, Type::F80)).dst_type(),
            Some(Type::F80)
        );

        let addr = InstKind::SlotAddr { dst: RegId(0), slot: SlotId(1) };
        assert_eq!(addr.dst_type(), Some(Type::Ptr));
        assert_eq!(addr.slot(), Some(SlotId(1)));

        // an aggregate result is the address of its storage
        let agg = AbiParam::agg(24, 8, crate::types::AggBytes::NONE);
        let sig = Signature { params: vec![], ret: Some(agg), variadic: false };
        let call = InstKind::Call {
            dst: Some(RegId(0)),
            callee: Callee::Indirect { ptr: reg(1), sig },
            args: vec![],
            varargs: vec![],
            forward_varargs: false,
        };
        assert_eq!(call.dst_type(), Some(Type::Ptr));
        let va = InstKind::VaArg {
            dst: RegId(0),
            ap: reg(1),
            param: AbiParam::agg(16, 8, crate::types::AggBytes::NONE),
        };
        assert_eq!(va.dst_type(), Some(Type::Ptr));
        assert_eq!(va.effect(), Effect::Opaque);
    }
}
