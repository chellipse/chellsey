//! Frame layout and spill-everything instruction selection (BB IR → `MProgram`).
//!
//! Callee prologue parameter saves, caller argument marshalling, and return
//! value moves all consume the `CallConv` transport plan instead of embedding
//! calling-convention register order or stack alignment rules here.

use std::collections::HashMap;
use std::num::NonZeroI32;

use anyhow::anyhow;

use super::abi::{AbiNorm, AbiParam, ArgLoc, CallConv, RetLoc, Signature, SysV64, TransportPlan};
use super::machine::{
    AluOp, Cc, Extend, FrameOffset, FrameSize, LabelId, LoadMode, MFunc, MInst, MProgram, Mem,
    NarrowWidth, Reg, ScalarWidth, ShiftOp,
};
use crate::diagnostic::{Error, Span};
use crate::ir::{self, CastKind, IBinOp, IPred, InstKind, SlotId, Terminator, Type, Value};

type Result<T> = std::result::Result<T, Error>;

/// Single owner of stack-frame offsets for one function: fixed 8-byte SSA
/// spill slots at `[rbp - 8*(v+1)]` followed by sized, aligned local objects.
#[derive(Debug, Clone)]
pub struct FrameLayout {
    spills: u32,
    locals: Vec<FrameOffset>,
    size: i32,
}

impl FrameLayout {
    pub fn compute(func: &ir::Function, stack_align: usize) -> Result<Self> {
        let spills = func
            .blocks
            .iter()
            .flat_map(|b| b.insts.iter())
            .filter_map(|i| i.dst())
            .map(|d| d + 1)
            .max()
            .unwrap_or(0);
        // Frame accesses use disp32 below `rbp`; accumulate in `usize` so a
        // huge local object cannot wrap past the `i32` limit.
        let too_large = || diag(&func.span, "stack frame too large (over 2 GiB)");
        let mut used = spills as usize * 8;
        let mut locals = Vec::with_capacity(func.slots.len());
        for ty in &func.slots {
            used = (used + ty.size()).next_multiple_of(ty.align());
            let neg = -i32::try_from(used).map_err(|_| too_large())?;
            locals.push(FrameOffset::new(neg));
        }
        let size = i32::try_from(used.next_multiple_of(stack_align)).map_err(|_| too_large())?;
        Ok(Self { spills, locals, size })
    }

    pub fn spill(&self, reg: u32) -> FrameOffset {
        debug_assert!(reg < self.spills, "spill register %{reg} out of bounds");
        FrameOffset::new(-8 * (reg as i32 + 1))
    }

    pub fn local(&self, slot: SlotId) -> FrameOffset {
        self.locals[slot.0 as usize]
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
    let callee_params: HashMap<&str, &[Type]> = program
        .funcs
        .iter()
        .map(|f| (f.name.as_str(), f.params.as_slice()))
        .collect();
    let funcs = program
        .funcs
        .iter()
        .map(|f| select_function(f, &callee_params, abi))
        .collect::<Result<Vec<_>>>()?;
    Ok(MProgram { funcs })
}

fn select_function<C: CallConv<Reg = Reg>>(
    func: &ir::Function,
    callee_params: &HashMap<&str, &[Type]>,
    abi: &C,
) -> Result<MFunc> {
    let sig = Signature::from_ir_func(func);
    let plan = abi
        .classify(&sig)
        .map_err(|e| diag(&func.span, &e.to_string()))?;
    let frame = FrameLayout::compute(func, plan.stack_align)?;
    let sel = FuncSel { func, frame, plan, callee_params, abi };
    let insts = sel.select()?;
    Ok(MFunc { name: func.name.clone(), frame_size: sel.frame.size(), insts })
}

struct FuncSel<'a, C: CallConv<Reg = Reg>> {
    func: &'a ir::Function,
    frame: FrameLayout,
    plan: TransportPlan<Reg>,
    callee_params: &'a HashMap<&'a str, &'a [Type]>,
    abi: &'a C,
}

impl<'a, C: CallConv<Reg = Reg>> FuncSel<'a, C> {
    fn select(&self) -> Result<Vec<MInst>> {
        let mut code = vec![MInst::PushRbp, MInst::MovRbpRsp];
        if let Some(size) = self.frame.alloc_size() {
            code.push(MInst::SubRsp(size));
        }
        // Save each incoming parameter object using its ABI-classified
        // transport location and object width; typed loads canonicalize narrow
        // values without relying on high register bits (psABI §3.2.3).
        for (i, loc) in self.plan.args.iter().enumerate() {
            match *loc {
                ArgLoc::Reg { reg, width, norm } => {
                    emit_norm(reg, norm, &mut code);
                    code.push(MInst::Store {
                        addr: Mem::Frame(self.frame.local(SlotId(i as u32))),
                        src: reg,
                        width,
                    });
                }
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

    fn call_signature(&self, callee: &str, args: &[Value], ret_ty: Type) -> Signature {
        // Prefer the defined callee's parameter types when present in the TU;
        // external calls currently lack per-argument types in BB IR and fall
        // back to scalar 64-bit slots until `InstKind::Call` carries arg types.
        let params = match self.callee_params.get(callee) {
            Some(tys) if tys.len() == args.len() => {
                tys.iter().copied().map(AbiParam::plain).collect()
            }
            _ => vec![AbiParam::plain(Type::I64); args.len()],
        };
        Signature { params, ret: AbiParam::plain(ret_ty) }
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
            InstKind::Call { dst, callee, args, ty } => {
                let call_sig = self.call_signature(callee, args, *ty);
                let call_plan = self
                    .abi
                    .classify(&call_sig)
                    .map_err(|e| diag(&inst.span, &e.to_string()))?;
                for (arg, loc) in args.iter().zip(&call_plan.args) {
                    match *loc {
                        ArgLoc::Reg { reg, norm, .. } => {
                            self.load_val(arg, reg, code)?;
                            emit_norm(reg, norm, code);
                        }
                    }
                }
                code.push(MInst::Call { callee: callee.clone() });
                match (*dst, call_plan.ret) {
                    (Some(dst), RetLoc::Reg { reg, norm, .. }) => {
                        emit_norm(reg, norm, code);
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
                    (Some(v), RetLoc::Reg { reg, norm, .. }) => {
                        self.load_val(v, reg, code)?;
                        emit_norm(reg, norm, code);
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
    use crate::backend::abi::AbiError;
    use crate::ir::{Block, BlockId, Function, Inst, Program};

    fn span() -> Span {
        Span { start: 0, end: 0, src: 0 }
    }

    #[test]
    fn diagnoses_seven_param_function_at_abi_boundary() {
        let params = vec![Type::I32; 7];
        let func = Function {
            name: "seven".into(),
            params: params.clone(),
            ret_ty: Type::I32,
            slots: params,
            blocks: vec![Block {
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Const(0))),
            }],
            span: span(),
        };
        let err = select_program(&Program { funcs: vec![func], data: vec![] }).unwrap_err();
        assert!(
            err.inner
                .to_string()
                .contains("more than 6 parameters are not yet supported")
        );
    }

    #[test]
    fn diagnoses_seven_arg_call_at_abi_boundary() {
        let call = Inst {
            kind: InstKind::Call {
                dst: Some(0),
                callee: "ext".into(),
                args: vec![Value::Const(1); 7],
                ty: Type::I32,
            },
            span: span(),
        };
        let func = Function {
            name: "caller".into(),
            params: vec![],
            ret_ty: Type::I32,
            slots: vec![],
            blocks: vec![Block {
                id: BlockId(0),
                insts: vec![call],
                term: Terminator::Ret(Some(Value::Reg(0))),
            }],
            span: span(),
        };
        let err = select_program(&Program { funcs: vec![func], data: vec![] }).unwrap_err();
        assert!(
            err.inner
                .to_string()
                .contains("more than 6 parameters are not yet supported")
        );
    }

    #[test]
    fn call_and_return_lowering_consume_plan_normalization() {
        struct NormalizingAbi;
        impl CallConv for NormalizingAbi {
            type Reg = Reg;
            fn classify(
                &self,
                sig: &Signature,
            ) -> std::result::Result<TransportPlan<Reg>, AbiError> {
                let mut plan = SysV64.classify(sig)?;
                if let RetLoc::Reg { reg, width, .. } = plan.ret {
                    if sig.ret.ty == Type::I8 {
                        plan.ret = RetLoc::Reg {
                            reg,
                            width,
                            norm: AbiNorm::Extend { width: NarrowWidth::B1, ext: Extend::Sign },
                        };
                    }
                }
                Ok(plan)
            }
        }

        let call = Inst {
            kind: InstKind::Call {
                dst: Some(0),
                callee: "narrow".into(),
                args: vec![],
                ty: Type::I8,
            },
            span: span(),
        };
        let func = Function {
            name: "f".into(),
            params: vec![],
            ret_ty: Type::I8,
            slots: vec![],
            blocks: vec![Block {
                id: BlockId(0),
                insts: vec![call],
                term: Terminator::Ret(Some(Value::Reg(0))),
            }],
            span: span(),
        };
        let prog = select_program_with(
            &Program { funcs: vec![func], data: vec![] },
            &NormalizingAbi,
        )
        .unwrap();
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
        assert_eq!(ext_count, 2);
    }
}
