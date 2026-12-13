//! Frame layout and spill-everything instruction selection (BB IR → `MProgram`).
//!
//! Callee prologue parameter saves, caller argument marshalling, stack frame
//! alignment, and return value moves all consume the `CallConv` and its
//! validated `TransportPlan` instead of embedding calling-convention rules here.

use std::num::NonZeroI32;

use anyhow::anyhow;

use super::abi::{CallConv, RetLoc, ScalarPass, StackSlot, SysV64, TransportPlan};
use super::machine::{
    AluOp, Cc, Extend, FrameOffset, FrameSize, IncomingOffset, LabelId, LoadMode, MFunc, MInst,
    MProgram, Mem, NarrowWidth, OutgoingOffset, Reg, ScalarWidth, ShiftOp,
};
use crate::diagnostic::{Error, Span};
use crate::ir::{
    self, CastKind, FuncDecl, FuncId, IBinOp, IPred, IdMap, IdTable, InstKind, RegId, SlotId,
    Terminator, Value,
};

type Result<T> = std::result::Result<T, Error>;

// Single source of truth for SSA spill-slot width and scratch registers used
// by instruction selection.
const SPILL_WIDTH: ScalarWidth = ScalarWidth::B8;
const SCRATCH_REGS: [Reg; 3] = [Reg::Rax, Reg::Rcx, Reg::Rdx];

/// Single owner of stack-frame offsets for one function: fixed SSA spill slots
/// at `[rbp - SPILL_WIDTH*(v+1)]`, sized/aligned local objects below them,
/// incoming stack parameters above `rbp`, and a fixed outgoing call-argument
/// area at `[rsp + 0..outgoing]` sized to the maximum over the function's calls.
#[derive(Debug, Clone)]
pub struct FrameLayout {
    spills: u32,
    locals: Vec<FrameOffset>,
    incoming_base: u32,
    incoming: u32,
    outgoing: u32,
    alloc: Option<FrameSize>,
}

impl FrameLayout {
    pub fn compute<'a, C: CallConv>(
        func: &ir::Function,
        abi: &C,
        callee: &TransportPlan<C::Reg>,
        calls: impl IntoIterator<Item = &'a TransportPlan<C::Reg>>,
    ) -> Result<Self>
    where
        C::Reg: 'a,
    {
        let too_large = || diag(&func.span, "stack frame too large (over 2 GiB)");
        let mut spills_usize = 0usize;
        for dst in func
            .blocks
            .iter()
            .flat_map(|b| b.insts.iter())
            .filter_map(|i| i.dst())
        {
            let needed = (dst.0 as usize).checked_add(1).ok_or_else(too_large)?;
            spills_usize = spills_usize.max(needed);
        }
        let spills = u32::try_from(spills_usize).map_err(|_| too_large())?;

        // Frame and stack-argument accesses use disp32 relative to `rbp`/`rsp`;
        // accumulate with checked `usize` arithmetic so huge objects cannot wrap.
        let incoming_base = abi.incoming_arg_base();
        let incoming = callee.stack_arg_bytes();
        let max_incoming_disp = (incoming_base as usize)
            .checked_add(incoming as usize)
            .ok_or_else(too_large)?;
        if i32::try_from(max_incoming_disp).is_err() {
            return Err(too_large());
        }

        let mut frame_align = abi.stack_align().max(callee.stack_align()).bytes() as usize;
        let mut outgoing = 0u32;
        for call_plan in calls {
            frame_align = frame_align.max(call_plan.stack_align().bytes() as usize);
            outgoing = outgoing.max(call_plan.stack_arg_bytes());
        }

        let mut used = spills_usize
            .checked_mul(SPILL_WIDTH.bytes())
            .ok_or_else(too_large)?;
        let mut locals = Vec::with_capacity(func.slots.len());
        for &ty in &func.slots {
            let size = ty.size();
            let align = ty.align();
            if size == 0 || !align.is_power_of_two() {
                return Err(diag(
                    &func.span,
                    "internal: invalid local slot layout in IR",
                ));
            }
            if align > frame_align {
                return Err(diag(
                    &func.span,
                    "over-aligned local objects are not yet supported (TBD)",
                ));
            }
            used = used
                .checked_add(size)
                .and_then(|n| n.checked_next_multiple_of(align))
                .ok_or_else(too_large)?;
            let neg = -i32::try_from(used).map_err(|_| too_large())?;
            locals.push(FrameOffset::new(neg));
        }

        let total = used.checked_add(outgoing as usize).ok_or_else(too_large)?;
        let aligned = total
            .checked_next_multiple_of(frame_align)
            .ok_or_else(too_large)?;
        let size = i32::try_from(aligned).map_err(|_| too_large())?;
        let alloc = NonZeroI32::new(size).map(FrameSize::new);
        Ok(Self { spills, locals, incoming_base, incoming, outgoing, alloc })
    }

    pub fn spill(&self, reg: RegId) -> FrameOffset {
        assert!(reg.0 < self.spills, "spill register {reg} out of bounds");
        let slot_bytes = SPILL_WIDTH.bytes() as i32;
        FrameOffset::new(-slot_bytes * (reg.0 as i32 + 1))
    }

    pub fn try_local(&self, slot: SlotId) -> Option<FrameOffset> {
        self.locals.get(slot.0 as usize).copied()
    }

    pub fn incoming(&self, slot: StackSlot) -> IncomingOffset {
        assert!(
            slot.end() <= self.incoming,
            "incoming stack argument {slot:?} exceeds callee argument area ({} B)",
            self.incoming
        );
        IncomingOffset::new(self.incoming_base as i32 + slot.offset() as i32)
    }

    pub fn outgoing(&self, slot: StackSlot) -> OutgoingOffset {
        assert!(
            slot.end() <= self.outgoing,
            "outgoing stack argument {slot:?} exceeds reserved outgoing area ({} B)",
            self.outgoing
        );
        OutgoingOffset::new(slot.offset() as i32)
    }

    pub fn alloc_size(&self) -> Option<FrameSize> {
        self.alloc
    }
}

pub fn select_program(program: &ir::Program) -> Result<MProgram> {
    select_program_with(program, &SysV64)
}

pub fn select_program_with<C: CallConv<Reg = Reg>>(
    program: &ir::Program,
    abi: &C,
) -> Result<MProgram> {
    if !program.data.is_empty() {
        let span = program
            .funcs
            .first()
            .map(|f| f.span.clone())
            .unwrap_or(Span { start: 0, end: 0, src: 0 });
        return Err(diag(
            &span,
            "static/global data items are not yet supported in codegen (TBD)",
        ));
    }
    // Selection uses fixed scratch registers without callee-save spills;
    // require the calling convention to treat them as caller-saved.
    for r in SCRATCH_REGS {
        assert!(
            abi.caller_saved().contains(&r),
            "calling convention must treat scratch register {r:?} as caller-saved"
        );
    }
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
    let decl = decls.get(func.id).ok_or_else(|| {
        diag(
            &func.span,
            "internal: function references nonexistent declaration",
        )
    })?;
    let plan = abi
        .classify(&decl.sig)
        .map_err(|e| diag(&func.span, &e.to_string()))?;
    if func.slots.len() < plan.args().len() {
        return Err(diag(
            &func.span,
            "internal: function has fewer stack slots than ABI parameters",
        ));
    }
    let mut call_plans: IdMap<FuncId, TransportPlan<Reg>> = IdMap::new();
    for block in &func.blocks {
        for inst in &block.insts {
            if let InstKind::Call { callee, .. } = &inst.kind
                && !call_plans.contains(*callee)
            {
                let callee_decl = decls.get(*callee).ok_or_else(|| {
                    diag(
                        &inst.span,
                        "internal: call references nonexistent declaration",
                    )
                })?;
                let call_plan = abi
                    .classify(&callee_decl.sig)
                    .map_err(|e| diag(&inst.span, &e.to_string()))?;
                call_plans.insert(*callee, call_plan);
            }
        }
    }
    let frame = FrameLayout::compute(func, abi, &plan, call_plans.values())?;
    let sel = FuncSel { func, decls, frame, plan, call_plans };
    let insts = sel.select()?;
    Ok(MFunc { name: decl.name.clone(), insts })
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
        // cannot be clobbered. Each parameter is stored at its scalar width;
        // typed loads canonicalize narrow values without relying on high bits
        // of registers or stack slots.
        for (i, reg, pass) in self.plan.reg_args() {
            let offset = self.local_offset(SlotId(i as u32), &self.func.span)?;
            code.push(MInst::Store { addr: Mem::Frame(offset), src: reg, width: pass.width() });
        }
        for (i, slot, pass) in self.plan.stack_args() {
            let offset = self.local_offset(SlotId(i as u32), &self.func.span)?;
            code.push(MInst::Load {
                dst: Reg::Rax,
                addr: Mem::Incoming(self.frame.incoming(slot)),
                mode: LoadMode::from_width(slot.slot_width(), Extend::Zero),
            });
            code.push(MInst::Store {
                addr: Mem::Frame(offset),
                src: Reg::Rax,
                width: pass.width(),
            });
        }
        for block in &self.func.blocks {
            code.push(MInst::Label(LabelId::from(block.id)));
            for inst in &block.insts {
                self.inst(inst, &mut code)?;
            }
            self.term(&block.term, &mut code)?;
        }
        Ok(code)
    }

    fn local_offset(&self, slot: SlotId, span: &Span) -> Result<FrameOffset> {
        self.frame
            .try_local(slot)
            .ok_or_else(|| diag(span, &format!("internal: stack slot {slot} out of bounds")))
    }

    fn load_val(&self, v: &Value, reg: Reg, code: &mut Vec<MInst>) -> Result<()> {
        match *v {
            Value::Const(imm) => code.push(MInst::MovImm { dst: reg, imm }),
            Value::Reg(n) => code.push(MInst::Load {
                dst: reg,
                addr: Mem::Frame(self.frame.spill(n)),
                mode: LoadMode::from_width(SPILL_WIDTH, Extend::Zero),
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

    fn store_spill(&self, dst: RegId, src: Reg, code: &mut Vec<MInst>) {
        code.push(MInst::Store {
            addr: Mem::Frame(self.frame.spill(dst)),
            src,
            width: SPILL_WIDTH,
        });
    }

    fn inst(&self, inst: &ir::Inst, code: &mut Vec<MInst>) -> Result<()> {
        match &inst.kind {
            InstKind::IBin { dst, op, lhs, rhs, ty, .. } => {
                if ScalarWidth::from_int_ptr_type(*ty).is_none() {
                    return Err(diag(
                        &inst.span,
                        &format!("`{ty}` integer arithmetic is not supported in codegen"),
                    ));
                }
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
            InstKind::ICmp { dst, pred, lhs, rhs, ty } => {
                if ScalarWidth::from_int_ptr_type(*ty).is_none() {
                    return Err(diag(
                        &inst.span,
                        &format!("`{ty}` integer comparison is not supported in codegen"),
                    ));
                }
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
                let mode = LoadMode::from_int_ptr_type(*ty, *signed)
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar load type (TBD)"))?;
                let offset = self.local_offset(*slot, &inst.span)?;
                code.push(MInst::Load { dst: Reg::Rax, addr: Mem::Frame(offset), mode });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::Store { slot, val, ty } => {
                let width = ScalarWidth::from_int_ptr_type(*ty)
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar store type (TBD)"))?;
                let offset = self.local_offset(*slot, &inst.span)?;
                self.load_val(val, Reg::Rax, code)?;
                code.push(MInst::Store { addr: Mem::Frame(offset), src: Reg::Rax, width });
                Ok(())
            }
            InstKind::SlotAddr { dst, slot } => {
                let offset = self.local_offset(*slot, &inst.span)?;
                code.push(MInst::LeaFrame { dst: Reg::Rax, offset });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::LoadPtr { dst, addr, ty, signed } => {
                let mode = LoadMode::from_int_ptr_type(*ty, *signed)
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar load type (TBD)"))?;
                self.load_val(addr, Reg::Rcx, code)?;
                code.push(MInst::Load { dst: Reg::Rax, addr: Mem::Indirect(Reg::Rcx), mode });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::StorePtr { addr, val, ty } => {
                let width = ScalarWidth::from_int_ptr_type(*ty)
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar store type (TBD)"))?;
                self.load_val(val, Reg::Rax, code)?;
                self.load_val(addr, Reg::Rcx, code)?;
                code.push(MInst::Store { addr: Mem::Indirect(Reg::Rcx), src: Reg::Rax, width });
                Ok(())
            }
            InstKind::Call { dst, callee, args } => {
                let call_plan = &self.call_plans[*callee];
                let callee_name = &self.decls[*callee].name;
                if args.len() != call_plan.args().len() {
                    return Err(diag(
                        &inst.span,
                        "internal: call argument count does not match ABI plan",
                    ));
                }
                // Marshall stack arguments via `rax` before populating argument
                // registers so scratch use cannot clobber any register argument.
                // `TransportPlan` guarantees all stack slots are disjoint and
                // all argument registers are distinct.
                for (i, slot, pass) in call_plan.stack_args() {
                    self.load_val(&args[i], Reg::Rax, code)?;
                    emit_pass_norm(Reg::Rax, pass, code);
                    code.push(MInst::Store {
                        addr: Mem::Outgoing(self.frame.outgoing(slot)),
                        src: Reg::Rax,
                        width: slot.slot_width(),
                    });
                }
                for (i, reg, pass) in call_plan.reg_args() {
                    self.load_val(&args[i], reg, code)?;
                    emit_pass_norm(reg, pass, code);
                }
                code.push(MInst::Call { callee: callee_name.clone() });
                match (*dst, call_plan.ret()) {
                    (Some(dst), RetLoc::Reg { reg, pass }) => {
                        emit_pass_norm(reg, pass, code);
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
                match (v, self.plan.ret()) {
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
            Terminator::Br(bb) => code.push(MInst::Jmp(LabelId::from(*bb))),
            Terminator::CondBr { cond, then_bb, else_bb } => {
                self.load_val(cond, Reg::Rax, code)?;
                code.push(MInst::Test { a: Reg::Rax, b: Reg::Rax });
                code.push(MInst::JmpCc { cc: Cc::Ne, target: LabelId::from(*then_bb) });
                code.push(MInst::Jmp(LabelId::from(*else_bb)));
            }
        }
        Ok(())
    }
}

fn emit_pass_norm(reg: Reg, pass: ScalarPass, code: &mut Vec<MInst>) {
    if let Some((width, ext)) = pass.caller_extend() {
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
    use crate::backend::abi::{AbiError, ArgLoc, StackAlign};
    use crate::ir::{
        AbiParam, Block, BlockId, DataItem, Function, Inst, NarrowInt, Program, Signature, Type,
        UbFlags,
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
        assert_eq!(prog.funcs[1].frame_size().map(FrameSize::bytes), Some(32));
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
        assert_eq!(prog.funcs[0].frame_size().map(FrameSize::bytes), Some(16));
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
            kind: InstKind::Call { dst: Some(RegId(0)), callee: narrow_id, args: vec![] },
            span: span(),
        };
        let func = Function {
            id: f_id,
            slots: vec![],
            blocks: vec![Block {
                id: BlockId(0),
                insts: vec![call],
                term: Terminator::Ret(Some(Value::Reg(RegId(0)))),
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
                            dst: Some(RegId(0)),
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
                            dst: Some(RegId(1)),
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

    #[test]
    fn diagnoses_overflowing_frame_and_unsupported_float_insts_without_panicking() {
        let mut decls = IdTable::new();
        let f_id =
            decls.push(FuncDecl { name: "f".into(), sig: Signature { params: vec![], ret: None } });

        // Spill register u32::MAX must diagnose frame overflow, never panic on `d + 1`.
        let huge_reg = Function {
            id: f_id,
            slots: vec![],
            blocks: vec![Block {
                id: BlockId(0),
                insts: vec![Inst {
                    kind: InstKind::IBin {
                        dst: RegId(u32::MAX),
                        op: IBinOp::Add,
                        lhs: Value::Const(1),
                        rhs: Value::Const(2),
                        ty: Type::I32,
                        flags: UbFlags::default(),
                    },
                    span: span(),
                }],
                term: Terminator::Ret(None),
            }],
            span: span(),
        };
        assert!(
            select_program(&Program { decls: decls.clone(), funcs: vec![huge_reg], data: vec![] })
                .is_err()
        );

        // Aggregate size overflowing usize must diagnose, never panic in `used + size`.
        let huge_agg = Function {
            id: f_id,
            slots: vec![Type::I64, Type::Agg { size: usize::MAX, align: 16 }],
            blocks: vec![Block { id: BlockId(0), insts: vec![], term: Terminator::Ret(None) }],
            span: span(),
        };
        assert!(
            select_program(&Program { decls: decls.clone(), funcs: vec![huge_agg], data: vec![] })
                .is_err()
        );

        // Float types on Load/Store/IBin/ICmp must be diagnosed rather than treated as int widths.
        for bad_inst in [
            InstKind::Load { dst: RegId(0), slot: SlotId(0), ty: Type::F64, signed: false },
            InstKind::Store { slot: SlotId(0), val: Value::Const(0), ty: Type::F32 },
            InstKind::IBin {
                dst: RegId(0),
                op: IBinOp::Add,
                lhs: Value::Const(1),
                rhs: Value::Const(2),
                ty: Type::F64,
                flags: UbFlags::default(),
            },
            InstKind::ICmp {
                dst: RegId(0),
                pred: IPred::Eq,
                lhs: Value::Const(1),
                rhs: Value::Const(2),
                ty: Type::F32,
            },
        ] {
            let f = Function {
                id: f_id,
                slots: vec![Type::F64],
                blocks: vec![Block {
                    id: BlockId(0),
                    insts: vec![Inst { kind: bad_inst, span: span() }],
                    term: Terminator::Ret(None),
                }],
                span: span(),
            };
            assert!(
                select_program(&Program { decls: decls.clone(), funcs: vec![f], data: vec![] })
                    .is_err()
            );
        }

        // Non-empty `Program.data` must be diagnosed rather than silently dropped.
        let with_data = Program {
            decls: decls.clone(),
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block { id: BlockId(0), insts: vec![], term: Terminator::Ret(None) }],
                span: span(),
            }],
            data: vec![DataItem {
                name: "g".into(),
                bytes: vec![1, 2, 3, 4],
                align: 4,
                readonly: false,
            }],
        };
        assert!(select_program(&with_data).is_err());

        // Out-of-bounds slot and mismatched call arity diagnose cleanly instead of panicking.
        let bad_slot = Program {
            decls: decls.clone(),
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    id: BlockId(0),
                    insts: vec![Inst {
                        kind: InstKind::SlotAddr { dst: RegId(0), slot: SlotId(5) },
                        span: span(),
                    }],
                    term: Terminator::Ret(None),
                }],
                span: span(),
            }],
            data: vec![],
        };
        assert!(select_program(&bad_slot).is_err());

        let bad_arity = Program {
            decls,
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    id: BlockId(0),
                    insts: vec![Inst {
                        kind: InstKind::Call {
                            dst: None,
                            callee: f_id,
                            args: vec![Value::Const(1)],
                        },
                        span: span(),
                    }],
                    term: Terminator::Ret(None),
                }],
                span: span(),
            }],
            data: vec![],
        };
        assert!(select_program(&bad_arity).is_err());
    }

    #[test]
    fn second_calling_convention_win64_selects_without_editing_selector() {
        // Minimal Win64-like integer calling convention: 4 reg args [rcx, rdx, r8, r9],
        // 32-byte caller shadow/home space at [rsp+0..32], 5th+ args on stack starting
        // at offset 32 (callee [rbp+48]), rsi/rdi callee-saved.
        struct Win64Mock;
        impl CallConv for Win64Mock {
            type Reg = Reg;

            fn stack_align(&self) -> StackAlign {
                StackAlign::new(16)
            }

            fn incoming_arg_base(&self) -> u32 {
                16
            }

            fn caller_saved(&self) -> &'static [Reg] {
                &[Reg::Rax, Reg::Rcx, Reg::Rdx, Reg::R8, Reg::R9]
            }

            fn callee_saved(&self) -> &'static [Reg] {
                &[Reg::Rsi, Reg::Rdi]
            }

            fn classify(
                &self,
                sig: &Signature,
            ) -> std::result::Result<TransportPlan<Reg>, AbiError> {
                const ARG_REGS: [Reg; 4] = [Reg::Rcx, Reg::Rdx, Reg::R8, Reg::R9];
                const SHADOW_SPACE: u32 = 32;
                let mut args = Vec::with_capacity(sig.params.len());
                let mut stack_bytes = SHADOW_SPACE;
                for (i, &p) in sig.params.iter().enumerate() {
                    let width = ScalarWidth::from_int_ptr_type(p.ty())
                        .ok_or(AbiError::UnsupportedParamType(p.ty()))?;
                    let pass = match width {
                        ScalarWidth::B1 => {
                            ScalarPass::Narrow { width: NarrowWidth::B1, caller_ext: None }
                        }
                        ScalarWidth::B2 => {
                            ScalarPass::Narrow { width: NarrowWidth::B2, caller_ext: None }
                        }
                        ScalarWidth::B4 => {
                            ScalarPass::Narrow { width: NarrowWidth::B4, caller_ext: None }
                        }
                        ScalarWidth::B8 => ScalarPass::Wide,
                    };
                    if let Some(&reg) = ARG_REGS.get(i) {
                        args.push(ArgLoc::Reg { reg, pass });
                    } else {
                        let slot = StackSlot::try_new(stack_bytes, ScalarWidth::B8)
                            .ok_or(AbiError::StackArgsTooLarge)?;
                        stack_bytes = slot.end();
                        args.push(ArgLoc::Stack { slot, pass });
                    }
                }
                let ret = match sig.ret {
                    None => RetLoc::Void,
                    Some(r) => {
                        let width = ScalarWidth::from_int_ptr_type(r.ty())
                            .ok_or(AbiError::UnsupportedReturnType(r.ty()))?;
                        let pass = match width {
                            ScalarWidth::B8 => ScalarPass::Wide,
                            ScalarWidth::B4 => {
                                ScalarPass::Narrow { width: NarrowWidth::B4, caller_ext: None }
                            }
                            ScalarWidth::B2 => {
                                ScalarPass::Narrow { width: NarrowWidth::B2, caller_ext: None }
                            }
                            ScalarWidth::B1 => {
                                ScalarPass::Narrow { width: NarrowWidth::B1, caller_ext: None }
                            }
                        };
                        RetLoc::Reg { reg: Reg::Rax, pass }
                    }
                };
                Ok(TransportPlan::try_new(args, ret, self.stack_align(), stack_bytes).unwrap())
            }
        }

        let mut decls = IdTable::new();
        let five_id = decls.push(FuncDecl {
            name: "win_five".into(),
            sig: Signature { params: vec![AbiParam::i64(); 5], ret: Some(AbiParam::i64()) },
        });
        let caller_id = decls.push(FuncDecl {
            name: "win_caller".into(),
            sig: Signature { params: vec![], ret: Some(AbiParam::i64()) },
        });
        let callee = Function {
            id: five_id,
            slots: vec![Type::I64; 5],
            blocks: vec![Block {
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Const(0))),
            }],
            span: span(),
        };
        let caller = Function {
            id: caller_id,
            slots: vec![],
            blocks: vec![Block {
                id: BlockId(0),
                insts: vec![Inst {
                    kind: InstKind::Call {
                        dst: Some(RegId(0)),
                        callee: five_id,
                        args: vec![Value::Const(9); 5],
                    },
                    span: span(),
                }],
                term: Terminator::Ret(Some(Value::Reg(RegId(0)))),
            }],
            span: span(),
        };
        let prog = select_program_with(
            &Program { decls, funcs: vec![callee, caller], data: vec![] },
            &Win64Mock,
        )
        .unwrap();

        // Callee reads 5th arg from [rbp + 16 + 32] = [rbp + 48] and never touches rsi/rdi.
        assert!(prog.funcs[0].insts.iter().any(|i| matches!(
            i,
            MInst::Load { dst: Reg::Rax, addr: Mem::Incoming(off), mode: LoadMode::Qword }
                if off.disp() == 48
        )));
        // Caller writes 5th arg at [rsp + 32] above 32B shadow space; frame = align16(8 spill + 40 outgoing) = 48.
        assert_eq!(prog.funcs[1].frame_size().map(FrameSize::bytes), Some(48));
        assert!(prog.funcs[1].insts.iter().any(|i| matches!(
            i,
            MInst::Store { addr: Mem::Outgoing(off), width: ScalarWidth::B8, .. }
                if off.disp() == 32
        )));
        // Neither function clobbers Win64 callee-saved registers rsi/rdi.
        for f in &prog.funcs {
            for inst in &f.insts {
                let uses_rsi_or_rdi = matches!(
                    inst,
                    MInst::MovImm { dst: Reg::Rsi | Reg::Rdi, .. }
                        | MInst::Load { dst: Reg::Rsi | Reg::Rdi, .. }
                        | MInst::Store { src: Reg::Rsi | Reg::Rdi, .. }
                );
                assert!(
                    !uses_rsi_or_rdi,
                    "unexpected rsi/rdi use in Win64 func {}",
                    f.name
                );
            }
        }
    }
}
