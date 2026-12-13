//! Frame layout and spill-everything instruction selection (BB IR → `MProgram`).
//!
//! Callee prologue parameter saves, caller argument marshalling, and return
//! value moves all consume the `CallConv` transport plan instead of embedding
//! calling-convention register order or stack alignment rules here.

use std::num::NonZeroI32;

use anyhow::anyhow;

use super::abi::{AbiNorm, ArgLoc, CallConv, RetLoc, StackSlot, SysV64, TransportPlan};
use super::machine::{
    AluOp, Cc, Extend, FrameOffset, FrameSize, IncomingOffset, LabelId, LoadMode, MFunc, MInst,
    MProgram, Mem, NarrowWidth, OutgoingOffset, Reg, ScalarWidth, ShiftOp,
};
use crate::diagnostic::{Error, Span};
use crate::ir::{
    self, CastKind, FuncDecl, FuncId, IBinOp, IPred, IdMap, IdTable, InstKind, SlotId, Terminator,
    Value,
};

type Result<T> = std::result::Result<T, Error>;

/// Single owner of stack-frame offsets for one function: fixed 8-byte SSA
/// spill slots at `[rbp - 8*(v+1)]`, sized/aligned local objects below them,
/// incoming stack parameters above `rbp`, and a fixed outgoing call-argument
/// area at `[rsp + 0..outgoing]` sized to the maximum over the function's calls.
#[derive(Debug, Clone)]
pub struct FrameLayout {
    spills: u32,
    locals: Vec<FrameOffset>,
    incoming: usize,
    outgoing: usize,
    size: i32,
}

impl FrameLayout {
    // System V AMD64 psABI §3.2.2 Figure 3.3: saved `rbp` (8 B) + return
    // address (8 B) sit between `rbp` and the first incoming stack argument.
    const INCOMING_ARG_BASE: i32 = 16;

    pub fn compute<'a, R: 'a>(
        func: &ir::Function,
        callee: &TransportPlan<R>,
        calls: impl IntoIterator<Item = &'a TransportPlan<R>>,
    ) -> Result<Self> {
        let spills = func
            .blocks
            .iter()
            .flat_map(|b| b.insts.iter())
            .filter_map(|i| i.dst())
            .map(|d| d + 1)
            .max()
            .unwrap_or(0);
        // Frame and stack-argument accesses use disp32 relative to `rbp`/`rsp`;
        // accumulate in `usize` so huge objects cannot wrap past the `i32` limit.
        let too_large = || diag(&func.span, "stack frame too large (over 2 GiB)");
        let incoming = callee.stack_arg_bytes;
        let max_incoming_disp = (Self::INCOMING_ARG_BASE as usize)
            .checked_add(incoming)
            .ok_or_else(too_large)?;
        if i32::try_from(max_incoming_disp).is_err() {
            return Err(too_large());
        }
        let mut used = spills as usize * 8;
        let mut locals = Vec::with_capacity(func.slots.len());
        for ty in &func.slots {
            used = (used + ty.size()).next_multiple_of(ty.align());
            let neg = -i32::try_from(used).map_err(|_| too_large())?;
            locals.push(FrameOffset::new(neg));
        }
        let outgoing = calls
            .into_iter()
            .map(|p| p.stack_arg_bytes)
            .max()
            .unwrap_or(0);
        let total = used.checked_add(outgoing).ok_or_else(too_large)?;
        let aligned = total
            .checked_next_multiple_of(callee.stack_align)
            .ok_or_else(too_large)?;
        let size = i32::try_from(aligned).map_err(|_| too_large())?;
        Ok(Self { spills, locals, incoming, outgoing, size })
    }

    pub fn spill(&self, reg: u32) -> FrameOffset {
        debug_assert!(reg < self.spills, "spill register %{reg} out of bounds");
        FrameOffset::new(-8 * (reg as i32 + 1))
    }

    pub fn local(&self, slot: SlotId) -> FrameOffset {
        self.locals[slot.0 as usize]
    }

    pub fn incoming(&self, slot: StackSlot) -> IncomingOffset {
        debug_assert!(
            slot.end() <= self.incoming,
            "incoming stack argument {slot:?} exceeds callee argument area ({} B)",
            self.incoming
        );
        IncomingOffset::new(Self::INCOMING_ARG_BASE + slot.offset() as i32)
    }

    pub fn outgoing(&self, slot: StackSlot) -> OutgoingOffset {
        debug_assert!(
            slot.end() <= self.outgoing,
            "outgoing stack argument {slot:?} exceeds reserved outgoing area ({} B)",
            self.outgoing
        );
        OutgoingOffset::new(slot.offset() as i32)
    }

    pub fn alloc_size(&self) -> Option<FrameSize> {
        NonZeroI32::new(self.size).map(FrameSize::new)
    }

    pub fn size(&self) -> i32 {
        self.size
    }
}

pub fn select_program(program: &ir::Program) -> Result<MProgram> {
    select_program_with(program, &SysV64)
}

pub fn select_program_with<C: CallConv<Reg = Reg>>(
    program: &ir::Program,
    abi: &C,
) -> Result<MProgram> {
    let funcs = program
        .funcs
        .iter()
        .map(|f| select_function(f, &program.decls, abi))
        .collect::<Result<Vec<_>>>()?;
    Ok(MProgram { funcs })
}

fn select_function<C: CallConv<Reg = Reg>>(
    func: &ir::Function,
    decls: &IdTable<FuncId, FuncDecl>,
    abi: &C,
) -> Result<MFunc> {
    let decl = &decls[func.id];
    let plan = abi
        .classify(&decl.sig)
        .map_err(|e| diag(&func.span, &e.to_string()))?;
    let mut call_plans: IdMap<FuncId, TransportPlan<Reg>> = IdMap::new();
    for block in &func.blocks {
        for inst in &block.insts {
            if let InstKind::Call { callee, .. } = &inst.kind
                && !call_plans.contains(*callee)
            {
                let call_plan = abi
                    .classify(&decls[*callee].sig)
                    .map_err(|e| diag(&inst.span, &e.to_string()))?;
                call_plans.insert(*callee, call_plan);
            }
        }
    }
    let frame = FrameLayout::compute(func, &plan, call_plans.values())?;
    let sel = FuncSel { func, decls, frame, plan, call_plans };
    let insts = sel.select()?;
    Ok(MFunc { name: decl.name.clone(), frame_size: sel.frame.size(), insts })
}

struct FuncSel<'a> {
    func: &'a ir::Function,
    decls: &'a IdTable<FuncId, FuncDecl>,
    frame: FrameLayout,
    plan: TransportPlan<Reg>,
    call_plans: IdMap<FuncId, TransportPlan<Reg>>,
}

impl<'a> FuncSel<'a> {
    fn select(&self) -> Result<Vec<MInst>> {
        let mut code = vec![MInst::PushRbp, MInst::MovRbpRsp];
        if let Some(size) = self.frame.alloc_size() {
            code.push(MInst::SubRsp(size));
        }
        // Save register parameters before loading stack parameters through
        // `rax` so a convention that passes a register argument in `rax`
        // cannot be clobbered. Each parameter is stored at its scalar `width`;
        // typed loads canonicalize narrow values without relying on high bits
        // of registers or eightbyte slots (psABI §3.2.3).
        for (i, loc) in self.plan.args.iter().enumerate() {
            if let ArgLoc::Reg { reg, width, .. } = *loc {
                code.push(MInst::Store {
                    addr: Mem::Frame(self.frame.local(SlotId(i as u32))),
                    src: reg,
                    width,
                });
            }
        }
        for (i, loc) in self.plan.args.iter().enumerate() {
            if let ArgLoc::Stack { slot, width, .. } = *loc {
                code.push(MInst::Load {
                    dst: Reg::Rax,
                    addr: Mem::Incoming(self.frame.incoming(slot)),
                    mode: LoadMode::Qword,
                });
                code.push(MInst::Store {
                    addr: Mem::Frame(self.frame.local(SlotId(i as u32))),
                    src: Reg::Rax,
                    width,
                });
            }
        }
        for block in &self.func.blocks {
            code.push(MInst::Label(LabelId(block.id.0)));
            for inst in &block.insts {
                self.inst(inst, &mut code)?;
            }
            self.term(&block.term, &mut code)?;
        }
        Ok(code)
    }

    fn load_val(&self, v: &Value, reg: Reg, code: &mut Vec<MInst>) -> Result<()> {
        match *v {
            Value::Const(imm) => code.push(MInst::MovImm { dst: reg, imm }),
            Value::Reg(n) => code.push(MInst::Load {
                dst: reg,
                addr: Mem::Frame(self.frame.spill(n)),
                mode: LoadMode::Qword,
            }),
            Value::FConst(_) => {
                return Err(diag(
                    &self.func.span,
                    "floating-point operands are not yet supported in codegen (TBD)",
                ));
            }
        }
        Ok(())
    }

    fn store_spill(&self, dst: u32, src: Reg, code: &mut Vec<MInst>) {
        code.push(MInst::Store {
            addr: Mem::Frame(self.frame.spill(dst)),
            src,
            width: ScalarWidth::B8,
        });
    }

    fn inst(&self, inst: &ir::Inst, code: &mut Vec<MInst>) -> Result<()> {
        match &inst.kind {
            InstKind::IBin { dst, op, lhs, rhs, .. } => {
                self.load_val(lhs, Reg::Rax, code)?;
                self.load_val(rhs, Reg::Rcx, code)?;
                let result = match op {
                    IBinOp::Add => {
                        code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rax, src: Reg::Rcx });
                        Reg::Rax
                    }
                    IBinOp::Sub => {
                        code.push(MInst::Alu { op: AluOp::Sub, dst: Reg::Rax, src: Reg::Rcx });
                        Reg::Rax
                    }
                    IBinOp::Mul => {
                        code.push(MInst::IMul { dst: Reg::Rax, src: Reg::Rcx });
                        Reg::Rax
                    }
                    IBinOp::SDiv => {
                        code.push(MInst::Cqo);
                        code.push(MInst::Idiv { src: Reg::Rcx });
                        Reg::Rax
                    }
                    IBinOp::SRem => {
                        code.push(MInst::Cqo);
                        code.push(MInst::Idiv { src: Reg::Rcx });
                        Reg::Rdx
                    }
                    IBinOp::UDiv => {
                        code.push(MInst::Alu { op: AluOp::Xor, dst: Reg::Rdx, src: Reg::Rdx });
                        code.push(MInst::Div { src: Reg::Rcx });
                        Reg::Rax
                    }
                    IBinOp::URem => {
                        code.push(MInst::Alu { op: AluOp::Xor, dst: Reg::Rdx, src: Reg::Rdx });
                        code.push(MInst::Div { src: Reg::Rcx });
                        Reg::Rdx
                    }
                    IBinOp::And => {
                        code.push(MInst::Alu { op: AluOp::And, dst: Reg::Rax, src: Reg::Rcx });
                        Reg::Rax
                    }
                    IBinOp::Or => {
                        code.push(MInst::Alu { op: AluOp::Or, dst: Reg::Rax, src: Reg::Rcx });
                        Reg::Rax
                    }
                    IBinOp::Xor => {
                        code.push(MInst::Alu { op: AluOp::Xor, dst: Reg::Rax, src: Reg::Rcx });
                        Reg::Rax
                    }
                    IBinOp::Shl => {
                        code.push(MInst::Shift { op: ShiftOp::Shl, dst: Reg::Rax });
                        Reg::Rax
                    }
                    IBinOp::AShr => {
                        code.push(MInst::Shift { op: ShiftOp::Sar, dst: Reg::Rax });
                        Reg::Rax
                    }
                    IBinOp::LShr => {
                        code.push(MInst::Shift { op: ShiftOp::Shr, dst: Reg::Rax });
                        Reg::Rax
                    }
                };
                self.store_spill(*dst, result, code);
                Ok(())
            }
            InstKind::ICmp { dst, pred, lhs, rhs, .. } => {
                self.load_val(lhs, Reg::Rax, code)?;
                self.load_val(rhs, Reg::Rcx, code)?;
                code.push(MInst::Alu { op: AluOp::Cmp, dst: Reg::Rax, src: Reg::Rcx });
                code.push(MInst::SetCc { cc: cc_of(*pred), dst: Reg::Rax });
                code.push(MInst::Extend {
                    dst: Reg::Rax,
                    src: Reg::Rax,
                    width: NarrowWidth::B1,
                    ext: Extend::Zero,
                });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::Convert { dst, kind, val } => {
                self.load_val(val, Reg::Rax, code)?;
                let (width, ext) = extend_of(*kind);
                code.push(MInst::Extend { dst: Reg::Rax, src: Reg::Rax, width, ext });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::Load { dst, slot, ty, signed } => {
                let mode = LoadMode::from_access(ty.size(), *signed)
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar load width"))?;
                code.push(MInst::Load {
                    dst: Reg::Rax,
                    addr: Mem::Frame(self.frame.local(*slot)),
                    mode,
                });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::Store { slot, val, ty } => {
                let width = ScalarWidth::from_bytes(ty.size())
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar store width"))?;
                self.load_val(val, Reg::Rax, code)?;
                code.push(MInst::Store {
                    addr: Mem::Frame(self.frame.local(*slot)),
                    src: Reg::Rax,
                    width,
                });
                Ok(())
            }
            InstKind::SlotAddr { dst, slot } => {
                code.push(MInst::LeaFrame { dst: Reg::Rax, offset: self.frame.local(*slot) });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::LoadPtr { dst, addr, ty, signed } => {
                let mode = LoadMode::from_access(ty.size(), *signed)
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar load width"))?;
                self.load_val(addr, Reg::Rcx, code)?;
                code.push(MInst::Load { dst: Reg::Rax, addr: Mem::Indirect(Reg::Rcx), mode });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::StorePtr { addr, val, ty } => {
                let width = ScalarWidth::from_bytes(ty.size())
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar store width"))?;
                self.load_val(val, Reg::Rax, code)?;
                self.load_val(addr, Reg::Rcx, code)?;
                code.push(MInst::Store { addr: Mem::Indirect(Reg::Rcx), src: Reg::Rax, width });
                Ok(())
            }
            InstKind::Call { dst, callee, args } => {
                let call_plan = &self.call_plans[*callee];
                let callee_name = &self.decls[*callee].name;
                // Marshall stack arguments via `rax` before populating argument
                // registers so scratch use cannot clobber any register argument.
                for (arg, loc) in args.iter().zip(&call_plan.args) {
                    if let ArgLoc::Stack { slot, caller_norm, .. } = *loc {
                        self.load_val(arg, Reg::Rax, code)?;
                        emit_norm(Reg::Rax, caller_norm, code);
                        code.push(MInst::Store {
                            addr: Mem::Outgoing(self.frame.outgoing(slot)),
                            src: Reg::Rax,
                            width: slot.slot_width(),
                        });
                    }
                }
                for (arg, loc) in args.iter().zip(&call_plan.args) {
                    if let ArgLoc::Reg { reg, caller_norm, .. } = *loc {
                        self.load_val(arg, reg, code)?;
                        emit_norm(reg, caller_norm, code);
                    }
                }
                code.push(MInst::Call { callee: callee_name.clone() });
                match (*dst, call_plan.ret) {
                    (Some(dst), RetLoc::Reg { reg, caller_norm, .. }) => {
                        emit_norm(reg, caller_norm, code);
                        self.store_spill(dst, reg, code);
                    }
                    (None, RetLoc::Void) => {}
                    _ => {
                        return Err(diag(
                            &inst.span,
                            "internal: call result does not match ABI return plan",
                        ));
                    }
                }
                Ok(())
            }
        }
    }

    fn term(&self, term: &Terminator, code: &mut Vec<MInst>) -> Result<()> {
        match term {
            Terminator::Ret(v) => {
                match (v, self.plan.ret) {
                    (Some(v), RetLoc::Reg { reg, .. }) => {
                        self.load_val(v, reg, code)?;
                    }
                    (None, RetLoc::Void) | (None, RetLoc::Reg { .. }) => {}
                    (Some(_), RetLoc::Void) => {
                        return Err(diag(
                            &self.func.span,
                            "internal: value returned from a void function",
                        ));
                    }
                }
                code.push(MInst::Leave);
                code.push(MInst::Ret);
            }
            Terminator::Br(bb) => code.push(MInst::Jmp(LabelId(bb.0))),
            Terminator::CondBr { cond, then_bb, else_bb } => {
                self.load_val(cond, Reg::Rax, code)?;
                code.push(MInst::Test { a: Reg::Rax, b: Reg::Rax });
                code.push(MInst::JmpCc { cc: Cc::Ne, target: LabelId(then_bb.0) });
                code.push(MInst::Jmp(LabelId(else_bb.0)));
            }
        }
        Ok(())
    }
}

fn emit_norm(reg: Reg, norm: AbiNorm, code: &mut Vec<MInst>) {
    if let AbiNorm::Extend { width, ext } = norm {
        code.push(MInst::Extend { dst: reg, src: reg, width, ext });
    }
}

fn cc_of(pred: IPred) -> Cc {
    match pred {
        IPred::Eq => Cc::E,
        IPred::Ne => Cc::Ne,
        IPred::SLt => Cc::L,
        IPred::SLe => Cc::Le,
        IPred::SGt => Cc::G,
        IPred::SGe => Cc::Ge,
        IPred::ULt => Cc::B,
        IPred::ULe => Cc::Be,
        IPred::UGt => Cc::A,
        IPred::UGe => Cc::Ae,
    }
}

fn extend_of(kind: CastKind) -> (NarrowWidth, Extend) {
    match kind {
        CastKind::Sext8 => (NarrowWidth::B1, Extend::Sign),
        CastKind::Zext8 => (NarrowWidth::B1, Extend::Zero),
        CastKind::Sext16 => (NarrowWidth::B2, Extend::Sign),
        CastKind::Zext16 => (NarrowWidth::B2, Extend::Zero),
        CastKind::Sext32 => (NarrowWidth::B4, Extend::Sign),
        CastKind::Zext32 => (NarrowWidth::B4, Extend::Zero),
    }
}

fn diag(span: &Span, msg: &str) -> Error {
    span.clone().into_error(anyhow!("{msg}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{
        AbiParam, Block, BlockId, Function, Inst, NarrowInt, Program, Signature, Type,
    };

    fn span() -> Span {
        Span { start: 0, end: 0, src: 0 }
    }

    #[test]
    fn selects_seven_param_callee_and_nine_arg_caller() {
        let mut decls = IdTable::new();
        let seven_id = decls.push(FuncDecl {
            name: "seven".into(),
            sig: Signature {
                params: vec![AbiParam::signed(NarrowInt::I32); 7],
                ret: Some(AbiParam::signed(NarrowInt::I32)),
            },
        });
        let ext7_id = decls.push(FuncDecl {
            name: "ext7".into(),
            sig: Signature { params: vec![AbiParam::signed(NarrowInt::I32); 7], ret: None },
        });
        let ext9_id = decls.push(FuncDecl {
            name: "ext9".into(),
            sig: Signature { params: vec![AbiParam::signed(NarrowInt::I32); 9], ret: None },
        });
        let caller_id = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None },
        });
        let callee = Function {
            id: seven_id,
            slots: vec![Type::I32; 7],
            blocks: vec![Block {
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Const(0))),
            }],
            span: span(),
        };
        let calls = vec![
            Inst {
                kind: InstKind::Call { dst: None, callee: ext7_id, args: vec![Value::Const(1); 7] },
                span: span(),
            },
            Inst {
                kind: InstKind::Call { dst: None, callee: ext9_id, args: vec![Value::Const(2); 9] },
                span: span(),
            },
        ];
        let caller = Function {
            id: caller_id,
            slots: vec![],
            blocks: vec![Block { id: BlockId(0), insts: calls, term: Terminator::Ret(None) }],
            span: span(),
        };
        let prog =
            select_program(&Program { decls, funcs: vec![callee, caller], data: vec![] }).unwrap();
        assert!(prog.funcs[0].insts.iter().any(|i| matches!(
            i,
            MInst::Load { dst: Reg::Rax, addr: Mem::Incoming(off), mode: LoadMode::Qword }
                if off.disp() == 16
        )));
        // Max outgoing area is 24 B (9-arg call), rounded up to 32 B for 16 B alignment.
        assert_eq!(prog.funcs[1].frame_size, 32);
        let outgoing_disps: Vec<i32> = prog.funcs[1]
            .insts
            .iter()
            .filter_map(|i| match i {
                MInst::Store { addr: Mem::Outgoing(off), width: ScalarWidth::B8, .. } => {
                    Some(off.disp())
                }
                _ => None,
            })
            .collect();
        assert_eq!(outgoing_disps, vec![0, 0, 8, 16]);
    }

    #[test]
    fn odd_stack_arg_call_in_empty_frame_keeps_sixteen_byte_alignment() {
        let mut decls = IdTable::new();
        let ext7_id = decls.push(FuncDecl {
            name: "ext7".into(),
            sig: Signature { params: vec![AbiParam::signed(NarrowInt::I32); 7], ret: None },
        });
        let caller_id = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None },
        });
        let call = Inst {
            kind: InstKind::Call { dst: None, callee: ext7_id, args: vec![Value::Const(7); 7] },
            span: span(),
        };
        let func = Function {
            id: caller_id,
            slots: vec![],
            blocks: vec![Block { id: BlockId(0), insts: vec![call], term: Terminator::Ret(None) }],
            span: span(),
        };
        let prog = select_program(&Program { decls, funcs: vec![func], data: vec![] }).unwrap();
        assert_eq!(prog.funcs[0].frame_size, 16);
    }

    #[test]
    fn external_narrow_stack_arg_normalizes_in_caller_not_callee_prologue() {
        let mut decls = IdTable::new();
        let mut params = vec![AbiParam::i64(); 6];
        params.push(AbiParam::signed(NarrowInt::I8));
        let narrow_id = decls.push(FuncDecl {
            name: "narrow_stack".into(),
            sig: Signature { params, ret: None },
        });
        let caller_id = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None },
        });
        let mut slots = vec![Type::I64; 6];
        slots.push(Type::I8);
        let callee = Function {
            id: narrow_id,
            slots,
            blocks: vec![Block { id: BlockId(0), insts: vec![], term: Terminator::Ret(None) }],
            span: span(),
        };
        let caller = Function {
            id: caller_id,
            slots: vec![],
            blocks: vec![Block {
                id: BlockId(0),
                insts: vec![Inst {
                    kind: InstKind::Call {
                        dst: None,
                        callee: narrow_id,
                        args: vec![Value::Const(-5); 7],
                    },
                    span: span(),
                }],
                term: Terminator::Ret(None),
            }],
            span: span(),
        };
        let prog =
            select_program(&Program { decls, funcs: vec![callee, caller], data: vec![] }).unwrap();
        let count_sext8 = |insts: &[MInst]| {
            insts
                .iter()
                .filter(|i| {
                    matches!(
                        i,
                        MInst::Extend {
                            dst: Reg::Rax,
                            src: Reg::Rax,
                            width: NarrowWidth::B1,
                            ext: Extend::Sign,
                        }
                    )
                })
                .count()
        };
        // Callee stores one byte into its sized local slot without dead extension.
        assert_eq!(count_sext8(&prog.funcs[0].insts), 0);
        // Caller sign-extends the narrow stack argument before writing the eightbyte slot.
        assert_eq!(count_sext8(&prog.funcs[1].insts), 1);
    }

    #[test]
    fn narrow_call_return_normalizes_in_caller_not_callee_ret() {
        let mut decls = IdTable::new();
        let narrow_id = decls.push(FuncDecl {
            name: "narrow".into(),
            sig: Signature { params: vec![], ret: Some(AbiParam::signed(NarrowInt::I8)) },
        });
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature { params: vec![], ret: Some(AbiParam::signed(NarrowInt::I8)) },
        });
        let call = Inst {
            kind: InstKind::Call { dst: Some(0), callee: narrow_id, args: vec![] },
            span: span(),
        };
        let func = Function {
            id: f_id,
            slots: vec![],
            blocks: vec![Block {
                id: BlockId(0),
                insts: vec![call],
                term: Terminator::Ret(Some(Value::Reg(0))),
            }],
            span: span(),
        };
        let prog = select_program(&Program { decls, funcs: vec![func], data: vec![] }).unwrap();
        let ext_count = prog.funcs[0]
            .insts
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    MInst::Extend {
                        dst: Reg::Rax,
                        src: Reg::Rax,
                        width: NarrowWidth::B1,
                        ext: Extend::Sign,
                    }
                )
            })
            .count();
        assert_eq!(ext_count, 1);
    }

    #[test]
    fn unused_unsupported_decl_is_not_classified_and_repeated_calls_share_plan() {
        let mut decls = IdTable::new();
        let _unused_fp = decls.push(FuncDecl {
            name: "unused_fp".into(),
            sig: Signature { params: vec![AbiParam::wide(Type::F64).unwrap()], ret: None },
        });
        let ext_a = decls.push(FuncDecl {
            name: "ext_a".into(),
            sig: Signature {
                params: vec![AbiParam::signed(NarrowInt::I8)],
                ret: Some(AbiParam::unsigned(NarrowInt::I16)),
            },
        });
        let ext_b = decls.push(FuncDecl {
            name: "ext_b".into(),
            sig: Signature {
                params: vec![
                    AbiParam::i64(),
                    AbiParam::i64(),
                    AbiParam::i64(),
                    AbiParam::i64(),
                    AbiParam::i64(),
                    AbiParam::i64(),
                    AbiParam::unsigned(NarrowInt::I8),
                ],
                ret: None,
            },
        });
        let caller = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None },
        });
        let func = Function {
            id: caller,
            slots: vec![],
            blocks: vec![Block {
                id: BlockId(0),
                insts: vec![
                    Inst {
                        kind: InstKind::Call {
                            dst: Some(0),
                            callee: ext_a,
                            args: vec![Value::Const(-1)],
                        },
                        span: span(),
                    },
                    Inst {
                        kind: InstKind::Call {
                            dst: None,
                            callee: ext_b,
                            args: vec![Value::Const(1); 7],
                        },
                        span: span(),
                    },
                    Inst {
                        kind: InstKind::Call {
                            dst: Some(1),
                            callee: ext_a,
                            args: vec![Value::Const(-2)],
                        },
                        span: span(),
                    },
                ],
                term: Terminator::Ret(None),
            }],
            span: span(),
        };
        let prog = select_program(&Program { decls, funcs: vec![func], data: vec![] }).unwrap();
        let insts = &prog.funcs[0].insts;
        let sext_rdi = insts
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    MInst::Extend {
                        dst: Reg::Rdi,
                        src: Reg::Rdi,
                        width: NarrowWidth::B1,
                        ext: Extend::Sign,
                    }
                )
            })
            .count();
        let zext_ret_u16 = insts
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    MInst::Extend {
                        dst: Reg::Rax,
                        src: Reg::Rax,
                        width: NarrowWidth::B2,
                        ext: Extend::Zero,
                    }
                )
            })
            .count();
        let zext_stack_u8 = insts
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    MInst::Extend {
                        dst: Reg::Rax,
                        src: Reg::Rax,
                        width: NarrowWidth::B1,
                        ext: Extend::Zero,
                    }
                )
            })
            .count();
        assert_eq!(sext_rdi, 2);
        assert_eq!(zext_ret_u16, 2);
        assert_eq!(zext_stack_u8, 1);
    }
}
