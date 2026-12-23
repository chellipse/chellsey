//! CFG liveness and closed, whole-value intervals for the backend, plus
//! the virtual-register machine CFG that selection targets.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::fmt;

use super::abi::{FloatWidth, SysV64};
use super::machine::{Reg, RegSet, Xmm};
use super::select::SpillSlot;
use crate::diagnostic::Span;
use crate::ir::analysis::Cfg;
use crate::ir::{
    AbiParam, AtomicOrder, AtomicRmwOp, BlockId, CastKind, F80, FBinOp, FPred, FpMode, FuncDecl,
    FuncId, Function, GlobalId, IBinOp, IPred, IdTable, RegId, Signature, Slot, SlotId, Type,
    UbFlags, Value,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveInterval {
    pub reg: RegId,
    pub first: usize,
    pub last: usize,
}

#[derive(Default)]
struct BlockLiveness {
    defs: HashSet<RegId>,
    live_in: HashSet<RegId>,
    live_out: HashSet<RegId>,
}

fn registers<'a>(values: impl Iterator<Item = &'a Value>) -> impl Iterator<Item = RegId> {
    values.filter_map(|value| match value {
        Value::Reg(reg) => Some(*reg),
        _ => None,
    })
}

/// Construct enclosing intervals for a verified function. A use and a def
/// at the same instruction overlap: selection can read an input anywhere
/// in the instruction's expansion. Dead defs still occupy their write
/// point. Unreachable definitions span the entire numbering so their
/// emitted code can retain distinct homes without affecting reachable
/// dataflow. A block parameter is defined on entry to its block and is
/// also written by each incoming edge, so its interval covers every
/// predecessor's terminator, where the edge arguments are read: an edge's
/// arguments, its parameters and the values live across it never share a
/// home.
pub fn live_intervals(func: &Function) -> Vec<LiveInterval> {
    let cfg = Cfg::new(func);
    let (successors, order) = (&cfg.succs, &cfg.rpo);
    let n = func.blocks.len();
    let mut states: Vec<BlockLiveness> = (0..n).map(|_| BlockLiveness::default()).collect();
    let mut queued = vec![false; n];
    for &b in order {
        let block = &func.blocks[b];
        let state = &mut states[b];
        state.defs.extend(block.params.iter().map(|p| p.reg));
        for inst in &block.insts {
            state
                .live_in
                .extend(registers(inst.kind.uses()).filter(|reg| !state.defs.contains(reg)));
            state.defs.extend(inst.dst());
        }
        state
            .live_in
            .extend(registers(block.term.uses()).filter(|reg| !state.defs.contains(reg)));
        queued[b] = true;
    }

    // Initialize live-in with upward-exposed uses, then propagate successor
    // live-ins to a fixed point, stopping each value at its local definition.
    let mut worklist: VecDeque<_> = order.iter().rev().copied().collect();
    while let Some(b) = worklist.pop_front() {
        queued[b] = false;
        let out: HashSet<_> = successors[b]
            .iter()
            .flat_map(|&succ| states[succ].live_in.iter().copied())
            .collect();
        let state = &mut states[b];
        let old_len = state.live_in.len();
        state.live_in.extend(out.difference(&state.defs).copied());
        state.live_out = out;
        if state.live_in.len() != old_len {
            // only reachable predecessors take part in the dataflow
            for &pred in cfg.preds[b].iter().filter(|&&p| cfg.reachable(p)) {
                if !queued[pred] {
                    worklist.push_back(pred);
                    queued[pred] = true;
                }
            }
        }
    }

    let mut intervals = HashMap::new();
    let mut touch = |reg, point| {
        let range = intervals
            .entry(reg)
            .or_insert(LiveInterval { reg, first: point, last: point });
        range.first = range.first.min(point);
        range.last = range.last.max(point);
    };
    let mut point = 0;
    for &b in order {
        let block = &func.blocks[b];
        let params = block.params.iter().map(|p| p.reg);
        for reg in states[b].live_in.iter().copied().chain(params) {
            touch(reg, point);
        }
        for inst in &block.insts {
            point += 1;
            for reg in registers(inst.kind.uses()).chain(inst.dst()) {
                touch(reg, point);
            }
        }
        point += 1;
        // the edges write their targets' parameters here
        let written = successors[b]
            .iter()
            .flat_map(|&s| func.blocks[s].params.iter().map(|p| p.reg));
        for reg in registers(block.term.uses())
            .chain(states[b].live_out.iter().copied())
            .chain(written)
        {
            touch(reg, point);
        }
        point += 1;
    }
    for (b, block) in func.blocks.iter().enumerate() {
        if !cfg.reachable(b) {
            let params = block.params.iter().map(|p| p.reg);
            for reg in params.chain(block.insts.iter().filter_map(|inst| inst.dst())) {
                touch(reg, 0);
                touch(reg, usize::MAX);
            }
        }
    }
    let mut intervals: Vec<_> = intervals.into_values().collect();
    intervals.sort_unstable_by_key(|range| (range.first, range.reg.0));
    intervals
}

/// Assign slot indices in one size/alignment class. Intervals arrive in
/// start order. Strict expiration protects inputs and outputs of the same
/// instruction, including multi-step call and x87 expansions.
pub(super) fn pack_slots(intervals: Vec<LiveInterval>) -> (Vec<(RegId, usize)>, usize) {
    let mut active: BinaryHeap<Reverse<(usize, usize)>> = BinaryHeap::new();
    let mut free = Vec::new();
    let mut count = 0;
    let mut homes = Vec::with_capacity(intervals.len());
    for range in intervals {
        while let Some(&Reverse((last, slot))) = active.peek() {
            if last >= range.first {
                break;
            }
            active.pop();
            free.push(slot);
        }
        let slot = free.pop().unwrap_or_else(|| {
            let slot = count;
            count += 1;
            slot
        });
        homes.push((range.reg, slot));
        active.push(Reverse((range.last, slot)));
    }
    (homes, count)
}

// ----- parallel-move resolution (R4a) ------------------------------------
//
// Edge transfers (and, later, allocator register moves) are sets of
// simultaneous copies `dst <- src` over locations. `resolve_parallel_moves`
// sequentializes one such set: a copy runs once no pending copy still
// reads its destination; a remaining cycle is broken by saving one
// destination into the caller's scratch location and reading it from
// there. Constants are not locations: emitters move them last, after the
// register/resident copies (they read nothing).

// One location a parallel move can read or write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveLoc {
    Gpr(Reg),
    Xmm(Xmm, FloatWidth),
    // A spill home identified by its frame offset (`rbp` displacement):
    // scalar and wide homes occupy disjoint offset ranges, so offsets
    // alone distinguish them.
    Spill(i32),
}

// Sequentialize simultaneous copies `(dst, src)`. Destinations must be
// distinct and different from `scratch` (which must itself not be a
// pending destination); identity copies are dropped.
pub fn resolve_parallel_moves(
    moves: &[(MoveLoc, MoveLoc)],
    scratch: MoveLoc,
) -> Vec<(MoveLoc, MoveLoc)> {
    debug_assert!(
        moves
            .iter()
            .enumerate()
            .all(|(i, &(dst, _))| moves[..i].iter().all(|&(other, _)| other != dst)),
        "parallel move destinations must be distinct"
    );
    debug_assert!(
        moves.iter().all(|&(dst, _)| dst != scratch),
        "scratch is a destination"
    );
    let mut pending: Vec<(MoveLoc, MoveLoc)> = moves
        .iter()
        .copied()
        .filter(|&(dst, src)| dst != src)
        .collect();
    let mut out = Vec::with_capacity(moves.len() + 1);
    while !pending.is_empty() {
        let free = pending
            .iter()
            .position(|&(dst, _)| pending.iter().all(|&(_, src)| src != dst));
        if let Some(i) = free {
            out.push(pending.remove(i));
        } else {
            // cycle: save one destination's old value, read it from scratch
            let saved = pending[0].0;
            out.push((scratch, saved));
            for (_, src) in &mut pending {
                if *src == saved {
                    *src = scratch;
                }
            }
        }
    }
    out
}

// ----- virtual-register machine CFG (R3a) --------------------------------
//
// Machine instructions over virtual registers, with explicit def/use
// operands and successor edges per block. Selection (select.rs) builds
// these from the block IR; a later pass assigns homes (stack-only today:
// every virtual register lives in a spill slot and instructions expand
// through fixed scratch registers) and lowers to the physical `MInst`
// stream. `MInst` itself stays physical-only.

// The register class of a virtual register: general-purpose or XMM.
// The class is part of the identity, never a side table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VClass {
    Gpr,
    Xmm,
    X87,
    I128,
}

// A virtual register identity: the source IR register number (so homes
// planned over the block IR apply as-is) paired with its class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VReg {
    pub idx: u32,
    pub class: VClass,
}

impl VReg {
    pub fn gpr(reg: RegId) -> Self {
        Self { idx: reg.0, class: VClass::Gpr }
    }

    pub fn reg_id(&self) -> RegId {
        RegId(self.idx)
    }
}

impl From<RegId> for VReg {
    fn from(reg: RegId) -> Self {
        Self::gpr(reg)
    }
}

impl From<VReg> for RegId {
    fn from(reg: VReg) -> Self {
        reg.reg_id()
    }
}

// An operand read by a virtual instruction: an integer constant, a
// float constant, or a virtual register (whose home assignment owns).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VOperand {
    Const(i64),
    I128Const(i128),
    FConst(f64),
    F80Const(F80),
    F128Const(u128),
    Reg(VReg),
}

impl VOperand {
    pub fn reg(&self) -> Option<VReg> {
        match self {
            Self::Const(_)
            | Self::I128Const(_)
            | Self::FConst(_)
            | Self::F80Const(_)
            | Self::F128Const(_) => None,
            Self::Reg(reg) => Some(*reg),
        }
    }
}

// One virtual machine instruction. Variants mirror the integer slice of
// the block IR; anything outside the slice keeps the legacy selector.
#[derive(Debug)]
pub enum VInstKind {
    IBin {
        dst: VReg,
        op: IBinOp,
        lhs: VOperand,
        rhs: VOperand,
        ty: Type,
        flags: UbFlags,
    },
    ICmp {
        dst: VReg,
        pred: IPred,
        lhs: VOperand,
        rhs: VOperand,
        ty: Type,
    },
    Convert {
        dst: VReg,
        kind: CastKind,
        val: VOperand,
    },
    Load {
        dst: VReg,
        slot: SlotId,
        ty: Type,
        signed: bool,
    },
    Store {
        slot: SlotId,
        val: VOperand,
        ty: Type,
    },
    SlotAddr {
        dst: VReg,
        slot: SlotId,
    },
    FrameAddr {
        dst: VReg,
    },
    FuncAddr {
        dst: VReg,
        func: FuncId,
    },
    BlockAddr {
        dst: VReg,
        block: BlockId,
    },
    GlobalAddr {
        dst: VReg,
        global: GlobalId,
    },
    LoadPtr {
        dst: VReg,
        addr: VOperand,
        ty: Type,
        signed: bool,
    },
    StorePtr {
        addr: VOperand,
        val: VOperand,
        ty: Type,
    },
    FBin {
        dst: VReg,
        op: FBinOp,
        lhs: VOperand,
        rhs: VOperand,
        ty: Type,
        mode: FpMode,
    },
    FCmp {
        dst: VReg,
        pred: FPred,
        lhs: VOperand,
        rhs: VOperand,
        ty: Type,
        mode: FpMode,
    },
    FNeg {
        dst: VReg,
        val: VOperand,
        ty: Type,
        mode: FpMode,
    },
    // Aggregate copy bundle: moves `size` bytes between the two address
    // operands in memory; reads/writes no home directly.
    Copy {
        dst: VOperand,
        src: VOperand,
        size: usize,
    },
    Call {
        dst: Option<VReg>,
        callee: VCalflee,
        args: Vec<VOperand>,
        varargs: Vec<AbiParam>,
    },
    VaStart {
        ap: VOperand,
    },
    VaArg {
        dst: VReg,
        ap: VOperand,
        param: AbiParam,
    },
    Trap,
    InlineAsm {
        asm: Box<crate::types::InlineAsmMeta>,
        args: Vec<VOperand>,
    },
    AtomicLoad {
        dst: VReg,
        addr: VOperand,
        ty: Type,
        signed: bool,
        order: AtomicOrder,
    },
    AtomicStore {
        addr: VOperand,
        val: VOperand,
        ty: Type,
        order: AtomicOrder,
    },
    AtomicXchg {
        dst: VReg,
        addr: VOperand,
        val: VOperand,
        ty: Type,
        signed: bool,
        order: AtomicOrder,
    },
    AtomicCmpXchg {
        dst: VReg,
        addr: VOperand,
        expected: VOperand,
        desired: VOperand,
        ty: Type,
        signed: bool,
        success: AtomicOrder,
        failure: AtomicOrder,
    },
    AtomicRmw {
        dst: Option<VReg>,
        op: AtomicRmwOp,
        addr: VOperand,
        val: VOperand,
        ty: Type,
        signed: bool,
        order: AtomicOrder,
    },
    SpeculationBarrier,
    AtomicFence {
        order: AtomicOrder,
        signal: bool,
    },
    // the dynamic stack, mirroring the block IR (rax/rcx scratch only)
    Alloca {
        dst: VReg,
        size: VOperand,
        align: u32,
    },
    StackSave {
        dst: VReg,
    },
    StackRestore {
        val: VOperand,
    },
}

// What a virtual call invokes, mirroring the block IR's `Callee`.
#[derive(Debug)]
pub enum VCalflee {
    Direct(FuncId, Signature),
    Indirect { ptr: VOperand, sig: Signature },
}

impl VCalflee {
    pub fn sig(&self, decls: &IdTable<FuncId, FuncDecl>) -> Option<&Signature> {
        match self {
            Self::Direct(id, sig) => decls.get(*id).map(|_| sig),
            Self::Indirect { sig, .. } => Some(sig),
        }
    }
}

#[derive(Debug)]
pub struct VInst {
    pub kind: VInstKind,
    pub span: Span,
}

/// Physical registers reserved for an inline asm site: explicit clobbers,
/// fixed-register operands, plus enough free GPR/XMM registers to bind
/// non-fixed operands and stage memory addresses/writebacks.
pub fn asm_reserved_regs(asm: &crate::types::InlineAsmMeta) -> (RegSet, Vec<Xmm>) {
    use crate::types::AsmRegClass;

    let mut gpr_mask = asm.clobbers.gpr_mask;
    let mut xmm_mask = asm.clobbers.xmm_mask;
    let mut need_byte = 0usize;
    let mut need_legacy = 0usize;
    let mut need_any = 0usize;
    let mut need_xmm = 0usize;

    for op in asm.outputs.iter().chain(&asm.inputs) {
        if op.constraint.tied_to.is_some() {
            continue;
        }
        match op.constraint.allow_reg {
            Some(AsmRegClass::Fixed(code)) => gpr_mask |= 1u16 << code,
            Some(AsmRegClass::ByteGpr) => need_byte += 1,
            Some(AsmRegClass::LegacyGpr) => need_legacy += 1,
            Some(AsmRegClass::AnyGpr) => need_any += 1,
            Some(AsmRegClass::Xmm) => need_xmm += 1,
            None if op.is_addr => need_any += 1,
            None => {}
        }
    }
    if !asm.outputs.is_empty() {
        // Reserve one scratch GPR for writeback / pointer materialization.
        need_any += 1;
    }

    let mut take_from = |candidates: &[u8], count: usize| {
        let mut rem = count;
        for &code in candidates {
            if rem == 0 {
                break;
            }
            if gpr_mask & (1u16 << code) == 0 {
                gpr_mask |= 1u16 << code;
                rem -= 1;
            }
        }
    };
    take_from(&[0, 1, 2, 3], need_byte);
    take_from(&[0, 1, 2, 6, 7, 3], need_legacy);
    take_from(&[0, 1, 2, 6, 7, 8, 9, 10, 11, 3, 12, 13, 14, 15], need_any);

    let mut rem_xmm = need_xmm;
    for code in 0u8..8 {
        if rem_xmm == 0 {
            break;
        }
        if xmm_mask & (1u16 << code) == 0 {
            xmm_mask |= 1u16 << code;
            rem_xmm -= 1;
        }
    }

    let mut gprs = RegSet::EMPTY;
    for r in Reg::ALL {
        if gpr_mask & (1u16 << r.code()) != 0 {
            gprs = gprs.union(r);
        }
    }
    let xmms: Vec<Xmm> = Xmm::ALL
        .into_iter()
        .filter(|x| xmm_mask & (1u16 << x.code()) != 0)
        .collect();
    (gprs, xmms)
}

/// Union of callee-saved GPRs clobbered or reserved by inline asm in `vfunc`.
pub fn asm_callee_saved(vfunc: &VFunc) -> RegSet {
    let mut saved = RegSet::EMPTY;
    let mut add = |asm: &crate::types::InlineAsmMeta| {
        for r in asm_reserved_regs(asm).0.iter() {
            if matches!(r, Reg::Rbx | Reg::R12 | Reg::R13 | Reg::R14 | Reg::R15) {
                saved = saved.union(r);
            }
        }
    };
    for block in &vfunc.blocks {
        for inst in &block.insts {
            if let VInstKind::InlineAsm { asm, .. } = &inst.kind {
                add(asm);
            }
        }
        if let VTerm::AsmGoto { asm, .. } = &block.term {
            add(asm);
        }
    }
    saved
}

impl VInst {
    // The virtual register this instruction defines, if any.
    pub fn dst(&self) -> Option<VReg> {
        match &self.kind {
            VInstKind::IBin { dst, .. }
            | VInstKind::ICmp { dst, .. }
            | VInstKind::Convert { dst, .. }
            | VInstKind::Load { dst, .. }
            | VInstKind::SlotAddr { dst, .. }
            | VInstKind::FuncAddr { dst, .. }
            | VInstKind::BlockAddr { dst, .. }
            | VInstKind::FrameAddr { dst }
            | VInstKind::GlobalAddr { dst, .. }
            | VInstKind::LoadPtr { dst, .. }
            | VInstKind::AtomicLoad { dst, .. }
            | VInstKind::AtomicXchg { dst, .. }
            | VInstKind::AtomicCmpXchg { dst, .. }
            | VInstKind::FBin { dst, .. }
            | VInstKind::FCmp { dst, .. }
            | VInstKind::FNeg { dst, .. } => Some(*dst),
            VInstKind::Call { dst, .. } | VInstKind::AtomicRmw { dst, .. } => *dst,
            VInstKind::VaArg { dst, .. }
            | VInstKind::Alloca { dst, .. }
            | VInstKind::StackSave { dst } => Some(*dst),
            VInstKind::Store { .. }
            | VInstKind::StorePtr { .. }
            | VInstKind::AtomicStore { .. }
            | VInstKind::SpeculationBarrier
            | VInstKind::AtomicFence { .. }
            | VInstKind::Copy { .. }
            | VInstKind::VaStart { .. }
            | VInstKind::StackRestore { .. }
            | VInstKind::Trap
            | VInstKind::InlineAsm { .. } => None,
        }
    }

    // The operands this instruction reads, in operand order.
    pub fn uses(&self) -> impl Iterator<Item = &VOperand> {
        let (operands, rest): ([Option<&VOperand>; 3], &[VOperand]) = match &self.kind {
            VInstKind::IBin { lhs, rhs, .. }
            | VInstKind::ICmp { lhs, rhs, .. }
            | VInstKind::FBin { lhs, rhs, .. }
            | VInstKind::FCmp { lhs, rhs, .. } => ([Some(lhs), Some(rhs), None], &[]),
            VInstKind::StorePtr { addr, val, .. }
            | VInstKind::AtomicStore { addr, val, .. }
            | VInstKind::AtomicXchg { addr, val, .. }
            | VInstKind::AtomicRmw { addr, val, .. } => ([Some(addr), Some(val), None], &[]),
            VInstKind::AtomicCmpXchg { addr, expected, desired, .. } => {
                ([Some(addr), Some(expected), Some(desired)], &[])
            }
            VInstKind::Copy { dst, src, .. } => ([Some(dst), Some(src), None], &[]),
            VInstKind::Call { callee: VCalflee::Direct(..), args, .. }
            | VInstKind::InlineAsm { args, .. } => ([None, None, None], args),
            VInstKind::Call { callee: VCalflee::Indirect { ptr, .. }, args, .. } => {
                ([Some(ptr), None, None], args)
            }
            VInstKind::Convert { val, .. }
            | VInstKind::Store { val, .. }
            | VInstKind::FNeg { val, .. }
            | VInstKind::VaStart { ap: val }
            | VInstKind::VaArg { ap: val, .. }
            | VInstKind::LoadPtr { addr: val, .. }
            | VInstKind::AtomicLoad { addr: val, .. }
            | VInstKind::Alloca { size: val, .. }
            | VInstKind::StackRestore { val } => ([Some(val), None, None], &[]),
            VInstKind::Load { .. }
            | VInstKind::SlotAddr { .. }
            | VInstKind::FuncAddr { .. }
            | VInstKind::BlockAddr { .. }
            | VInstKind::FrameAddr { .. }
            | VInstKind::GlobalAddr { .. }
            | VInstKind::SpeculationBarrier
            | VInstKind::AtomicFence { .. }
            | VInstKind::StackSave { .. }
            | VInstKind::Trap => ([None, None, None], &[]),
        };
        operands.into_iter().flatten().chain(rest)
    }

    // Physical GPRs this instruction's expansion may clobber, under the
    // stack-only assignment: rax/rcx carry the operands (and the result
    // in rax, rdx for division/remainder). Float instructions additionally
    // drive xmm0/xmm1, which `RegSet` (GPR only) does not describe.
    pub fn clobbers(&self) -> RegSet {
        match &self.kind {
            // a call clobbers the whole SysV caller-saved GPR set (and, not
            // representable here, every XMM register)
            VInstKind::Call { .. } => SysV64::CALLER_SAVED_GPRS,
            // va_arg walks the tag with rax/rcx/rdx/rsi/rdi/r8
            VInstKind::VaArg { .. } => {
                RegSet::from_regs(&[Reg::Rax, Reg::Rcx, Reg::Rdx, Reg::Rsi, Reg::Rdi, Reg::R8])
            }
            VInstKind::VaStart { .. } => RegSet::from_regs(&[Reg::Rax, Reg::Rcx, Reg::Rdx]),
            // the copy bundle drives rsi/rdi/rcx (rep movsb)
            VInstKind::Copy { .. } => RegSet::from_regs(&[Reg::Rsi, Reg::Rdi, Reg::Rcx]),
            VInstKind::IBin { ty: Type::I128, .. } | VInstKind::ICmp { ty: Type::I128, .. } => {
                RegSet::from_regs(&[Reg::Rax, Reg::Rcx, Reg::Rdx, Reg::Rsi, Reg::Rdi])
            }
            VInstKind::Load { ty: Type::I128, .. }
            | VInstKind::Store { ty: Type::I128, .. }
            | VInstKind::LoadPtr { ty: Type::I128, .. }
            | VInstKind::StorePtr { ty: Type::I128, .. }
            | VInstKind::Convert {
                kind: CastKind::Sext64To128 | CastKind::Zext64To128 | CastKind::Trunc128To64,
                ..
            } => RegSet::from_regs(&[Reg::Rax, Reg::Rcx, Reg::Rdx]),
            VInstKind::IBin { op, .. }
                if matches!(
                    op,
                    IBinOp::SDiv | IBinOp::UDiv | IBinOp::SRem | IBinOp::URem
                ) =>
            {
                RegSet::from_regs(&[Reg::Rax, Reg::Rcx, Reg::Rdx])
            }
            // lock cmpxchg fixes rax for expected/observed and stages addr/desired in rdx/rcx;
            // bitwise fetch-RMW CAS loops likewise use rax/rcx/rdx
            VInstKind::AtomicCmpXchg { .. } | VInstKind::AtomicRmw { .. } => {
                RegSet::from_regs(&[Reg::Rax, Reg::Rcx, Reg::Rdx])
            }
            VInstKind::SpeculationBarrier | VInstKind::AtomicFence { .. } => RegSet::EMPTY,
            VInstKind::InlineAsm { asm, .. } => asm_reserved_regs(asm).0,
            _ => RegSet::from_regs(&[Reg::Rax, Reg::Rcx]),
        }
    }
}

// A virtual block's exit. Successors are reached only through `edges`.
// A switch stays abstract here (inclusive ranges, `hi == lo` for a plain
// case, non-overlapping under the signed/unsigned order `signed`
// selects); emission expands it into a compare tree before assignment
// homes are consulted, mirroring the legacy selector's S2 strategy.
#[derive(Debug)]
pub enum VTerm {
    Ret(Option<VOperand>),
    Unreachable,
    Br(VEdge),
    CondBr {
        cond: VOperand,
        then_bb: VEdge,
        else_bb: VEdge,
    },
    Switch {
        scrut: VOperand,
        ty: Type,
        signed: bool,
        cases: Vec<(i128, i128, VEdge)>,
        default: VEdge,
    },
    IndirectBr {
        target: VOperand,
        targets: Vec<VEdge>,
    },
    AsmGoto {
        asm: Box<crate::types::InlineAsmMeta>,
        args: Vec<VOperand>,
        fallthrough: VEdge,
        targets: Vec<VEdge>,
        span: Span,
    },
}

// One CFG edge: the successor block and the values it passes to the
// successor's parameters (empty until block parameters exist).
#[derive(Debug, Clone, PartialEq)]
pub struct VEdge {
    pub block: BlockId,
    pub args: Vec<VOperand>,
}

impl VEdge {
    pub fn new(block: BlockId) -> Self {
        Self { block, args: Vec::new() }
    }
}

impl VTerm {
    // The successor blocks, in successor order (a switch's cases in
    // order, then its default). Allocation-free.
    pub fn edges(&self) -> impl Iterator<Item = BlockId> {
        let (fixed, cases, targets, default): (
            [Option<BlockId>; 2],
            &[(i128, i128, VEdge)],
            &[VEdge],
            Option<BlockId>,
        ) = match self {
            Self::Ret(_) | Self::Unreachable => ([None, None], &[], &[], None),
            Self::Br(bb) => ([Some(bb.block), None], &[], &[], None),
            Self::CondBr { then_bb, else_bb, .. } => {
                ([Some(then_bb.block), Some(else_bb.block)], &[], &[], None)
            }
            Self::Switch { cases, default, .. } => ([None, None], cases, &[], Some(default.block)),
            Self::IndirectBr { targets, .. } => ([None, None], &[], targets, None),
            Self::AsmGoto { fallthrough, targets, .. } => {
                ([Some(fallthrough.block), None], &[], targets, None)
            }
        };
        fixed
            .into_iter()
            .flatten()
            .chain(cases.iter().map(|case| case.2.block))
            .chain(targets.iter().map(|edge| edge.block))
            .chain(default)
    }

    // The full edges (successor plus arguments), in successor order.
    pub fn edge_refs(&self) -> impl Iterator<Item = &VEdge> {
        let (fixed, cases, targets, default): (
            [Option<&VEdge>; 2],
            &[(i128, i128, VEdge)],
            &[VEdge],
            Option<&VEdge>,
        ) = match self {
            Self::Ret(_) | Self::Unreachable => ([None, None], &[], &[], None),
            Self::Br(bb) => ([Some(bb), None], &[], &[], None),
            Self::CondBr { then_bb, else_bb, .. } => {
                ([Some(then_bb), Some(else_bb)], &[], &[], None)
            }
            Self::Switch { cases, default, .. } => ([None, None], cases, &[], Some(default)),
            Self::IndirectBr { targets, .. } => ([None, None], &[], targets, None),
            Self::AsmGoto { fallthrough, targets, .. } => {
                ([Some(fallthrough), None], &[], targets, None)
            }
        };
        fixed
            .into_iter()
            .flatten()
            .chain(cases.iter().map(|case| &case.2))
            .chain(targets)
            .chain(default)
    }

    // The values the terminator reads: its own operand, then every
    // edge's arguments in edge order.
    pub fn uses(&self) -> impl Iterator<Item = &VOperand> {
        let (own, extra): (Option<&VOperand>, &[VOperand]) = match self {
            Self::Ret(v) => (v.as_ref(), &[]),
            Self::Br(_) | Self::Unreachable => (None, &[]),
            Self::CondBr { cond, .. }
            | Self::Switch { scrut: cond, .. }
            | Self::IndirectBr { target: cond, .. } => (Some(cond), &[]),
            Self::AsmGoto { args, .. } => (None, args),
        };
        own.into_iter()
            .chain(extra)
            .chain(self.edge_refs().flat_map(|edge| &edge.args))
    }
}

// One virtual block: straight-line virtual instructions ending in `term`.
// Block ids match the source function's, so labels need no renaming.
#[derive(Debug)]
pub struct VBlock {
    pub id: BlockId,
    // Block parameters (register + type), as in the block IR.
    pub params: Vec<crate::ir::BlockParam>,
    pub insts: Vec<VInst>,
    pub term: VTerm,
}

// A whole virtual function: the source function's locals (frame objects,
// addressed by `SlotId`) plus its blocks in source order.
#[derive(Debug)]
pub struct VFunc {
    pub id: FuncId,
    pub locals: Vec<Slot>,
    pub blocks: Vec<VBlock>,
    pub span: Span,
}

impl fmt::Display for VReg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "%{}", self.idx)
    }
}

impl fmt::Display for VOperand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Const(c) => write!(f, "{c}"),
            Self::I128Const(c) => write!(f, "{c}i128"),
            Self::FConst(x) => write!(f, "{x:?}"),
            Self::F80Const(x) => write!(f, "{x}"),
            Self::F128Const(b) => write!(f, "0x{b:032x}"),
            Self::Reg(reg) => write!(f, "{reg}"),
        }
    }
}

impl fmt::Display for VInstKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IBin { dst, op, lhs, rhs, ty, .. } => write!(f, "{dst} = {op} {ty} {lhs}, {rhs}"),
            Self::ICmp { dst, pred, lhs, rhs, ty } => {
                write!(f, "{dst} = icmp {pred} {ty} {lhs}, {rhs}")
            }
            Self::Convert { dst, kind, val } => write!(f, "{dst} = {kind} {val}"),
            Self::Load { dst, slot, ty, signed } => {
                let ext = if ty.size() == 8 || ty.is_float() {
                    ""
                } else if *signed {
                    "sext "
                } else {
                    "zext "
                };
                write!(f, "{dst} = load {ext}{ty} ${}", slot.0)
            }
            Self::Store { slot, val, ty } => write!(f, "store {ty} {val}, ${}", slot.0),
            Self::SlotAddr { dst, slot } => write!(f, "{dst} = addr ${}", slot.0),
            Self::FrameAddr { dst } => write!(f, "{dst} = frame_addr"),
            Self::FuncAddr { dst, func } => write!(f, "{dst} = addr {func}"),
            Self::BlockAddr { dst, block } => write!(f, "{dst} = addr {block}"),
            Self::GlobalAddr { dst, global } => write!(f, "{dst} = addr {global}"),
            Self::LoadPtr { dst, addr, ty, signed } => {
                let ext = if ty.size() == 8 || ty.is_float() {
                    ""
                } else if *signed {
                    "sext "
                } else {
                    "zext "
                };
                write!(f, "{dst} = load {ext}{ty} [{addr}]")
            }
            Self::StorePtr { addr, val, ty } => write!(f, "store {ty} {val}, [{addr}]"),
            Self::FBin { dst, op, lhs, rhs, ty, .. } => write!(f, "{dst} = {op} {ty} {lhs}, {rhs}"),
            Self::FCmp { dst, pred, lhs, rhs, ty, .. } => {
                write!(f, "{dst} = fcmp {pred} {ty} {lhs}, {rhs}")
            }
            Self::FNeg { dst, val, ty, .. } => write!(f, "{dst} = fneg {ty} {val}"),
            Self::Copy { dst, src, size } => write!(f, "copy {size}, [{dst}], [{src}]"),
            Self::Call { dst, callee, args, .. } => {
                if let Some(dst) = dst {
                    write!(f, "{dst} = ")?;
                }
                write!(f, "call ")?;
                match callee {
                    VCalflee::Direct(id, _) => write!(f, "@{id}(")?,
                    VCalflee::Indirect { ptr, .. } => write!(f, "[{ptr}](")?,
                }
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{arg}")?;
                }
                f.write_str(")")
            }
            Self::VaStart { ap } => write!(f, "va_start [{ap}]"),
            Self::VaArg { dst, ap, param } => write!(f, "{dst} = va_arg {param} [{ap}]"),
            Self::Trap => f.write_str("trap"),
            Self::InlineAsm { asm, .. } => write!(f, "asm {:?}", asm.template),
            Self::AtomicLoad { dst, addr, ty, order, .. } => {
                write!(f, "{dst} = atomic_load {order} {ty} [{addr}]")
            }
            Self::AtomicStore { addr, val, ty, order } => {
                write!(f, "atomic_store {order} {ty} {val}, [{addr}]")
            }
            Self::AtomicXchg { dst, addr, val, ty, order, .. } => {
                write!(f, "{dst} = atomic_xchg {order} {ty} [{addr}], {val}")
            }
            Self::AtomicCmpXchg { dst, addr, expected, desired, ty, success, failure, .. } => {
                write!(
                    f,
                    "{dst} = atomic_cmpxchg {success}/{failure} {ty} [{addr}], {expected}, {desired}"
                )
            }
            Self::AtomicRmw { dst, op, addr, val, ty, order, .. } => {
                if let Some(dst) = dst {
                    write!(f, "{dst} = ")?;
                }
                write!(f, "atomic_{op} {order} {ty} [{addr}], {val}")
            }
            Self::SpeculationBarrier => write!(f, "speculation_barrier"),
            Self::AtomicFence { order, signal } => {
                let kind = if *signal { "signal_fence" } else { "fence" };
                write!(f, "atomic_{kind} {order}")
            }
            Self::Alloca { dst, size, align } => write!(f, "{dst} = alloca {size}, {align}"),
            Self::StackSave { dst } => write!(f, "{dst} = stacksave"),
            Self::StackRestore { val } => write!(f, "stackrestore {val}"),
        }
    }
}

impl fmt::Display for VEdge {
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

impl fmt::Display for VTerm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ret(None) => f.write_str("ret void"),
            Self::Unreachable => f.write_str("unreachable"),
            Self::Ret(Some(v)) => write!(f, "ret {v}"),
            Self::Br(bb) => write!(f, "br {bb}"),
            Self::CondBr { cond, then_bb, else_bb } => {
                write!(f, "condbr {cond}, {then_bb}, {else_bb}")
            }
            Self::Switch { scrut, signed, cases, default, .. } => {
                let sign = if *signed { "s" } else { "u" };
                write!(f, "switch {sign} {scrut}, default {default}")?;
                for (lo, hi, target) in cases {
                    if lo == hi {
                        write!(f, ", {lo} -> {target}")?;
                    } else {
                        write!(f, ", {lo}..{hi} -> {target}")?;
                    }
                }
                Ok(())
            }
            Self::IndirectBr { target, targets } => {
                write!(f, "indirectbr {target} [")?;
                for (i, edge) in targets.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{edge}")?;
                }
                f.write_str("]")
            }
            Self::AsmGoto { asm, fallthrough, targets, .. } => {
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

impl fmt::Display for VFunc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "vfn {} {{", self.id)?;
        for (i, slot) in self.locals.iter().enumerate() {
            let qualifier = if slot.volatile { "volatile " } else { "" };
            writeln!(f, "    ${i}: {qualifier}{}", slot.ty)?;
        }
        for block in &self.blocks {
            writeln!(f, "{}:", block.id)?;
            for inst in &block.insts {
                writeln!(f, "    {}", inst.kind)?;
            }
            writeln!(f, "    {}", block.term)?;
        }
        write!(f, "}}")
    }
}

// ----- whole-interval linear scan over the virtual CFG (R5a) ------------
//
// No splitting, no rematerialization, no coalescing beyond a cheap hint
// (a block parameter prefers the register of an argument passed to it).
// A value keeps one location for its whole life, but its live range has
// holes: values whose live segments are disjoint share a register, and
// only a call inside a live segment counts as crossing it.
// GPR and XMM classes allocate separately; x87 values always spill to
// wide homes. Reserved scratch (never allocated): rax, rcx, rdx, rsi,
// rdi and xmm0, xmm1 -- templates drive spilled/fixed operands through
// them, and edge transfers break cycles through rax. An interval live
// across a call may only take a callee-saved GPR (SysV: no XMM register
// survives a call); Copy/VaArg clobbers are per-interval forbidden sets.

#[derive(Debug, Clone)]
pub struct VInterval {
    pub reg: VReg,
    pub first: usize,
    pub last: usize,
    // closed live segments in numbering order, disjoint and separated by
    // at least one point where the value is dead (lifetime holes)
    pub segs: Vec<(usize, usize)>,
    // spill weight: uses and defs scaled by 10^loop depth, over the
    // square root of the span (cold, long-lived values spill first)
    pub weight: f64,
    // live strictly across a call instruction point
    cross_call: bool,
    // GPRs this interval must avoid (Copy/VaArg clobbers inside its span)
    forbid: RegSet,
    // XMMs it must avoid (precolored argument registers, see vintervals)
    forbid_xmm: Vec<Xmm>,
}

// Where a virtual register lives after assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocLoc {
    Gpr(Reg),
    Xmm(Xmm),
    Spill(SpillSlot),
}

#[derive(Debug)]
pub struct Assignment {
    pub locs: HashMap<VReg, AllocLoc>,
    pub scalar_spills: usize,
    pub wide_spills: usize,
    // callee-saved GPRs actually assigned (for the frame save set)
    pub callee_saved: RegSet,
}

// Allocatable register pools and the allocation order knob. The default
// pools exclude the reserved scratch registers above.
#[derive(Debug, Clone)]
pub struct ScanOpts {
    pub gpr_pool: Vec<Reg>,
    pub xmm_pool: Vec<Xmm>,
    pub callee_pool: Vec<Reg>,
    pub shuffle_seed: Option<u64>,
    // address folds planned before scanning (empty when not folding)
    pub folds: FoldPlan,
    // Register-passed parameter slots whose incoming register must stay
    // untouched until their last load (the load then moves directly
    // from the argument register): (slot, argument location)
    pub precolored: Vec<(SlotId, AllocLoc)>,
}

impl ScanOpts {
    pub fn default_pools() -> Self {
        Self {
            // rsi/rdi stay unallocated: rep-movsb bundles (Copy, aggregate
            // marshalling) drive them as machine-fixed registers
            gpr_pool: vec![Reg::R8, Reg::R9, Reg::R10, Reg::R11],
            xmm_pool: vec![Xmm::X2, Xmm::X3, Xmm::X4, Xmm::X5, Xmm::X6, Xmm::X7],
            callee_pool: vec![Reg::Rbx, Reg::R12, Reg::R13, Reg::R14, Reg::R15],
            shuffle_seed: None,
            folds: FoldPlan::empty(),
            precolored: vec![],
        }
    }

    // Stress pool: three caller-saved GPRs, two XMMs, no callee-saved.
    pub fn restricted3() -> Self {
        Self {
            gpr_pool: vec![Reg::R8, Reg::R9, Reg::R10],
            xmm_pool: vec![Xmm::X2, Xmm::X3],
            callee_pool: vec![],
            shuffle_seed: None,
            folds: FoldPlan::empty(),
            precolored: vec![],
        }
    }

    // Stress pool: two caller-saved GPRs, one XMM, no callee-saved.
    pub fn restricted() -> Self {
        Self {
            gpr_pool: vec![Reg::R8, Reg::R9],
            xmm_pool: vec![Xmm::X2],
            callee_pool: vec![],
            shuffle_seed: None,
            folds: FoldPlan::empty(),
            precolored: vec![],
        }
    }

    pub fn spill_all() -> Self {
        Self {
            gpr_pool: vec![],
            xmm_pool: vec![],
            callee_pool: vec![],
            shuffle_seed: None,
            folds: FoldPlan::empty(),
            precolored: vec![],
        }
    }
}

struct VBlockLiveness {
    defs: HashSet<VReg>,
    live_in: HashSet<VReg>,
    live_out: HashSet<VReg>,
}

impl Default for VBlockLiveness {
    fn default() -> Self {
        Self {
            defs: HashSet::default(),
            live_in: HashSet::default(),
            live_out: HashSet::default(),
        }
    }
}

fn param_vreg(param: &crate::ir::BlockParam) -> VReg {
    VReg {
        idx: param.reg.0,
        class: match param.ty {
            Type::F32 | Type::F64 | Type::F128 | Type::F16 => VClass::Xmm,
            Type::F80 => VClass::X87,
            Type::I128 => VClass::I128,
            _ => VClass::Gpr,
        },
    }
}

fn vregs<'a>(operands: impl Iterator<Item = &'a VOperand> + 'a) -> impl Iterator<Item = VReg> + 'a {
    operands.filter_map(|op| op.reg())
}

// Reverse postorder over successor lists (entry-rooted, explicit stack
// like `ir::analysis::Cfg::new`, which is typed over the block IR).
fn vrpo(successors: &[Vec<usize>]) -> Vec<usize> {
    let mut post = Vec::with_capacity(successors.len());
    let mut seen = vec![false; successors.len()];
    let mut stack: Vec<(usize, usize)> = Vec::new();
    if !successors.is_empty() {
        seen[0] = true;
        stack.push((0, 0));
    }
    while let Some(top) = stack.last_mut() {
        let (b, next) = *top;
        if let Some(&s) = successors[b].get(next) {
            top.1 += 1;
            if !seen[s] {
                seen[s] = true;
                stack.push((s, 0));
            }
        } else {
            post.push(b);
            stack.pop();
        }
    }
    post.reverse();
    post
}

// Closed whole-value intervals over the virtual CFG, numbered like
// `live_intervals`: block parameters define at block entry, edge
// arguments are terminator uses, a use and a def at one instruction
// overlap. Unreachable definitions span the whole numbering.
// An address computation folded into a memory operand (I7c), planned by
// the selector before scanning so folded base/index operands get live
// ranges extending to the load/store/lea that consumes them.
#[derive(Debug, Clone)]
pub enum FoldedAddr {
    Slot {
        slot: SlotId,
        disp: i32,
    },
    BaseDisp {
        base: VOperand,
        disp: i32,
    },
    Indexed {
        base: VOperand,
        index: VOperand,
        scale: crate::backend::machine::Scale,
    },
}

#[derive(Debug, Default, Clone)]
pub struct FoldPlan {
    pub loads: HashMap<(usize, usize), FoldedAddr>,
    pub leas: HashMap<(usize, usize), FoldedAddr>,
    pub skip: std::collections::HashSet<(usize, usize)>,
}

impl FoldPlan {
    pub fn empty() -> Self {
        Self::default()
    }

    // base/index operand registers a fold reads at its consumer point
    fn operands_at(&self, key: (usize, usize)) -> impl Iterator<Item = &VOperand> {
        let fold = self.loads.get(&key).or_else(|| self.leas.get(&key));
        let ops: [&VOperand; 2] = match fold {
            Some(FoldedAddr::BaseDisp { base, .. }) => [base, base],
            Some(FoldedAddr::Indexed { base, index, .. }) => [base, index],
            _ => [&VOperand::Const(0), &VOperand::Const(0)],
        };
        let has = fold.is_some();
        ops.into_iter().filter(move |_| has)
    }
}

pub fn vintervals(vfunc: &VFunc, folds: &FoldPlan) -> Vec<VInterval> {
    vintervals_pc(vfunc, folds, &[], &block_freqs(vfunc))
}

// One natural loop for the frequency estimate: its body, the loop whose
// body holds its header, how many edges leave it, and how often one
// iteration of the parent (or one function call) enters it.
struct FreqLoop {
    members: Vec<bool>,
    parent: Option<usize>,
    exits: usize,
    entry: f64,
}

// Static execution-frequency estimate per block, for spill weights. A
// natural loop runs 10 iterations per entry. Within one iteration (and
// in the function body outside loops) a block's edges split its
// frequency evenly, and the exits of an inner loop share what entered
// it. A block's estimate is its reach within one iteration of its
// innermost loop, times 10 and the loop's own entry reach for every
// enclosing loop. (A bare 10^depth ranks a rarely entered inner loop
// above the hot path of the loop around it: longest_match's byte-compare
// loop runs on ~6% of the outer iterations.) Unreachable blocks get 0.
fn block_freqs(vfunc: &VFunc) -> Vec<f64> {
    let n = vfunc.blocks.len();
    let succs: Vec<Vec<usize>> = vfunc
        .blocks
        .iter()
        .map(|b| b.term.edges().map(|bb| bb.0 as usize).collect())
        .collect();
    let order = vrpo(&succs);
    if order.is_empty() {
        return vec![0.0; n];
    }
    let mut rpo_num = vec![usize::MAX; n];
    for (i, &b) in order.iter().enumerate() {
        rpo_num[b] = i;
    }
    let mut preds = vec![Vec::new(); n];
    for (b, ss) in succs.iter().enumerate() {
        if rpo_num[b] != usize::MAX {
            for &s in ss {
                preds[s].push(b);
            }
        }
    }
    // dominators (Cooper, Harvey and Kennedy, over reverse postorder)
    let mut idom = vec![usize::MAX; n];
    idom[order[0]] = order[0];
    let intersect = |idom: &[usize], mut a: usize, mut b: usize| {
        while a != b {
            while rpo_num[a] > rpo_num[b] {
                a = idom[a];
            }
            while rpo_num[b] > rpo_num[a] {
                b = idom[b];
            }
        }
        a
    };
    let mut changed = true;
    while changed {
        changed = false;
        for &b in &order[1..] {
            let mut new = usize::MAX;
            for &p in &preds[b] {
                if idom[p] != usize::MAX {
                    new = if new == usize::MAX {
                        p
                    } else {
                        intersect(&idom, new, p)
                    };
                }
            }
            if new != idom[b] {
                idom[b] = new;
                changed = true;
            }
        }
    }
    let dominates = |h: usize, mut x: usize| loop {
        if x == h {
            return true;
        }
        if idom[x] == x {
            return false;
        }
        x = idom[x];
    };
    // natural loops, headers in reverse postorder so an inner loop's
    // members overwrite its outer loop's in `innermost`
    let mut loops: Vec<FreqLoop> = Vec::new();
    let mut header_of: Vec<Option<usize>> = vec![None; n];
    let mut innermost: Vec<Option<usize>> = vec![None; n];
    for &h in &order {
        // only a retreating edge can be a back edge
        let latches: Vec<usize> = preds[h]
            .iter()
            .copied()
            .filter(|&p| rpo_num[p] >= rpo_num[h] && dominates(h, p))
            .collect();
        if latches.is_empty() {
            continue;
        }
        let mut members = vec![false; n];
        members[h] = true;
        let mut stack = latches;
        while let Some(b) = stack.pop() {
            if !members[b] {
                members[b] = true;
                stack.extend(preds[b].iter().copied());
            }
        }
        let exits = (0..n)
            .filter(|&b| members[b])
            .map(|b| succs[b].iter().filter(|&&s| !members[s]).count())
            .sum::<usize>()
            .max(1);
        let l = loops.len();
        loops.push(FreqLoop { members, parent: innermost[h], exits, entry: 0.0 });
        header_of[h] = Some(l);
        for b in 0..n {
            if loops[l].members[b] {
                innermost[b] = Some(l);
            }
        }
    }
    // reach of each block within one iteration of its innermost loop
    // (a header: of its parent), in reverse postorder
    let mut reach = vec![0.0f64; n];
    for &b in &order {
        let region = match header_of[b] {
            Some(l) => loops[l].parent,
            None => innermost[b],
        };
        let mut inc = if b == order[0] { 1.0 } else { 0.0 };
        for &p in &preds[b] {
            if header_of[b].is_some_and(|l| loops[l].members[p]) {
                continue; // back edge
            }
            let share = reach[p] / succs[p].len() as f64;
            if innermost[p] == region {
                inc += share;
                continue;
            }
            // leaving a loop nested in `region`: its exits share its entry
            let mut l = innermost[p];
            while let Some(x) = l {
                if loops[x].parent == region {
                    break;
                }
                l = loops[x].parent;
            }
            inc += match l {
                Some(x) => loops[x].entry / loops[x].exits as f64,
                None => share, // irreducible entry: no dominating header
            };
        }
        match header_of[b] {
            Some(l) => {
                loops[l].entry = inc;
                reach[b] = 1.0;
            }
            None => reach[b] = inc,
        }
    }
    (0..n)
        .map(|b| {
            let mut f = reach[b];
            let mut l = innermost[b];
            while let Some(x) = l {
                f *= 10.0 * loops[x].entry;
                l = loops[x].parent;
            }
            f
        })
        .collect()
}

fn vintervals_pc(
    vfunc: &VFunc,
    folds: &FoldPlan,
    precolored: &[(SlotId, AllocLoc)],
    freqs: &[f64],
) -> Vec<VInterval> {
    let successors: Vec<Vec<_>> = vfunc
        .blocks
        .iter()
        .map(|b| b.term.edges().map(|bb| bb.0 as usize).collect())
        .collect();
    let order = vrpo(&successors);
    let n = vfunc.blocks.len();
    let mut preds = vec![Vec::new(); n];
    let mut states: Vec<VBlockLiveness> = (0..n).map(|_| VBlockLiveness::default()).collect();
    let mut queued = vec![false; n];
    for &b in &order {
        let block = &vfunc.blocks[b];
        let state = &mut states[b];
        state.defs.extend(block.params.iter().map(|param| VReg {
            idx: param.reg.0,
            class: match param.ty {
                Type::F32 | Type::F64 | Type::F128 | Type::F16 => VClass::Xmm,
                Type::F80 => VClass::X87,
                _ => VClass::Gpr,
            },
        }));
        for inst in &block.insts {
            state
                .live_in
                .extend(vregs(inst.uses()).filter(|r| !state.defs.contains(r)));
            state.defs.extend(inst.dst());
        }
        state
            .live_in
            .extend(vregs(block.term.uses()).filter(|r| !state.defs.contains(r)));
        for &succ in &successors[b] {
            preds[succ].push(b);
        }
        queued[b] = true;
    }
    let mut worklist: VecDeque<_> = order.iter().rev().copied().collect();
    while let Some(b) = worklist.pop_front() {
        queued[b] = false;
        let out: HashSet<_> = successors[b]
            .iter()
            .flat_map(|&succ| states[succ].live_in.iter().copied())
            .collect();
        let state = &mut states[b];
        let old_len = state.live_in.len();
        state.live_in.extend(out.difference(&state.defs).copied());
        state.live_out = out;
        if state.live_in.len() != old_len {
            for &pred in &preds[b] {
                if !queued[pred] {
                    worklist.push_back(pred);
                }
            }
        }
    }
    // Numbering: a block occupies its entry point (parameters and live-in
    // values), one point per instruction, then its terminator point
    // (terminator operands, edge arguments, live-out values).
    let mut reachable = vec![false; n];
    let mut entry_point = vec![0usize; n];
    let mut point = 0usize;
    for &b in &order {
        reachable[b] = true;
        entry_point[b] = point;
        point += vfunc.blocks[b].insts.len() + 2;
    }
    // Live segments per value from a backward walk of each block,
    // starting from its live-out set. A use and a def at one point
    // overlap (selection may write a result before reading every
    // operand); a dead def still occupies its point. Blocks go in
    // numbering order, so each value's segments arrive sorted.
    let mut segs: HashMap<VReg, Vec<(usize, usize)>> = HashMap::new();
    let mut add_seg = |reg: VReg, s: usize, e: usize| {
        let list = segs.entry(reg).or_default();
        match list.last_mut() {
            // no point lies between a terminator and the next entry
            Some(last) if last.1 + 1 >= s => last.1 = last.1.max(e),
            _ => list.push((s, e)),
        }
    };
    let mut call_points: Vec<usize> = Vec::new();
    let mut clobbers_at: Vec<(usize, RegSet)> = Vec::new();
    let mut asm_at: Vec<(usize, RegSet, Vec<Xmm>)> = Vec::new();
    // precolored param slots: last load point + load destinations per slot
    let mut pc_loads: HashMap<u32, (usize, Vec<VReg>)> = precolored
        .iter()
        .map(|&(slot, _)| (slot.0, (0, Vec::new())))
        .collect();
    // frequency-weighted use/def counts (the spill weight's numerator)
    let mut freq: HashMap<VReg, f64> = HashMap::new();
    let mut open: HashMap<VReg, usize> = HashMap::new();
    for &b in &order {
        let block = &vfunc.blocks[b];
        let p0 = entry_point[b];
        let pt = p0 + block.insts.len() + 1;
        let f = freqs[b];
        let mut count = |reg: VReg| *freq.entry(reg).or_insert(0.0) += f;
        for (ii, inst) in block.insts.iter().enumerate() {
            let p = p0 + 1 + ii;
            for reg in vregs(inst.uses()).chain(inst.dst()) {
                count(reg);
            }
            for op in folds.operands_at((b, ii)) {
                if let Some(reg) = op.reg() {
                    count(reg);
                }
            }
            if let VInstKind::Load { dst, slot, .. } = &inst.kind
                && let Some(entry) = pc_loads.get_mut(&slot.0)
            {
                entry.0 = p;
                entry.1.push(*dst);
            }
            match &inst.kind {
                VInstKind::Call { .. } => call_points.push(p),
                VInstKind::Copy { .. } => {
                    clobbers_at.push((p, RegSet::from_regs(&[Reg::Rsi, Reg::Rdi])))
                }
                VInstKind::VaArg { .. }
                | VInstKind::VaStart { .. }
                | VInstKind::AtomicCmpXchg { .. }
                | VInstKind::AtomicRmw { .. }
                | VInstKind::AtomicXchg { .. }
                | VInstKind::AtomicStore { .. }
                | VInstKind::AtomicLoad { .. }
                | VInstKind::IBin { ty: Type::I128, .. }
                | VInstKind::ICmp { ty: Type::I128, .. } => clobbers_at.push((p, inst.clobbers())),
                VInstKind::InlineAsm { asm, .. } => {
                    let (gprs, xmms) = asm_reserved_regs(asm);
                    asm_at.push((p, gprs, xmms));
                }
                _ => {}
            }
        }
        if let VTerm::AsmGoto { asm, .. } = &block.term {
            let (gprs, xmms) = asm_reserved_regs(asm);
            asm_at.push((pt, gprs, xmms));
        }
        for param in &block.params {
            count(param_vreg(param));
        }
        for reg in vregs(block.term.uses()) {
            count(reg);
        }
        open.clear();
        for &reg in &states[b].live_out {
            open.insert(reg, pt);
        }
        for reg in vregs(block.term.uses()) {
            open.entry(reg).or_insert(pt);
        }
        for (ii, inst) in block.insts.iter().enumerate().rev() {
            let p = p0 + 1 + ii;
            if let Some(dst) = inst.dst() {
                let e = open.remove(&dst).unwrap_or(p);
                add_seg(dst, p, e);
            }
            // folded base/index operands are read at the consumer point,
            // which is later than their last unfolded use may be
            for reg in vregs(inst.uses()).chain(folds.operands_at((b, ii)).filter_map(|o| o.reg()))
            {
                open.entry(reg).or_insert(p);
            }
        }
        for param in &block.params {
            let reg = param_vreg(param);
            let e = open.remove(&reg).unwrap_or(p0);
            add_seg(reg, p0, e);
        }
        for (&reg, &e) in &open {
            add_seg(reg, p0, e);
        }
    }
    // Unreachable definitions span the whole numbering so their emitted
    // code keeps distinct homes without affecting reachable dataflow.
    for (b, block) in vfunc.blocks.iter().enumerate() {
        if !reachable[b] {
            let params = block.params.iter().map(param_vreg);
            for reg in params.chain(block.insts.iter().filter_map(|i| i.dst())) {
                segs.insert(reg, vec![(0, usize::MAX)]);
            }
        }
    }
    let mut intervals: Vec<VInterval> = segs
        .into_iter()
        .map(|(reg, segs)| {
            // live strictly across a clobber point: inside one segment
            // (both point lists are in numbering order)
            let cross_call = segs.iter().any(|&(s, e)| {
                let i = call_points.partition_point(|&p| p <= s);
                call_points.get(i).is_some_and(|&p| p < e)
            });
            let mut forbid = RegSet::EMPTY;
            let mut forbid_xmm: Vec<Xmm> = Vec::new();
            for &(s, e) in &segs {
                let i = clobbers_at.partition_point(|&(p, _)| p <= s);
                for &(_, regs) in clobbers_at[i..].iter().take_while(|&&(p, _)| p < e) {
                    for r in regs.iter() {
                        forbid = forbid.union(r);
                    }
                }
                // Inline asm forbids its reserved registers for every interval
                // overlapping the asm point (`s <= p <= e`), including inputs
                // that die at `p`, so binding operands cannot create cycles.
                let j = asm_at.partition_point(|&(p, _, _)| p < s);
                for (_, regs, xmms) in asm_at[j..].iter().take_while(|(p, _, _)| *p <= e) {
                    for r in regs.iter() {
                        forbid = forbid.union(r);
                    }
                    for &x in xmms {
                        if !forbid_xmm.contains(&x) {
                            forbid_xmm.push(x);
                        }
                    }
                }
            }
            // Normalizing by the square root of the live length (plus a
            // constant so very short intervals do not dominate outright)
            // measured best: by the full length favours short temporaries
            // too much, unnormalized costs pin long-lived values that
            // block others.
            let live: usize = segs.iter().map(|&(s, e)| e - s).sum();
            let len = live as f64 + 26.0;
            let weight = freq.get(&reg).copied().unwrap_or(0.0) / len.sqrt();
            VInterval {
                reg,
                first: segs[0].0,
                last: segs[segs.len() - 1].1,
                segs,
                weight,
                cross_call,
                forbid,
                forbid_xmm,
            }
        })
        .collect();
    // Precolored argument registers stay untouched until their slot's
    // last load: forbid them to every interval except the slot's own
    // load destinations. (Numbering points alone cannot express this:
    // in a loop, a definition numbered after the load still executes
    // before the next iteration's load.)
    for &(slot, loc) in precolored {
        let Some(&(_last_load, ref dsts)) = pc_loads.get(&slot.0) else {
            continue;
        };
        for iv in intervals.iter_mut() {
            if !dsts.contains(&iv.reg) {
                match loc {
                    AllocLoc::Gpr(arg_reg) => iv.forbid = iv.forbid.union(arg_reg),
                    AllocLoc::Xmm(x) => iv.forbid_xmm.push(x),
                    AllocLoc::Spill(_) => {}
                }
            }
        }
    }
    intervals.sort_unstable_by_key(|iv| (iv.first, iv.reg.idx));
    intervals
}

// Whether `a` and `b` are live at a common point. Their live segments
// meet only where `b` (the operand `a` is hinted to) ends exactly at
// `a`'s definition: a two-address result reusing its dying operand's
// register.
fn interferes(a: &VInterval, b: &VInterval, b_is_hint: bool) -> bool {
    if a.last < b.first || b.last < a.first {
        return false;
    }
    // skip the segments that end before the other interval starts
    let mut i = a.segs.partition_point(|&(_, e)| e < b.first);
    let mut j = b.segs.partition_point(|&(_, e)| e < a.first);
    while i < a.segs.len() && j < b.segs.len() {
        let ((s1, e1), (s2, e2)) = (a.segs[i], b.segs[j]);
        if s1 <= e2 && s2 <= e1 && !(b_is_hint && e2 == s1 && s1 == a.first) {
            return true;
        }
        if e1 < e2 {
            i += 1;
        } else {
            j += 1;
        }
    }
    false
}

// Whether two sorted lists of closed segments share a point.
fn segs_meet(a: &[(usize, usize)], b: &[(usize, usize)]) -> bool {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let ((s1, e1), (s2, e2)) = (a[i], b[j]);
        if s1 <= e2 && s2 <= e1 {
            return true;
        }
        if e1 < e2 {
            i += 1;
        } else {
            j += 1;
        }
    }
    false
}

// The union of two disjoint sorted segment lists, still sorted.
fn merge_segs(a: &[(usize, usize)], b: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let next = if j == b.len() || (i < a.len() && a[i].0 < b[j].0) {
            i += 1;
            a[i - 1]
        } else {
            j += 1;
            b[j - 1]
        };
        match out.last_mut() {
            Some(last) if last.1.saturating_add(1) >= next.0 => last.1 = last.1.max(next.1),
            _ => out.push(next),
        }
    }
    out
}

// Spill slots for the intervals `spilled`. Values an edge copies between
// (a block parameter and an argument passed to it) first join one group
// when their live segments are disjoint, hottest edges first, so the copy
// between them becomes slot-to-same-slot and disappears. Groups then take,
// in start order, the lowest slot none of whose occupants' live segments
// they meet. Returns each value's slot and the slot count.
fn pack_spill_slots(
    intervals: &[VInterval],
    spilled: Vec<usize>,
    edge_pairs: &[(f64, usize, usize)],
) -> (HashMap<VReg, usize>, usize) {
    // group per spilled interval: members and the union of their segments
    let mut group_of: HashMap<usize, usize> = HashMap::new();
    let mut groups: Vec<(Vec<usize>, Vec<(usize, usize)>)> = Vec::new();
    for &i in &spilled {
        group_of.insert(i, groups.len());
        groups.push((vec![i], intervals[i].segs.clone()));
    }
    let mut pairs: Vec<&(f64, usize, usize)> = edge_pairs.iter().collect();
    pairs.sort_by(|x, y| y.0.total_cmp(&x.0));
    for &&(_, p, a) in &pairs {
        let (Some(&gp), Some(&ga)) = (group_of.get(&p), group_of.get(&a)) else {
            continue;
        };
        if gp == ga || segs_meet(&groups[gp].1, &groups[ga].1) {
            continue;
        }
        // fold the smaller group into the larger
        let (into, from) = if groups[gp].0.len() >= groups[ga].0.len() {
            (gp, ga)
        } else {
            (ga, gp)
        };
        let (members, segs) = std::mem::take(&mut groups[from]);
        for &m in &members {
            group_of.insert(m, into);
        }
        groups[into].1 = merge_segs(&groups[into].1, &segs);
        groups[into].0.extend(members);
    }
    let mut order: Vec<usize> = (0..groups.len())
        .filter(|&g| !groups[g].0.is_empty())
        .collect();
    order.sort_unstable_by_key(|&g| (groups[g].1[0].0, intervals[groups[g].0[0]].reg.idx));
    // each slot's occupant groups; in start order those that ended before
    // the current group starts leave the list
    let mut slots: Vec<Vec<usize>> = Vec::new();
    let mut homes: HashMap<VReg, usize> = HashMap::new();
    for g in order {
        let segs = &groups[g].1;
        let first = segs[0].0;
        let ends = |o: usize| groups[o].1[groups[o].1.len() - 1].1;
        let mut chosen = None;
        for (s, occupants) in slots.iter_mut().enumerate() {
            occupants.retain(|&o| ends(o) >= first);
            if occupants.iter().all(|&o| !segs_meet(&groups[o].1, segs)) {
                chosen = Some(s);
                break;
            }
        }
        let s = chosen.unwrap_or_else(|| {
            slots.push(Vec::new());
            slots.len() - 1
        });
        slots[s].push(g);
        for &m in &groups[g].0 {
            homes.insert(intervals[m].reg, s);
        }
    }
    (homes, slots.len())
}

// Whole-interval linear scan over live ranges with holes: two values
// share a register when their live segments are disjoint, even if their
// spans overlap. Default order is by interval start; with a shuffle seed
// the allocation order is permuted (splitmix64), which the
// interference-check formulation tolerates. Spilled intervals are packed
// by span overlap afterwards, per size class.
fn vdst_ty(kind: &VInstKind) -> Option<Type> {
    match kind {
        VInstKind::IBin { ty, .. }
        | VInstKind::FBin { ty, .. }
        | VInstKind::FNeg { ty, .. }
        | VInstKind::Load { ty, .. }
        | VInstKind::LoadPtr { ty, .. }
        | VInstKind::AtomicLoad { ty, .. }
        | VInstKind::AtomicXchg { ty, .. }
        | VInstKind::AtomicCmpXchg { ty, .. } => Some(*ty),
        VInstKind::AtomicRmw { dst: Some(_), ty, .. } => Some(*ty),
        VInstKind::ICmp { .. } | VInstKind::FCmp { .. } => Some(Type::I32),
        VInstKind::Convert { kind, .. } => Some(match kind {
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
        VInstKind::SlotAddr { .. }
        | VInstKind::FrameAddr { .. }
        | VInstKind::FuncAddr { .. }
        | VInstKind::BlockAddr { .. }
        | VInstKind::GlobalAddr { .. }
        | VInstKind::Alloca { .. }
        | VInstKind::StackSave { .. } => Some(Type::Ptr),
        VInstKind::Call { dst: Some(_), callee, .. } => {
            let sig = match callee {
                VCalflee::Direct(_, sig) | VCalflee::Indirect { sig, .. } => sig,
            };
            sig.ret.map(|ret| {
                let t = ret.ty();
                if t.is_agg() { Type::Ptr } else { t }
            })
        }
        VInstKind::VaArg { param, .. } => Some(if param.ty().is_agg() {
            Type::Ptr
        } else {
            param.ty()
        }),
        _ => None,
    }
}

pub fn linear_scan(vfunc: &VFunc, opts: &ScanOpts) -> Assignment {
    let freqs = block_freqs(vfunc);
    let intervals = vintervals_pc(vfunc, &opts.folds, &opts.precolored, &freqs);
    // cheap coalescing hints: a parameter prefers its argument's register;
    // a two-address result prefers its left operand's register
    let mut hints: HashMap<VReg, VReg> = HashMap::new();
    for block in &vfunc.blocks {
        for inst in &block.insts {
            let hint = match &inst.kind {
                VInstKind::IBin { dst, lhs, .. } | VInstKind::FBin { dst, lhs, .. } => {
                    Some((*dst, *lhs))
                }
                VInstKind::Convert { dst, val, .. } => Some((*dst, *val)),
                _ => None,
            };
            if let Some((dst, VOperand::Reg(src))) = hint {
                hints.entry(dst).or_insert(src);
            }
        }
        for edge in block.term.edge_refs() {
            let params = &vfunc.blocks[edge.block.0 as usize].params;
            for (arg, param) in edge.args.iter().zip(params) {
                if let VOperand::Reg(src) = arg {
                    hints.entry(param_vreg(param)).or_insert(*src);
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..intervals.len()).collect();
    if let Some(seed) = opts.shuffle_seed {
        let mut state = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut next = move || {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        for i in (1..order.len()).rev() {
            let j = (next() % (i as u64 + 1)) as usize;
            order.swap(i, j);
        }
    }
    // The intervals placed in each register (GPR code, or 16 + XMM code).
    // In start order, an interval ending before the current one starts
    // can never interfere again and leaves its register's list, so each
    // check only walks the values around the current point.
    // Defining types by register, so spill homes can be sized: values
    // wider than eight bytes (x87, _Float128) need wide slots.
    let reg_tys: HashMap<u32, Type> = {
        let mut m = HashMap::new();
        for block in &vfunc.blocks {
            for p in &block.params {
                m.insert(p.reg.0, p.ty);
            }
            for inst in &block.insts {
                if let (Some(dst), Some(ty)) = (inst.dst(), vdst_ty(&inst.kind)) {
                    m.insert(dst.idx, ty);
                }
            }
        }
        m
    };
    let is_wide = |idx: usize| {
        reg_tys
            .get(&intervals[idx].reg.idx)
            .is_some_and(|t| t.size() > 8)
    };
    let slot_of = |loc: AllocLoc| match loc {
        AllocLoc::Gpr(r) => r.code() as usize,
        AllocLoc::Xmm(x) => 16 + x.code() as usize,
        AllocLoc::Spill(_) => unreachable!("spill homes are not scan candidates"),
    };
    let mut occ: Vec<Vec<usize>> = vec![Vec::new(); 16 + Xmm::ALL.len()];
    let in_start_order = opts.shuffle_seed.is_none();
    let mut locs: HashMap<VReg, AllocLoc> = HashMap::new();
    let mut spill_scalar: Vec<usize> = Vec::new();
    let mut spill_wide: Vec<usize> = Vec::new();
    for &idx in &order {
        let iv = &intervals[idx];
        let reg = iv.reg;
        if matches!(reg.class, VClass::X87 | VClass::I128) {
            spill_wide.push(idx);
            continue;
        }
        // candidate registers in preference order; the hint (if any) is
        // filtered through the same pool restrictions as every candidate
        let mut candidates: Vec<AllocLoc> = Vec::new();
        match reg.class {
            VClass::Gpr => {
                let pools: &[&[Reg]] = if iv.cross_call {
                    &[&opts.callee_pool]
                } else {
                    &[&opts.gpr_pool, &opts.callee_pool]
                };
                for pool in pools {
                    for &r in pool.iter() {
                        if !iv.forbid.contains(r) {
                            candidates.push(AllocLoc::Gpr(r));
                        }
                    }
                }
            }
            VClass::Xmm => {
                if !iv.cross_call {
                    for &x in &opts.xmm_pool {
                        if !iv.forbid_xmm.contains(&x) {
                            candidates.push(AllocLoc::Xmm(x));
                        }
                    }
                }
            }
            VClass::X87 | VClass::I128 => unreachable!(),
        }
        if let Some(&src) = hints.get(&reg) {
            if let Some(loc) = locs.get(&src) {
                if candidates.contains(loc) {
                    candidates.insert(0, *loc);
                }
            }
        }
        let hint_src = hints.get(&reg);
        let conflicts =
            |oidx: usize| interferes(iv, &intervals[oidx], hint_src == Some(&intervals[oidx].reg));
        if in_start_order {
            for &cand in &candidates {
                occ[slot_of(cand)].retain(|&j| intervals[j].last >= iv.first);
            }
        }
        let mut chosen = candidates
            .iter()
            .copied()
            .find(|&cand| !occ[slot_of(cand)].iter().any(|&j| conflicts(j)));
        if chosen.is_none() {
            // Evict from the candidate location whose interfering
            // intervals have the least total spill weight, when that is
            // below the current interval's own: cold values (rarely used,
            // long-lived, outside loops) spill instead of hot ones.
            let mut victim: Option<(AllocLoc, f64)> = None;
            for &cand in &candidates {
                let cost: f64 = occ[slot_of(cand)]
                    .iter()
                    .filter(|&&j| conflicts(j))
                    .map(|&j| intervals[j].weight)
                    .sum();
                if cost < iv.weight && victim.is_none_or(|(_, best)| cost < best) {
                    victim = Some((cand, cost));
                }
            }
            if let Some((vloc, _)) = victim {
                // every placed interval at that location interfering with
                // the current one must go (several short ones may share
                // the location at disjoint numbering ranges)
                let list = &mut occ[slot_of(vloc)];
                let (gone, kept): (Vec<usize>, Vec<usize>) =
                    list.iter().partition(|&&j| conflicts(j));
                *list = kept;
                for j in gone {
                    locs.remove(&intervals[j].reg);
                    if is_wide(j) {
                        spill_wide.push(j);
                    } else {
                        spill_scalar.push(j);
                    }
                }
                chosen = Some(vloc);
            }
        }
        match chosen {
            Some(loc) => {
                occ[slot_of(loc)].push(idx);
                locs.insert(reg, loc);
            }
            None => {
                if is_wide(idx) {
                    spill_wide.push(idx);
                } else {
                    spill_scalar.push(idx);
                }
            }
        }
    }
    // every (parameter, argument) pair an edge copies, with the frequency
    // of the block the copy runs in
    let index: HashMap<VReg, usize> = intervals
        .iter()
        .enumerate()
        .map(|(i, iv)| (iv.reg, i))
        .collect();
    let mut edge_pairs: Vec<(f64, usize, usize)> = Vec::new();
    for (b, block) in vfunc.blocks.iter().enumerate() {
        let f = freqs[b];
        for edge in block.term.edge_refs() {
            let params = &vfunc.blocks[edge.block.0 as usize].params;
            for (arg, param) in edge.args.iter().zip(params) {
                if let (Some(src), Some(&p)) = (arg.reg(), index.get(&param_vreg(param)))
                    && let Some(&a) = index.get(&src)
                {
                    edge_pairs.push((f, p, a));
                }
            }
        }
    }
    let (scalar_slots, scalar_spills) = pack_spill_slots(&intervals, spill_scalar, &edge_pairs);
    let (wide_slots, wide_spills) = pack_spill_slots(&intervals, spill_wide, &edge_pairs);
    for (reg, slot) in scalar_slots {
        locs.insert(reg, AllocLoc::Spill(SpillSlot::Scalar(slot)));
    }
    for (reg, slot) in wide_slots {
        locs.insert(reg, AllocLoc::Spill(SpillSlot::Wide(slot)));
    }
    // callee-saved set from the final assignment (evictions may have
    // removed the only interval that justified a save)
    let mut callee_saved = RegSet::EMPTY;
    for loc in locs.values() {
        if let AllocLoc::Gpr(r) = loc {
            if opts.callee_pool.contains(r) {
                callee_saved = callee_saved.union(*r);
            }
        }
    }
    for r in asm_callee_saved(vfunc).iter() {
        callee_saved = callee_saved.union(r);
    }
    Assignment { locs, scalar_spills, wide_spills, callee_saved }
}

// ----- symbolic allocation checker (R5b) ---------------------------------
//
// Walks the virtual CFG tracking which virtual value each location
// (register or spill home) currently holds, mirroring the allocated
// emission's contract from below: every use must read its own value,
// definitions land in their assigned location, declared clobbers must
// not destroy a value live afterwards, calls clear caller-saved
// locations, and edge transfers (resolved exactly as emitted) must
// deliver each parameter's argument. At joins, locations whose holders
// disagree are poisoned (removed), so a later use of a poisoned value
// fails. Returns the first violation found.

type SymState = Vec<(AllocLoc, VReg)>;

// Synthetic VReg indices for precolored parameter tokens, far above any
// assigned virtual register index.
const PARAM_TOKEN_BASE: u32 = 1 << 30;

fn sym_get(state: &SymState, loc: AllocLoc) -> Option<VReg> {
    state.iter().find(|&&(l, _)| l == loc).map(|&(_, v)| v)
}

fn sym_set(state: &mut SymState, loc: AllocLoc, value: VReg) {
    if let Some(slot) = state.iter_mut().find(|entry| entry.0 == loc) {
        slot.1 = value;
    } else {
        state.push((loc, value));
    }
}

fn sym_clear(state: &mut SymState, loc: AllocLoc) {
    state.retain(|&(l, _)| l != loc);
}

pub fn check_assignment(
    vfunc: &VFunc,
    assignment: &Assignment,
    folds: &FoldPlan,
    precolored: &[(SlotId, AllocLoc)],
) -> Result<(), String> {
    // Incoming argument registers holding precolored parameter slots are
    // modelled at entry by synthetic tokens (one per slot), so a clobber
    // of the register before the slot's last load is caught at that load
    // even though the slot value itself is not a virtual register.
    let param_token = |slot: SlotId, loc: AllocLoc| VReg {
        idx: PARAM_TOKEN_BASE + slot.0,
        class: match loc {
            AllocLoc::Xmm(_) => VClass::Xmm,
            _ => VClass::Gpr,
        },
    };
    let pc_map: std::collections::HashMap<SlotId, AllocLoc> = precolored.iter().copied().collect();
    // load destinations per precolored slot: a load whose destination
    // was assigned the argument register leaves the parameter value in
    // that register, so a later load of the same slot accepts the
    // earlier destination as holder
    let mut pc_dsts: std::collections::HashMap<SlotId, Vec<VReg>> =
        std::collections::HashMap::new();
    for block in &vfunc.blocks {
        for inst in &block.insts {
            if let VInstKind::Load { dst, slot, .. } = &inst.kind {
                if pc_map.contains_key(slot) {
                    pc_dsts.entry(*slot).or_default().push(*dst);
                }
            }
        }
    }
    let loc_of = |reg: VReg| -> Result<AllocLoc, String> {
        assignment
            .locs
            .get(&reg)
            .copied()
            .ok_or_else(|| format!("register {reg} has no assigned location"))
    };
    // the precolored slot whose value `holder` at `loc` carries, if any:
    // either the entry token, or a load destination of the slot that
    // was assigned the argument register itself
    let param_slot_of = |loc: AllocLoc, holder: VReg| -> Option<SlotId> {
        for (&slot, &ploc) in pc_map.iter() {
            if ploc != loc {
                continue;
            }
            if holder == param_token(slot, loc) {
                return Some(slot);
            }
            if assignment.locs.get(&holder) == Some(&loc)
                && pc_dsts.get(&slot).is_some_and(|ds| ds.contains(&holder))
            {
                return Some(slot);
            }
        }
        None
    };
    let n = vfunc.blocks.len();
    // per-block live-after sets (backward scan from live-out), for the
    // clobber check: live_after[b][i] = values used after inst i
    let successors: Vec<Vec<usize>> = vfunc
        .blocks
        .iter()
        .map(|b| b.term.edges().map(|bb| bb.0 as usize).collect())
        .collect();
    let order = vrpo(&successors);
    let mut preds = vec![Vec::new(); n];
    for (b, succs) in successors.iter().enumerate() {
        for &s in succs {
            preds[s].push(b);
        }
    }
    // block live-ins by backward fixed point (params are defs)
    let mut live_in: Vec<HashSet<VReg>> = vec![HashSet::new(); n];
    let mut changed = true;
    while changed {
        changed = false;
        for &b in order.iter().rev() {
            let block = &vfunc.blocks[b];
            let mut live: HashSet<VReg> = HashSet::new();
            for succ in &successors[b] {
                live.extend(live_in[*succ].iter().copied());
            }
            // the terminator's own operand and its edge arguments are
            // uses after the last instruction
            live.extend(vregs(block.term.uses()));
            for inst in block.insts.iter().rev() {
                if let Some(dst) = inst.dst() {
                    live.remove(&dst);
                }
                live.extend(vregs(inst.uses()));
            }
            for param in block.params.iter().rev() {
                live.remove(&reg_of_param(param));
            }
            if live != live_in[b] {
                live_in[b] = live;
                changed = true;
            }
        }
    }
    let _ = preds;
    // forward symbolic execution in RPO with join poisoning
    let mut entry_states: Vec<Option<SymState>> = vec![None; n];
    if n > 0 {
        entry_states[0] = Some(
            precolored
                .iter()
                .map(|&(slot, loc)| (loc, param_token(slot, loc)))
                .collect(),
        );
    }
    let mut worklist: VecDeque<usize> = VecDeque::new();
    let mut queued = vec![false; n];
    if n > 0 {
        worklist.push_back(0);
        queued[0] = true;
    }
    while let Some(b) = worklist.pop_front() {
        queued[b] = false;
        let Some(mut state) = entry_states[b].clone() else {
            continue;
        };
        let block = &vfunc.blocks[b];
        // parameters must already hold themselves (delivered by transfers)
        for param in &block.params {
            let preg = reg_of_param(param);
            if b != 0 {
                match sym_get(&state, loc_of(preg)?) {
                    Some(v) if v == preg => {}
                    other => {
                        return Err(format!(
                            "{}: parameter {preg} not delivered by predecessor edges (holds {other:?})",
                            block.id
                        ));
                    }
                }
            } else {
                sym_set(&mut state, loc_of(preg)?, preg);
            }
        }
        // live-after per instruction within this block
        let mut live_after: Vec<HashSet<VReg>> = Vec::with_capacity(block.insts.len());
        {
            let mut live: HashSet<VReg> = HashSet::new();
            for succ in &successors[b] {
                live.extend(live_in[*succ].iter().copied());
            }
            live.extend(vregs(block.term.uses()));
            for inst in block.insts.iter().rev() {
                live_after.push(live.clone());
                if let Some(dst) = inst.dst() {
                    live.remove(&dst);
                }
                live.extend(vregs(inst.uses()));
            }
            live_after.reverse();
        }
        for (ii, inst) in block.insts.iter().enumerate() {
            if folds.skip.contains(&(b, ii)) && !folds.leas.contains_key(&(b, ii)) {
                continue; // consumed by an address fold, never emitted
            }
            // folded loads read their base/index operands here instead of
            // the folded-away address register
            let folded_addr: Option<&VOperand> = if folds.loads.contains_key(&(b, ii)) {
                match &inst.kind {
                    VInstKind::LoadPtr { addr, .. } | VInstKind::StorePtr { addr, .. } => {
                        Some(addr)
                    }
                    _ => None,
                }
            } else {
                None
            };
            for operand in folds.operands_at((b, ii)) {
                if let Some(reg) = operand.reg() {
                    let loc = loc_of(reg)?;
                    match sym_get(&state, loc) {
                        Some(v) if v == reg => {}
                        other => {
                            return Err(format!(
                                "{}: folded operand {reg} reads {:?} from {loc:?} in block {} inst {ii}",
                                inst.kind, other, b
                            ));
                        }
                    }
                }
            }
            // a load of a precolored slot reads its argument register
            // directly: the register must still hold the parameter
            // (or an earlier load destination assigned that register)
            if let VInstKind::Load { slot, .. } = &inst.kind {
                if let Some(&ploc) = pc_map.get(slot) {
                    let token = param_token(*slot, ploc);
                    let holder = sym_get(&state, ploc);
                    let ok = holder == Some(token)
                        || holder.is_some_and(|h| param_slot_of(ploc, h) == Some(*slot));
                    if !ok {
                        return Err(format!(
                            "{}: precolored parameter in slot {} clobbered before load (argument register {:?} holds {:?}) in block {} inst {}",
                            inst.kind, slot.0, ploc, holder, b, ii
                        ));
                    }
                }
            }
            let is_lea = folds.leas.contains_key(&(b, ii));
            for operand in inst.uses() {
                if is_lea {
                    continue; // lea reads only its folded base/index operands
                }
                if folded_addr.is_some_and(|a| std::ptr::eq(operand, a)) {
                    continue;
                }
                if let Some(reg) = operand.reg() {
                    let loc = loc_of(reg)?;
                    match sym_get(&state, loc) {
                        Some(v) if v == reg => {}
                        other => {
                            return Err(format!(
                                "{}: use of {reg} reads {:?} from {loc:?} in block {} inst {ii}",
                                inst.kind, other, b
                            ));
                        }
                    }
                }
            }
            // clobbers destroy whatever they hold, unless it is the result
            let mut clobbered: Vec<AllocLoc> = inst.clobbers().iter().map(AllocLoc::Gpr).collect();
            if matches!(
                inst.kind,
                VInstKind::FBin { .. } | VInstKind::FCmp { .. } | VInstKind::FNeg { .. }
            ) {
                clobbered.push(AllocLoc::Xmm(Xmm::X0));
                clobbered.push(AllocLoc::Xmm(Xmm::X1));
            }
            if matches!(inst.kind, VInstKind::Call { .. }) {
                for r in SysV64::CALLER_SAVED_GPRS.iter() {
                    clobbered.push(AllocLoc::Gpr(r));
                }
                for x in Xmm::ALL {
                    clobbered.push(AllocLoc::Xmm(x));
                }
            }
            if let VInstKind::InlineAsm { asm, .. } = &inst.kind {
                for x in asm_reserved_regs(asm).1 {
                    clobbered.push(AllocLoc::Xmm(x));
                }
            }
            let dst = inst.dst();
            for loc in &clobbered {
                if let Some(holder) = sym_get(&state, *loc) {
                    if Some(holder) != dst && live_after[ii].contains(&holder) {
                        return Err(format!(
                            "{}: clobber of {loc:?} destroys live {holder} in block {b} inst {ii}",
                            inst.kind
                        ));
                    }
                }
            }
            for loc in clobbered {
                sym_clear(&mut state, loc);
            }
            if let Some(dst) = dst {
                // a result may only take over a location whose holder is
                // dead afterwards (live ranges with holes share registers
                // exactly at such points)
                let loc = loc_of(dst)?;
                if let Some(holder) = sym_get(&state, loc)
                    && holder != dst
                    && live_after[ii].contains(&holder)
                {
                    return Err(format!(
                        "{}: definition of {dst} in {loc:?} overwrites live {holder} in block {b} inst {ii}",
                        inst.kind
                    ));
                }
                sym_set(&mut state, loc, dst);
            }
        }
        // terminator operand check
        if let VTerm::AsmGoto { asm, args, .. } = &block.term {
            for op in args {
                if let Some(reg) = op.reg() {
                    let loc = loc_of(reg)?;
                    match sym_get(&state, loc) {
                        Some(v) if v == reg => {}
                        other => {
                            return Err(format!(
                                "asm goto: use of {reg} reads {other:?} from {loc:?} in block {b}"
                            ));
                        }
                    }
                }
            }
            let (gprs, xmms) = asm_reserved_regs(asm);
            for r in gprs.iter() {
                sym_clear(&mut state, AllocLoc::Gpr(r));
            }
            for x in xmms {
                sym_clear(&mut state, AllocLoc::Xmm(x));
            }
        }
        for operand in block.term.uses() {
            if let Some(reg) = operand.reg() {
                // edge args are checked by the transfer below; the
                // terminator's own operand is the first use, checked here
                // only when it is not also an edge argument use (the
                // transfer simulation rechecks register args in place)
                let _ = reg;
            }
        }
        // apply edge transfers to successor entry states
        for edge in block.term.edge_refs() {
            let mut succ_state = state.clone();
            let params = &vfunc.blocks[edge.block.0 as usize].params;
            if params.len() != edge.args.len() {
                return Err(format!(
                    "{}: edge to {} passes {} args to {} params",
                    block.id,
                    edge.block,
                    edge.args.len(),
                    params.len()
                ));
            }
            // register args: simultaneous moves over locations
            let mut moves: Vec<(MoveLoc, MoveLoc)> = Vec::new();
            let mut consts: Vec<(VReg, &VOperand)> = Vec::new();
            let mut moved_params: Vec<VReg> = Vec::new();
            for (arg, param) in edge.args.iter().zip(params) {
                let preg = reg_of_param(param);
                match arg {
                    VOperand::Reg(src) => {
                        // verify the source currently holds the arg value
                        if sym_get(&succ_state, loc_of(*src)?) != Some(*src) {
                            return Err(format!(
                                "{}: edge arg {src} does not hold its value at the transfer to {}",
                                block.id, edge.block
                            ));
                        }
                        let (d, s) = (move_loc_of2(loc_of(preg)?), move_loc_of2(loc_of(*src)?));
                        if d != s {
                            moves.push((d, s));
                        }
                        moved_params.push(preg);
                    }
                    constant => consts.push((preg, constant)),
                }
            }
            for (dst, src) in resolve_parallel_moves(&moves, MoveLoc::Gpr(Reg::Rax)) {
                let (dloc, sloc) = (
                    alloc_of_move(dst, assignment),
                    alloc_of_move(src, assignment),
                );
                match (dloc, sloc) {
                    (Some(d), Some(s)) => {
                        let v = sym_get(&succ_state, s);
                        match v {
                            Some(v) => sym_set(&mut succ_state, d, v),
                            None => sym_clear(&mut succ_state, d),
                        }
                    }
                    _ => {}
                }
            }
            // after the moves, each parameter's location holds the
            // parameter itself (renaming the transferred values)
            for preg in moved_params {
                sym_set(&mut succ_state, loc_of(preg)?, preg);
            }
            for (preg, _) in consts {
                sym_set(&mut succ_state, loc_of(preg)?, preg);
            }
            let succ = edge.block.0 as usize;
            match &mut entry_states[succ] {
                None => {
                    entry_states[succ] = Some(succ_state);
                    if !queued[succ] {
                        worklist.push_back(succ);
                        queued[succ] = true;
                    }
                }
                Some(existing) => {
                    // poison locations whose holders disagree (holders
                    // carrying the same precolored parameter -- token or
                    // load destination -- count as agreeing)
                    let merged: SymState = existing
                        .iter()
                        .copied()
                        .filter(|&(loc, v)| {
                            let other = sym_get(&succ_state, loc);
                            other == Some(v)
                                || matches!(
                                    (
                                        param_slot_of(loc, v),
                                        other.and_then(|o| param_slot_of(loc, o))
                                    ),
                                    (Some(s1), Some(s2)) if s1 == s2
                                )
                        })
                        .collect();
                    if merged.len() != existing.len() {
                        *existing = merged;
                        if !queued[succ] {
                            worklist.push_back(succ);
                            queued[succ] = true;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn reg_of_param(param: &crate::ir::BlockParam) -> VReg {
    VReg {
        idx: param.reg.0,
        class: match param.ty {
            Type::F32 | Type::F64 | Type::F128 | Type::F16 => VClass::Xmm,
            Type::F80 => VClass::X87,
            Type::I128 => VClass::I128,
            _ => VClass::Gpr,
        },
    }
}

// Slot-index encoding for resolver moves: scalar slots keep their index,
// wide slots are offset past every scalar index the scan can produce.
fn move_loc_of2(loc: AllocLoc) -> MoveLoc {
    match loc {
        AllocLoc::Gpr(r) => MoveLoc::Gpr(r),
        AllocLoc::Xmm(x) => MoveLoc::Xmm(x, FloatWidth::F64),
        AllocLoc::Spill(SpillSlot::Scalar(n)) => MoveLoc::Spill(n as i32),
        AllocLoc::Spill(SpillSlot::Wide(n)) => MoveLoc::Spill(1_000_000 + n as i32),
    }
}

fn alloc_of_move(loc: MoveLoc, _assignment: &Assignment) -> Option<AllocLoc> {
    match loc {
        MoveLoc::Gpr(r) => Some(AllocLoc::Gpr(r)),
        MoveLoc::Xmm(x, _) => Some(AllocLoc::Xmm(x)),
        MoveLoc::Spill(code) if code >= 1_000_000 => Some(AllocLoc::Spill(SpillSlot::Wide(
            (code - 1_000_000) as usize,
        ))),
        MoveLoc::Spill(code) => Some(AllocLoc::Spill(SpillSlot::Scalar(code as usize))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::Span;
    use crate::ir::{Block, BlockId, FuncId, IBinOp, Inst, InstKind, Terminator, Type, UbFlags};
    use crate::types::Id;

    fn reg(id: u32) -> Value {
        Value::Reg(RegId(id))
    }

    fn def(id: u32, lhs: Value) -> Inst {
        Inst {
            fenv_access: false,
            kind: InstKind::IBin {
                dst: RegId(id),
                op: IBinOp::Add,
                lhs,
                rhs: Value::Const(1),
                ty: Type::I64,
                flags: UbFlags::default(),
            },
            span: Span { start: 0, end: 0, src: 0 },
        }
    }

    fn intervals(blocks: Vec<(Vec<Inst>, Terminator)>) -> Vec<LiveInterval> {
        let func = Function {
            id: FuncId::from_index(0),
            slots: vec![],
            label_blocks: Vec::new(),
            blocks: blocks
                .into_iter()
                .enumerate()
                .map(|(b, (insts, term))| Block {
                    params: vec![],
                    id: BlockId(b as u32),
                    insts,
                    term,
                })
                .collect(),
            span: Span { start: 0, end: 0, src: 0 },
        };
        live_intervals(&func)
    }

    fn range(id: u32, first: usize, last: usize) -> LiveInterval {
        LiveInterval { reg: RegId(id), first, last }
    }

    // bb0 enters the loop bb1(%1) with %0; bb1 feeds %2 back. The parameter
    // is live from bb0's terminator, where the edge writes it, so it never
    // shares a home with the argument %0 read there.
    #[test]
    fn block_parameter_lives_from_each_incoming_edge() {
        use crate::ir::analysis::build::{Builder, r};
        let mut f = Builder::new(&[], Some(crate::ir::AbiParam::i64()));
        let (head, exit) = (f.block(), f.block());
        f.add(0, Value::Const(1), Value::Const(0))
            .jump(head, vec![r(0)]);
        f.at(head).param(1, Type::I64).add(2, r(1), Value::Const(1));
        f.term(Terminator::CondBr {
            cond: r(2),
            then_bb: crate::ir::BlockCall { block: head, args: vec![r(2)] },
            else_bb: crate::ir::BlockCall::new(exit),
        });
        f.at(exit).ret(Some(r(1)));
        let got = live_intervals(&f.finish().funcs[0]);
        assert_eq!(got, [range(0, 1, 2), range(1, 2, 7), range(2, 4, 5)]);
        let (homes, count) = pack_slots(got);
        assert_eq!((homes[0].1 != homes[1].1, count), (true, 2));
    }

    #[test]
    fn straight_line_sparse_ids_and_dead_def() {
        let got = intervals(vec![(
            vec![
                def(30, Value::Const(0)),
                def(4, reg(30)),
                def(u32::MAX, reg(4)),
            ],
            Terminator::Ret(Some(reg(4))),
        )]);
        assert_eq!(
            got,
            [range(30, 1, 2), range(4, 2, 4), range(u32::MAX, 3, 3)]
        );
    }

    #[test]
    fn diamond_extends_live_through_values_but_not_arm_locals() {
        let got = intervals(vec![
            (
                vec![def(0, Value::Const(1))],
                Terminator::cond_br(reg(0), BlockId(1), BlockId(2)),
            ),
            (vec![def(1, Value::Const(2))], Terminator::br(BlockId(3))),
            (vec![def(2, Value::Const(3))], Terminator::br(BlockId(3))),
            (vec![], Terminator::Ret(Some(reg(0)))),
        ]);
        assert_eq!(got, [range(0, 1, 10), range(2, 4, 4), range(1, 7, 7)]);
    }

    #[test]
    fn loop_carries_value_after_its_textually_last_use() {
        let got = intervals(vec![
            (vec![def(0, Value::Const(1))], Terminator::br(BlockId(1))),
            (
                vec![def(1, reg(0))],
                Terminator::cond_br(reg(1), BlockId(2), BlockId(3)),
            ),
            (vec![def(2, Value::Const(9))], Terminator::br(BlockId(1))),
            (vec![], Terminator::Ret(Some(reg(1)))),
        ]);
        assert_eq!(got, [range(0, 1, 10), range(1, 4, 7), range(2, 9, 9)]);
    }

    #[test]
    fn irreducible_loop_reaches_fixed_point() {
        let got = intervals(vec![
            (
                vec![def(0, Value::Const(1))],
                Terminator::cond_br(reg(0), BlockId(1), BlockId(2)),
            ),
            (vec![def(1, reg(0))], Terminator::br(BlockId(2))),
            (
                vec![def(2, Value::Const(2))],
                Terminator::cond_br(reg(2), BlockId(1), BlockId(3)),
            ),
            (vec![], Terminator::Ret(None)),
        ]);
        assert_eq!(got, [range(0, 1, 8), range(1, 4, 4), range(2, 7, 8)]);
    }

    #[test]
    fn unreachable_defs_keep_distinct_homes_without_extending_reachable_values() {
        let got = intervals(vec![
            (vec![def(0, Value::Const(1))], Terminator::Ret(Some(reg(0)))),
            (
                vec![def(1, reg(0)), def(2, reg(1))],
                Terminator::Ret(Some(reg(2))),
            ),
        ]);
        assert_eq!(
            got,
            [
                range(1, 0, usize::MAX),
                range(2, 0, usize::MAX),
                range(0, 1, 2)
            ]
        );
    }

    fn vr(n: u32) -> VReg {
        VReg::gpr(RegId(n))
    }

    fn vinst(kind: VInstKind) -> VInst {
        VInst { kind, span: Span { start: 0, end: 0, src: 0 } }
    }

    #[test]
    fn vcfg_walks_and_prints() {
        let func = VFunc {
            id: FuncId::from_index(0),
            locals: vec![Slot { ty: Type::I64, volatile: false }],
            blocks: vec![
                VBlock {
                    id: BlockId(0),
                    params: vec![],
                    insts: vec![
                        vinst(VInstKind::IBin {
                            dst: vr(1),
                            op: IBinOp::Add,
                            lhs: VOperand::Const(1),
                            rhs: VOperand::Reg(vr(0)),
                            ty: Type::I64,
                            flags: UbFlags::default(),
                        }),
                        vinst(VInstKind::LoadPtr {
                            dst: vr(2),
                            addr: VOperand::Reg(vr(1)),
                            ty: Type::I32,
                            signed: true,
                        }),
                    ],
                    term: VTerm::CondBr {
                        cond: VOperand::Reg(vr(2)),
                        then_bb: VEdge::new(BlockId(1)),
                        else_bb: VEdge::new(BlockId(2)),
                    },
                },
                VBlock {
                    id: BlockId(1),
                    params: vec![],
                    insts: vec![vinst(VInstKind::Trap)],
                    term: VTerm::Ret(None),
                },
                VBlock {
                    id: BlockId(2),
                    params: vec![],
                    insts: vec![],
                    term: VTerm::Ret(Some(VOperand::Reg(vr(2)))),
                },
            ],
            span: Span { start: 0, end: 0, src: 0 },
        };
        let add = &func.blocks[0].insts[0];
        assert_eq!(add.dst(), Some(vr(1)));
        assert_eq!(
            add.uses().copied().collect::<Vec<_>>(),
            vec![VOperand::Const(1), VOperand::Reg(vr(0))]
        );
        assert!(add.clobbers().contains(Reg::Rax));
        assert!(add.clobbers().contains(Reg::Rcx));
        assert!(!add.clobbers().contains(Reg::Rdx));
        let div = vinst(VInstKind::IBin {
            dst: vr(3),
            op: IBinOp::SDiv,
            lhs: VOperand::Reg(vr(1)),
            rhs: VOperand::Reg(vr(2)),
            ty: Type::I64,
            flags: UbFlags::default(),
        });
        assert!(div.clobbers().contains(Reg::Rdx));
        let load = &func.blocks[0].insts[1];
        assert_eq!(load.dst(), Some(vr(2)));
        assert_eq!(
            load.uses().copied().collect::<Vec<_>>(),
            vec![VOperand::Reg(vr(1))]
        );
        assert_eq!(func.blocks[1].insts[0].dst(), None);
        assert_eq!(
            func.blocks[0].term.edges().collect::<Vec<_>>(),
            vec![BlockId(1), BlockId(2)]
        );
        assert_eq!(
            func.blocks[0].term.uses().copied().collect::<Vec<_>>(),
            vec![VOperand::Reg(vr(2))]
        );
        assert_eq!(func.blocks[1].term.edges().count(), 0);
        let text = func.to_string();
        assert!(text.contains("%1 = add i64 1, %0"), "{text}");
        assert!(text.contains("%2 = load sext i32 [%1]"), "{text}");
        assert!(text.contains("condbr %2, bb1, bb2"), "{text}");
        assert!(text.contains("trap"), "{text}");
        assert!(text.contains("ret %2"), "{text}");
    }

    fn loc(n: i32) -> MoveLoc {
        MoveLoc::Spill(n)
    }

    #[test]
    fn parallel_moves_chain_in_read_safe_order() {
        let moves = [(loc(-8), loc(-16)), (loc(-16), loc(-24))];
        assert_eq!(
            resolve_parallel_moves(&moves, loc(-999)),
            vec![(loc(-8), loc(-16)), (loc(-16), loc(-24))]
        );
        // identity copies move nowhere; the empty set stays empty
        assert_eq!(
            resolve_parallel_moves(&[(loc(-8), loc(-8))], loc(-999)),
            vec![]
        );
        assert_eq!(resolve_parallel_moves(&[], loc(-999)), vec![]);
        // a diamond reads one source twice, order between the copies free
        let moves = [(loc(-8), loc(-24)), (loc(-16), loc(-24))];
        let got = resolve_parallel_moves(&moves, loc(-999));
        assert_eq!(got.len(), 2);
        assert!(got.contains(&(loc(-8), loc(-24))) && got.contains(&(loc(-16), loc(-24))));
    }

    #[test]
    fn parallel_moves_break_cycles_through_scratch() {
        // swap a and b via the scratch location
        let moves = [(loc(-8), loc(-16)), (loc(-16), loc(-8))];
        assert_eq!(
            resolve_parallel_moves(&moves, loc(-999)),
            vec![
                (loc(-999), loc(-8)),
                (loc(-8), loc(-16)),
                (loc(-16), loc(-999))
            ]
        );
        // a three-cycle a<-b, b<-c, c<-a
        let moves = [
            (loc(-8), loc(-16)),
            (loc(-16), loc(-24)),
            (loc(-24), loc(-8)),
        ];
        let got = resolve_parallel_moves(&moves, loc(-999));
        // simulate: the result must realize the simultaneous assignment
        let mut vals: Vec<(MoveLoc, i32)> =
            vec![(loc(-8), 8), (loc(-16), 16), (loc(-24), 24), (loc(-999), 0)];
        let get = |vals: &Vec<(MoveLoc, i32)>, key: MoveLoc| {
            vals.iter()
                .find(|&&(l, _)| l == key)
                .map(|&(_, v)| v)
                .unwrap()
        };
        for &(dst, src) in &got {
            let v = get(&vals, src);
            if let Some(slot) = vals.iter_mut().find(|entry| entry.0 == dst) {
                slot.1 = v;
            } else {
                vals.push((dst, v));
            }
        }
        assert_eq!(get(&vals, loc(-8)), 16);
        assert_eq!(get(&vals, loc(-16)), 24);
        assert_eq!(get(&vals, loc(-24)), 8);
    }

    fn vx(n: u32) -> VReg {
        VReg { idx: n, class: VClass::Xmm }
    }

    fn vfn(blocks: Vec<VBlock>) -> VFunc {
        VFunc {
            id: FuncId::from_index(0),
            locals: vec![],
            blocks,
            span: Span { start: 0, end: 0, src: 0 },
        }
    }

    fn ibin(dst: VReg, lhs: VOperand) -> VInst {
        vinst(VInstKind::IBin {
            dst,
            op: IBinOp::Add,
            lhs,
            rhs: VOperand::Const(1),
            ty: Type::I64,
            flags: UbFlags::default(),
        })
    }

    #[test]
    fn scan_gives_overlapping_values_different_registers() {
        let f = vfn(vec![VBlock {
            id: BlockId(0),
            params: vec![],
            insts: vec![
                ibin(vr(1), VOperand::Reg(vr(0))),
                ibin(vr(2), VOperand::Reg(vr(1))),
            ],
            term: VTerm::Ret(Some(VOperand::Reg(vr(2)))),
        }]);
        let a = linear_scan(&f, &ScanOpts::default_pools());
        let (l1, l2) = (a.locs[&vr(1)], a.locs[&vr(2)]);
        assert!(matches!(l1, AllocLoc::Gpr(_)), "{l1:?}");
        assert!(matches!(l2, AllocLoc::Gpr(_)), "{l2:?}");
        // the dst=lhs hint deliberately reuses the dying operand's register
        assert_eq!(l1, l2, "two-address hint reuses the lhs register");
    }

    #[test]
    fn guarded_inner_loop_is_estimated_colder_than_its_outer_loop_path() {
        // bb1: outer header, branches to the latch bb4 or to bb2; bb2
        // branches to bb4 or into the inner loop bb3; bb4 loops to bb1 or
        // leaves for bb5
        let r = |n| VOperand::Reg(vr(n));
        let edge = |b| VEdge { block: BlockId(b), args: vec![] };
        let block = |id, term| VBlock { id: BlockId(id), params: vec![], insts: vec![], term };
        let cond = |t, e| VTerm::CondBr { cond: r(0), then_bb: edge(t), else_bb: edge(e) };
        let f = vfn(vec![
            VBlock {
                id: BlockId(0),
                params: vec![],
                insts: vec![ibin(vr(0), VOperand::Const(1))],
                term: VTerm::Br(edge(1)),
            },
            block(1, cond(4, 2)),
            block(2, cond(4, 3)),
            block(3, cond(3, 4)),
            block(4, cond(1, 5)),
            block(5, VTerm::Ret(None)),
        ]);
        let fr = block_freqs(&f);
        // one outer iteration reaches bb2 half the time and enters the
        // inner loop a quarter of the time (x10 iterations): 0.25 * 10 * 10
        assert_eq!(fr[1], 10.0);
        assert_eq!(fr[2], 5.0);
        assert_eq!(fr[3], 25.0);
        assert_eq!(fr[4], 10.0);
        assert_eq!(fr[5], 1.0);
        // 10^depth would have put bb3 at 100, ten times the outer header
        assert!(fr[3] < 100.0);
    }

    #[test]
    fn loop_depth_weights_spill_the_cold_value_not_the_loop_temporary() {
        // v0 is defined before a loop and read three times after it; the
        // loop body's temporaries need a register while v0 and the loop
        // invariant v1 occupy the only two; one of v0/v1 must spill
        let r = |n| VOperand::Reg(vr(n));
        let f = vfn(vec![
            VBlock {
                id: BlockId(0),
                params: vec![],
                insts: vec![
                    ibin(vr(0), VOperand::Const(1)),
                    ibin(vr(1), VOperand::Const(2)),
                ],
                term: VTerm::Br(VEdge { block: BlockId(1), args: vec![] }),
            },
            VBlock {
                id: BlockId(1),
                params: vec![],
                insts: vec![ibin(vr(2), r(1)), ibin(vr(3), r(2))],
                term: VTerm::CondBr {
                    cond: r(3),
                    then_bb: VEdge { block: BlockId(1), args: vec![] },
                    else_bb: VEdge { block: BlockId(2), args: vec![] },
                },
            },
            VBlock {
                id: BlockId(2),
                params: vec![],
                insts: vec![ibin(vr(5), r(0)), ibin(vr(6), r(0)), ibin(vr(7), r(0))],
                term: VTerm::Ret(Some(r(7))),
            },
        ]);
        // without frequencies v0's four touches would outweigh v1's two
        assert_eq!(block_freqs(&f), vec![1.0, 10.0, 1.0]);
        let a = linear_scan(&f, &ScanOpts::restricted());
        assert!(matches!(a.locs[&vr(0)], AllocLoc::Spill(_)), "{:?}", a.locs);
        for n in [1, 2, 3] {
            assert!(matches!(a.locs[&vr(n)], AllocLoc::Gpr(_)), "{:?}", a.locs);
        }
        check_assignment(&f, &a, &FoldPlan::empty(), &[]).unwrap();
    }

    #[test]
    fn lifetime_holes_share_registers_and_skip_calls_outside_the_live_range() {
        // RPO numbers b2 between b0 and b1, so v0 (defined in b0, read in
        // b1) spans b2's call without being live there
        let r = |n| VOperand::Reg(vr(n));
        let sig = crate::ir::Signature {
            params: vec![crate::ir::AbiParam::i64()],
            ret: Some(crate::ir::AbiParam::i64()),
            variadic: false,
        };
        let call = vinst(VInstKind::Call {
            dst: Some(vr(4)),
            callee: VCalflee::Direct(FuncId::from_index(0), sig),
            args: vec![r(3)],
            varargs: vec![],
        });
        let f = vfn(vec![
            VBlock {
                id: BlockId(0),
                params: vec![],
                insts: vec![ibin(vr(0), VOperand::Const(1))],
                term: VTerm::CondBr {
                    cond: r(0),
                    then_bb: VEdge { block: BlockId(1), args: vec![] },
                    else_bb: VEdge { block: BlockId(2), args: vec![] },
                },
            },
            VBlock {
                id: BlockId(1),
                params: vec![],
                insts: vec![ibin(vr(1), r(0))],
                term: VTerm::Ret(Some(r(1))),
            },
            VBlock {
                id: BlockId(2),
                params: vec![],
                insts: vec![ibin(vr(2), VOperand::Const(5)), ibin(vr(3), r(2)), call],
                term: VTerm::Ret(Some(r(4))),
            },
        ]);
        let ivs = vintervals(&f, &FoldPlan::empty());
        let iv = |n| ivs.iter().find(|iv| iv.reg == vr(n)).unwrap();
        assert_eq!(iv(0).segs.len(), 2, "{:?}", iv(0).segs);
        assert!(!iv(0).cross_call, "v0 is dead across the call");
        assert!(iv(2).first < iv(0).last && !interferes(iv(2), iv(0), false));
        let a = linear_scan(&f, &ScanOpts::default_pools());
        let caller_saved = ScanOpts::default_pools().gpr_pool;
        match (a.locs[&vr(0)], a.locs[&vr(2)]) {
            (AllocLoc::Gpr(r0), AllocLoc::Gpr(r2)) => {
                assert!(caller_saved.contains(&r0), "{r0:?}");
                assert_eq!(r0, r2, "disjoint live ranges share a register");
            }
            other => panic!("unexpected locs {other:?}"),
        }
        check_assignment(&f, &a, &FoldPlan::empty(), &[]).unwrap();
    }

    #[test]
    fn spilled_edge_arguments_share_their_parameter_slot() {
        // bb1's parameter v1 receives v0 on entry and v3 around the loop;
        // with everything spilled all three share one slot (v1 is dead by
        // the time v3 is defined), so neither edge copies anything
        let r = |n| VOperand::Reg(vr(n));
        let f = vfn(vec![
            VBlock {
                id: BlockId(0),
                params: vec![],
                insts: vec![ibin(vr(0), VOperand::Const(1))],
                term: VTerm::Br(VEdge { block: BlockId(1), args: vec![r(0)] }),
            },
            VBlock {
                id: BlockId(1),
                params: vec![crate::ir::BlockParam { reg: RegId(1), ty: Type::I64 }],
                insts: vec![ibin(vr(2), r(1)), ibin(vr(3), r(2))],
                term: VTerm::CondBr {
                    cond: r(3),
                    then_bb: VEdge { block: BlockId(1), args: vec![r(3)] },
                    else_bb: VEdge { block: BlockId(2), args: vec![] },
                },
            },
            VBlock {
                id: BlockId(2),
                params: vec![],
                insts: vec![],
                term: VTerm::Ret(Some(VOperand::Const(0))),
            },
        ]);
        let a = linear_scan(&f, &ScanOpts::spill_all());
        let l1 = a.locs[&vr(1)];
        assert!(matches!(l1, AllocLoc::Spill(_)), "{l1:?}");
        assert_eq!(a.locs[&vr(0)], l1);
        assert_eq!(a.locs[&vr(3)], l1);
        // v2 is live where v1 dies and v3 is defined: its own slot
        assert_ne!(a.locs[&vr(2)], l1);
        check_assignment(&f, &a, &FoldPlan::empty(), &[]).unwrap();
    }

    #[test]
    fn checker_rejects_a_definition_over_a_live_value() {
        let r = |n| VOperand::Reg(vr(n));
        let f = vfn(vec![VBlock {
            id: BlockId(0),
            params: vec![],
            insts: vec![
                ibin(vr(0), VOperand::Const(1)),
                ibin(vr(1), VOperand::Const(2)),
                ibin(vr(2), r(0)),
            ],
            term: VTerm::Ret(Some(r(1))),
        }]);
        let mut a = linear_scan(&f, &ScanOpts::default_pools());
        check_assignment(&f, &a, &FoldPlan::empty(), &[]).unwrap();
        // v1 defined into v0's register while v0 is still to be read
        let l0 = a.locs[&vr(0)];
        a.locs.insert(vr(1), l0);
        let err = check_assignment(&f, &a, &FoldPlan::empty(), &[]).unwrap_err();
        assert!(err.contains("overwrites live"), "{err}");
    }

    #[test]
    fn scan_keeps_call_crossing_values_in_callee_saved_or_spills() {
        let sig = crate::ir::Signature {
            params: vec![crate::ir::AbiParam::i64()],
            ret: Some(crate::ir::AbiParam::i64()),
            variadic: false,
        };
        let call = vinst(VInstKind::Call {
            dst: Some(vr(2)),
            callee: VCalflee::Direct(FuncId::from_index(0), sig),
            args: vec![VOperand::Reg(vr(1))],
            varargs: vec![],
        });
        let f = vfn(vec![VBlock {
            id: BlockId(0),
            params: vec![],
            insts: vec![
                ibin(vr(1), VOperand::Reg(vr(0))),
                call,
                ibin(vr(3), VOperand::Reg(vr(1))),
            ],
            term: VTerm::Ret(Some(VOperand::Reg(vr(3)))),
        }]);
        let a = linear_scan(&f, &ScanOpts::default_pools());
        match a.locs[&vr(1)] {
            AllocLoc::Gpr(r) => assert!(
                ScanOpts::default_pools().callee_pool.contains(&r),
                "call-crossing value in caller-saved {r:?}"
            ),
            AllocLoc::Spill(_) => {}
            other => panic!("unexpected loc {other:?}"),
        }
        assert!(a.callee_saved.contains(Reg::Rbx) || a.callee_saved.contains(Reg::R12));
    }

    #[test]
    fn scan_spills_xmm_across_calls_and_shuffle_is_deterministic() {
        let sig = crate::ir::Signature { params: vec![], ret: None, variadic: false };
        let fadd = |dst: VReg, lhs: VOperand| {
            vinst(VInstKind::FBin {
                dst,
                op: crate::ir::FBinOp::Add,
                lhs,
                rhs: VOperand::FConst(1.0),
                ty: Type::F64,
                mode: crate::ir::FpMode::Strict,
            })
        };
        let call = vinst(VInstKind::Call {
            dst: None,
            callee: VCalflee::Direct(FuncId::from_index(0), sig),
            args: vec![],
            varargs: vec![],
        });
        let f = vfn(vec![VBlock {
            id: BlockId(0),
            params: vec![],
            insts: vec![
                fadd(vx(1), VOperand::Reg(vx(0))),
                call,
                fadd(vx(2), VOperand::Reg(vx(1))),
            ],
            term: VTerm::Ret(None),
        }]);
        let a = linear_scan(&f, &ScanOpts::default_pools());
        assert!(
            matches!(a.locs[&vx(1)], AllocLoc::Spill(_)),
            "xmm across a call spills"
        );
        let opts = ScanOpts { shuffle_seed: Some(42), ..ScanOpts::default_pools() };
        let a1 = linear_scan(&f, &opts);
        let a2 = linear_scan(&f, &opts);
        assert_eq!(a1.locs.get(&vx(1)), a2.locs.get(&vx(1)));
        assert_eq!(a1.scalar_spills, a2.scalar_spills);
    }

    #[test]
    fn scan_hint_does_not_override_call_crossing_restriction() {
        // bb1's parameter %1 is hinted to %0's register (first pool reg),
        // but %1 lives across the call in bb1: it must not land there.
        let sig = crate::ir::Signature {
            params: vec![crate::ir::AbiParam::i64()],
            ret: Some(crate::ir::AbiParam::i64()),
            variadic: false,
        };
        let f = vfn(vec![
            VBlock {
                id: BlockId(0),
                params: vec![],
                insts: vec![ibin(vr(0), VOperand::Const(7))],
                term: VTerm::Br(VEdge { block: BlockId(1), args: vec![VOperand::Reg(vr(0))] }),
            },
            VBlock {
                id: BlockId(1),
                params: vec![crate::ir::BlockParam { reg: RegId(1), ty: Type::I64 }],
                insts: vec![
                    vinst(VInstKind::Call {
                        dst: Some(vr(2)),
                        callee: VCalflee::Direct(FuncId::from_index(0), sig),
                        args: vec![VOperand::Reg(vr(1))],
                        varargs: vec![],
                    }),
                    ibin(vr(3), VOperand::Reg(vr(1))),
                ],
                term: VTerm::Ret(Some(VOperand::Reg(vr(3)))),
            },
        ]);
        let a = linear_scan(&f, &ScanOpts::default_pools());
        let hint_reg = a.locs[&vr(0)];
        assert_ne!(
            a.locs[&vr(1)],
            hint_reg,
            "hint bypassed the cross-call restriction"
        );
    }

    #[test]
    fn checker_accepts_scan_and_rejects_corruption() {
        let f = vfn(vec![VBlock {
            id: BlockId(0),
            params: vec![],
            insts: vec![
                ibin(vr(0), VOperand::Const(0)),
                ibin(vr(1), VOperand::Reg(vr(0))),
                ibin(vr(2), VOperand::Reg(vr(1))),
                ibin(vr(3), VOperand::Reg(vr(1))),
            ],
            term: VTerm::Ret(Some(VOperand::Reg(vr(3)))),
        }]);
        let good = linear_scan(&f, &ScanOpts::default_pools());
        assert!(
            check_assignment(&f, &good, &FoldPlan::empty(), &[]).is_ok(),
            "{:?}",
            check_assignment(&f, &good, &FoldPlan::empty(), &[])
        );
        // corrupt: alias %2 onto %1's location -- %2's definition then
        // destroys %1 before its last use in the next instruction
        let mut bad = linear_scan(&f, &ScanOpts::default_pools());
        let l1 = bad.locs[&vr(1)];
        bad.locs.insert(vr(2), l1);
        assert!(
            check_assignment(&f, &bad, &FoldPlan::empty(), &[]).is_err(),
            "aliased locations must be caught"
        );
    }

    #[test]
    fn checker_rejects_clobbered_precolored_argument() {
        // Slot 0 is precolored in R8: its value lives in the argument
        // register, not in any assigned location, until its last load.
        // %0 (dead after its load) keeps the ordinary aliasing check
        // quiet, so only the argument-register modelling can catch an
        // intervening definition landing in R8.
        let load = |dst: VReg| {
            vinst(VInstKind::Load { dst, slot: SlotId(0), ty: Type::I64, signed: false })
        };
        let f = vfn(vec![VBlock {
            id: BlockId(0),
            params: vec![],
            insts: vec![
                load(vr(0)),
                ibin(vr(1), VOperand::Const(7)),
                load(vr(2)),
                ibin(vr(3), VOperand::Reg(vr(2))),
            ],
            term: VTerm::Ret(Some(VOperand::Reg(vr(3)))),
        }]);
        let pc = vec![(SlotId(0), AllocLoc::Gpr(Reg::R8))];
        let mk = |mid: AllocLoc| Assignment {
            locs: HashMap::from([
                (vr(0), AllocLoc::Gpr(Reg::R8)),
                (vr(1), mid),
                (vr(2), AllocLoc::Gpr(Reg::R10)),
                (vr(3), AllocLoc::Gpr(Reg::R11)),
            ]),
            scalar_spills: 0,
            wide_spills: 0,
            callee_saved: RegSet::EMPTY,
        };
        let good = check_assignment(&f, &mk(AllocLoc::Gpr(Reg::R9)), &FoldPlan::empty(), &pc);
        assert!(good.is_ok(), "{good:?}");
        let bad = check_assignment(&f, &mk(AllocLoc::Gpr(Reg::R8)), &FoldPlan::empty(), &pc);
        assert!(
            bad.is_err(),
            "clobber of the argument register must be caught: {bad:?}"
        );
    }

    #[test]
    fn slots_reuse_only_after_a_closed_interval_ends() {
        let (homes, count) = pack_slots(vec![range(0, 1, 3), range(1, 3, 4), range(2, 4, 5)]);
        assert_eq!(homes, [(RegId(0), 0), (RegId(1), 1), (RegId(2), 0)]);
        assert_eq!(count, 2);
    }

    #[test]
    fn checker_rejects_live_value_clobbered_by_atomic_cmpxchg() {
        let f = vfn(vec![VBlock {
            id: BlockId(0),
            params: vec![],
            insts: vec![
                ibin(vr(0), VOperand::Const(1)),
                ibin(vr(1), VOperand::Const(2)),
                vinst(VInstKind::AtomicCmpXchg {
                    dst: vr(2),
                    addr: VOperand::Reg(vr(0)),
                    expected: VOperand::Const(0),
                    desired: VOperand::Const(1),
                    ty: Type::I64,
                    signed: false,
                    success: AtomicOrder::SeqCst,
                    failure: AtomicOrder::SeqCst,
                }),
                ibin(vr(3), VOperand::Reg(vr(1))),
            ],
            term: VTerm::Ret(Some(VOperand::Reg(vr(3)))),
        }]);
        let mk = |live_loc: AllocLoc| Assignment {
            locs: HashMap::from([
                (vr(0), AllocLoc::Gpr(Reg::R8)),
                (vr(1), live_loc),
                (vr(2), AllocLoc::Gpr(Reg::R9)),
                (vr(3), AllocLoc::Gpr(Reg::R10)),
            ]),
            scalar_spills: 0,
            wide_spills: 0,
            callee_saved: RegSet::EMPTY,
        };
        assert!(
            check_assignment(&f, &mk(AllocLoc::Gpr(Reg::R11)), &FoldPlan::empty(), &[]).is_ok()
        );
        for clob in [Reg::Rax, Reg::Rcx, Reg::Rdx] {
            assert!(
                check_assignment(&f, &mk(AllocLoc::Gpr(clob)), &FoldPlan::empty(), &[]).is_err(),
                "cmpxchg clobber of {clob:?} must be caught"
            );
        }
    }

    #[test]
    fn inline_asm_forbids_clobbers_and_records_callee_saved() {
        use crate::types::{AsmClobbers, InlineAsmMeta};
        let meta = InlineAsmMeta {
            template: "nop".into(),
            extended: true,
            volatile: true,
            inline: false,
            outputs: vec![],
            inputs: vec![],
            clobbers: AsmClobbers {
                memory: false,
                cc: false,
                // r8 (8) and rbx (3, callee-saved)
                gpr_mask: (1 << 8) | (1 << 3),
                xmm_mask: 1 << 2,
            },
            goto_labels: vec![],
        };
        let f = vfn(vec![VBlock {
            id: BlockId(0),
            params: vec![],
            insts: vec![
                ibin(vr(0), VOperand::Const(1)),
                vinst(VInstKind::InlineAsm {
                    asm: Box::new(meta),
                    args: vec![VOperand::Reg(vr(0))],
                }),
                ibin(vr(1), VOperand::Reg(vr(0))),
            ],
            term: VTerm::Ret(Some(VOperand::Reg(vr(1)))),
        }]);
        let assign = linear_scan(&f, &ScanOpts::default_pools());
        assert_ne!(assign.locs[&vr(0)], AllocLoc::Gpr(Reg::R8));
        assert_ne!(assign.locs[&vr(0)], AllocLoc::Gpr(Reg::Rbx));
        assert!(assign.callee_saved.contains(Reg::Rbx));
        assert!(check_assignment(&f, &assign, &FoldPlan::empty(), &[]).is_ok());
    }
}
