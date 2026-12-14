//! Frame layout and spill-everything instruction selection (BB IR → `MProgram`).
//!
//! Callee prologue parameter saves, caller argument marshalling, stack frame
//! alignment, and return value moves all consume the `CallConv` and its
//! validated `TransportPlan` instead of embedding calling-convention rules here.

use std::num::NonZeroI32;

use std::collections::HashMap;

use anyhow::anyhow;

use std::cell::Cell;

use super::abi::{
    ArgLoc, CallConv, Eightbyte, RetLoc, ScalarPass, StackSlot, SysV64, TransportPlan,
};
use super::machine::{
    AluOp, Cc, DataRelocRecord, DataSection, EncodedData, Extend, FAluOp, FloatWidth, FrameOffset,
    FrameSize, IncomingOffset, LabelId, LoadMode, MFunc, MInst, MProgram, Mem, NarrowWidth,
    OutgoingOffset, Reg, ScalarWidth, ShiftOp, Xmm,
};
use crate::diagnostic::{Error, Span};
use crate::ir::{
    self, Callee, CastKind, FBinOp, FPred, FuncDecl, FuncId, GlobalDecl, GlobalId, GlobalInit,
    IBinOp, IPred, IdMap, IdTable, InstKind, RegId, Signature, SlotId, Terminator, Type, Value,
};

type Result<T> = std::result::Result<T, Error>;

// Single source of truth for SSA spill-slot width and scratch registers used
// by instruction selection.
const SPILL_WIDTH: ScalarWidth = ScalarWidth::B8;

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
    // where register aggregates pass through on their way between memory
    // and registers, one eightbyte per argument register
    stage: Option<FrameOffset>,
    // where the incoming hidden return-storage pointer is kept
    sret_save: Option<FrameOffset>,
    // the result storage of each call returning an aggregate, by its `dst`
    ret_bufs: HashMap<RegId, FrameOffset>,
}

// Bytes of `FrameLayout::stage`: one eightbyte per integer and SSE
// argument register (6 + 8).
const STAGE_BYTES: usize = 8 * 14;

impl FrameLayout {
    pub fn compute<'a, C: CallConv>(
        func: &ir::Function,
        _abi: &C,
        callee: &TransportPlan<C::Reg>,
        calls: impl IntoIterator<Item = &'a TransportPlan<C::Reg>>,
        agg_calls: &[(RegId, usize)],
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
        let incoming_base = SysV64::INCOMING_ARG_BASE;
        let incoming = callee.stack_arg_bytes();
        let max_incoming_disp = (incoming_base as usize)
            .checked_add(incoming as usize)
            .ok_or_else(too_large)?;
        if i32::try_from(max_incoming_disp).is_err() {
            return Err(too_large());
        }

        let frame_align = SysV64::STACK_ALIGN;
        let mut outgoing = 0u32;
        let mut needs_stage = matches!(callee.ret(), RetLoc::AggReg { .. });
        for call_plan in calls {
            outgoing = outgoing.max(call_plan.stack_arg_bytes());
            needs_stage |= call_plan
                .args()
                .iter()
                .any(|a| matches!(a, ArgLoc::AggReg { .. }));
        }

        let mut used = spills_usize
            .checked_mul(SPILL_WIDTH.bytes())
            .ok_or_else(too_large)?;
        let mut locals = Vec::with_capacity(func.slots.len());
        let mut reserve = |size: usize, align: usize| -> Result<FrameOffset> {
            used = used
                .checked_add(size)
                .and_then(|n| n.checked_next_multiple_of(align))
                .ok_or_else(too_large)?;
            let neg = -i32::try_from(used).map_err(|_| too_large())?;
            Ok(FrameOffset::new(neg))
        };
        for &ty in &func.slots {
            // aggregates are padded to whole eightbytes so a register
            // parameter can be stored into one eightbyte at a time
            let size = if ty.is_agg() {
                ty.size()
                    .checked_next_multiple_of(8)
                    .ok_or_else(too_large)?
            } else {
                ty.size()
            };
            let align = ty.align();
            debug_assert!(size > 0 && align.is_power_of_two());
            if align > frame_align {
                return Err(diag(
                    &func.span,
                    "over-aligned local objects are not yet supported (TBD)",
                ));
            }
            locals.push(reserve(size, align)?);
        }
        let stage = needs_stage.then(|| reserve(STAGE_BYTES, 8)).transpose()?;
        let sret_save = matches!(callee.ret(), RetLoc::AggMemory { .. })
            .then(|| reserve(8, 8))
            .transpose()?;
        let mut ret_bufs = HashMap::new();
        for &(dst, size) in agg_calls {
            ret_bufs.insert(dst, reserve(size.next_multiple_of(8), 8)?);
        }

        let total = used.checked_add(outgoing as usize).ok_or_else(too_large)?;
        let aligned = total
            .checked_next_multiple_of(frame_align)
            .ok_or_else(too_large)?;
        let size = i32::try_from(aligned).map_err(|_| too_large())?;
        let alloc = NonZeroI32::new(size).map(FrameSize::new);
        Ok(Self {
            spills,
            locals,
            incoming_base,
            incoming,
            outgoing,
            alloc,
            stage,
            sret_save,
            ret_bufs,
        })
    }

    /// The `k`th eightbyte of the aggregate staging area.
    fn stage(&self, k: usize) -> FrameOffset {
        let base = self
            .stage
            .expect("a frame passing aggregates in registers has a stage");
        FrameOffset::new(base.disp() + 8 * k as i32)
    }

    pub fn spill(&self, reg: RegId) -> FrameOffset {
        debug_assert!(reg.0 < self.spills, "spill register {reg} out of bounds");
        let slot_bytes = SPILL_WIDTH.bytes() as i32;
        FrameOffset::new(-slot_bytes * (reg.0 as i32 + 1))
    }

    pub fn try_local(&self, slot: SlotId) -> Option<FrameOffset> {
        self.locals.get(slot.0 as usize).copied()
    }

    pub fn incoming(&self, slot: StackSlot) -> IncomingOffset {
        debug_assert!(
            slot.end() <= self.incoming,
            "incoming stack argument {slot:?} exceeds callee argument area ({} B)",
            self.incoming
        );
        IncomingOffset::new(self.incoming_base as i32 + slot.offset() as i32)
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
    let data = select_data(&program.decls, &program.globals);
    let funcs = program
        .funcs
        .iter()
        .map(|f| select_function(f, &program.decls, &program.globals, abi))
        .collect::<Result<Vec<_>>>()?;
    Ok(MProgram { funcs, data })
}

fn select_data(
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
) -> Vec<EncodedData> {
    let mut out = Vec::new();
    for (_, g) in globals.iter() {
        let Some(init) = &g.init else {
            continue;
        };
        let (section, bytes, relocs) = match init {
            GlobalInit::Zero if g.readonly => (DataSection::Rodata, vec![0u8; g.size], Vec::new()),
            GlobalInit::Zero => (DataSection::Bss, Vec::new(), Vec::new()),
            GlobalInit::Bytes { bytes, relocs } => {
                let relocs: Vec<DataRelocRecord> = relocs
                    .iter()
                    .map(|r| DataRelocRecord {
                        offset: r.offset,
                        symbol: r
                            .target
                            .symbol(decls, globals)
                            .expect("verified relocation target")
                            .to_owned(),
                        addend: r.addend,
                    })
                    .collect();
                // PIE links reject dynamic relocations in non-writable `.rodata`.
                let section = if g.readonly && relocs.is_empty() {
                    DataSection::Rodata
                } else {
                    DataSection::Data
                };
                (section, bytes.clone(), relocs)
            }
        };
        out.push(EncodedData {
            name: g.name.clone(),
            linkage: g.linkage,
            section,
            align: g.align,
            size: g.size,
            bytes,
            relocs,
        });
    }
    out
}

fn select_function<C: CallConv<Reg = Reg>>(
    func: &ir::Function,
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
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
    // indirect calls are planned per distinct signature
    let mut indirect_plans: Vec<(Signature, TransportPlan<Reg>)> = Vec::new();
    for block in &func.blocks {
        for inst in &block.insts {
            match &inst.kind {
                InstKind::Call { callee: Callee::Direct(callee), .. }
                    if !call_plans.contains(*callee) =>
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
                InstKind::Call { callee: Callee::Indirect { sig, .. }, .. }
                    if !indirect_plans.iter().any(|(s, _)| s == sig) =>
                {
                    let call_plan = abi
                        .classify(sig)
                        .map_err(|e| diag(&inst.span, &e.to_string()))?;
                    indirect_plans.push((sig.clone(), call_plan));
                }
                _ => {}
            }
        }
    }
    let mut agg_calls = Vec::new();
    for inst in func.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::Call { dst: Some(dst), callee, .. } = &inst.kind
            && let Some(ret) = callee.sig(decls).and_then(|sig| sig.ret)
            && ret.ty().is_agg()
        {
            agg_calls.push((*dst, ret.ty().size()));
        }
    }
    let all_plans = call_plans
        .values()
        .chain(indirect_plans.iter().map(|(_, p)| p));
    let frame = FrameLayout::compute(func, abi, &plan, all_plans, &agg_calls)?;
    let next_label = Cell::new(func.blocks.len() as u32);
    let sel = FuncSel {
        func,
        decls,
        globals,
        frame,
        plan,
        call_plans,
        indirect_plans,
        next_label,
    };
    let insts = sel.select()?;
    Ok(MFunc { name: decl.name.clone(), linkage: decl.linkage, insts })
}

struct FuncSel<'a> {
    func: &'a ir::Function,
    decls: &'a IdTable<FuncId, FuncDecl>,
    globals: &'a IdTable<GlobalId, GlobalDecl>,
    frame: FrameLayout,
    plan: TransportPlan<Reg>,
    call_plans: IdMap<FuncId, TransportPlan<Reg>>,
    indirect_plans: Vec<(Signature, TransportPlan<Reg>)>,
    // labels for branches inside one instruction's expansion, numbered past
    // the block labels
    next_label: Cell<u32>,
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
        for (i, reg, width) in self.plan.xmm_args() {
            let offset = self.local_offset(SlotId(i as u32), &self.func.span)?;
            code.push(MInst::FStore { addr: Mem::Frame(offset), src: reg, width });
        }
        // Register aggregates land eightbyte by eightbyte in their (padded)
        // slots; the hidden return-storage pointer is kept for `ret`.
        for (i, loc) in self.plan.args().iter().enumerate() {
            if let ArgLoc::AggReg { lo, hi, .. } = *loc {
                let offset = self.local_offset(SlotId(i as u32), &self.func.span)?;
                for (k, part) in [Some(lo), hi].into_iter().flatten().enumerate() {
                    let addr = Mem::Frame(FrameOffset::new(offset.disp() + 8 * k as i32));
                    store_eightbyte(part, addr, &mut code);
                }
            }
        }
        if let (RetLoc::AggMemory { ptr, .. }, Some(save)) = (self.plan.ret(), self.frame.sret_save)
        {
            code.push(MInst::Store { addr: Mem::Frame(save), src: ptr, width: ScalarWidth::B8 });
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
        // Stack aggregates are copied in once every register is saved.
        for (i, loc) in self.plan.args().iter().enumerate() {
            if let ArgLoc::AggStack { offset, size } = *loc {
                let local = self.local_offset(SlotId(i as u32), &self.func.span)?;
                let src = self.frame.incoming_base + offset;
                code.push(MInst::Lea {
                    dst: Reg::Rsi,
                    addr: Mem::Incoming(IncomingOffset::new(src as i32)),
                });
                code.push(MInst::LeaFrame { dst: Reg::Rdi, offset: local });
                code.push(MInst::MovImm { dst: Reg::Rcx, imm: size as i64 });
                code.push(MInst::RepMovsb);
            }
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

    fn new_label(&self) -> LabelId {
        let n = self.next_label.get();
        self.next_label.set(n + 1);
        LabelId(n)
    }

    /// Load a value's raw bits into a GPR — a float constant as its bit
    /// pattern at `ty` — for moves that never interpret them (memory, stack).
    fn load_bits(&self, v: &Value, ty: Type, reg: Reg, code: &mut Vec<MInst>) -> Result<()> {
        match (*v, FloatWidth::from_type(ty)) {
            (Value::FConst(x), Some(width)) => {
                code.push(MInst::MovImm { dst: reg, imm: width.bits(x) });
                Ok(())
            }
            (Value::Const(_), Some(_)) => Err(diag(
                &self.func.span,
                &format!("internal: integer constant used as `{ty}`"),
            )),
            _ => self.load_val(v, reg, code),
        }
    }

    /// Load a float value into `dst` (a constant travels through `rax`).
    fn load_fval(
        &self,
        v: &Value,
        width: FloatWidth,
        dst: Xmm,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        match *v {
            Value::FConst(x) => {
                code.push(MInst::MovImm { dst: Reg::Rax, imm: width.bits(x) });
                code.push(MInst::MovqToXmm { dst, src: Reg::Rax });
            }
            Value::Reg(n) => {
                code.push(MInst::FLoad { dst, addr: Mem::Frame(self.frame.spill(n)), width });
            }
            Value::Const(_) => {
                return Err(diag(
                    &self.func.span,
                    "internal: integer constant used as a float operand",
                ));
            }
        }
        Ok(())
    }

    fn store_fspill(&self, dst: RegId, src: Xmm, width: FloatWidth, code: &mut Vec<MInst>) {
        code.push(MInst::FStore { addr: Mem::Frame(self.frame.spill(dst)), src, width });
    }

    // `ucomis*` + `setcc`: `>`/`>=` test CF/ZF directly (CF is set when
    // unordered, so NaN reads false); `<`/`<=` swap the operands into that
    // form; `==`/`!=` also consult PF, which only NaN sets.
    fn fcmp(&self, pred: FPred, width: FloatWidth, code: &mut Vec<MInst>) {
        let (a, b, cc) = match pred {
            FPred::OGt => (Xmm::X0, Xmm::X1, Cc::A),
            FPred::OGe => (Xmm::X0, Xmm::X1, Cc::Ae),
            FPred::OLt => (Xmm::X1, Xmm::X0, Cc::A),
            FPred::OLe => (Xmm::X1, Xmm::X0, Cc::Ae),
            FPred::OEq => (Xmm::X0, Xmm::X1, Cc::E),
            FPred::UNe => (Xmm::X0, Xmm::X1, Cc::Ne),
        };
        code.push(MInst::Ucomi { width, a, b });
        code.push(MInst::SetCc { cc, dst: Reg::Rax });
        match pred {
            FPred::OEq => {
                code.push(MInst::SetCc { cc: Cc::Np, dst: Reg::Rcx });
                code.push(MInst::Alu { op: AluOp::And, dst: Reg::Rax, src: Reg::Rcx });
            }
            FPred::UNe => {
                code.push(MInst::SetCc { cc: Cc::P, dst: Reg::Rcx });
                code.push(MInst::Alu { op: AluOp::Or, dst: Reg::Rax, src: Reg::Rcx });
            }
            _ => {}
        }
        code.push(MInst::Extend {
            dst: Reg::Rax,
            src: Reg::Rax,
            width: NarrowWidth::B1,
            ext: Extend::Zero,
        });
    }

    // `rax` (a canonical `u64`) to a float in `xmm0`. Below 2^63 it is a
    // non-negative `i64`; above, halve it keeping the lost bit sticky
    // (`v >> 1 | v & 1`, so the one rounding stays correct), convert, double.
    fn u64_to_float(&self, width: FloatWidth, code: &mut Vec<MInst>) {
        let (big, done) = (self.new_label(), self.new_label());
        code.push(MInst::Test { a: Reg::Rax, b: Reg::Rax });
        code.push(MInst::JmpCc { cc: Cc::L, target: big });
        code.push(MInst::CvtIntToF { width, dst: Xmm::X0, src: Reg::Rax });
        code.push(MInst::Jmp(done));
        code.push(MInst::Label(big));
        code.push(MInst::MovImm { dst: Reg::Rdx, imm: 1 });
        code.push(MInst::Alu { op: AluOp::And, dst: Reg::Rdx, src: Reg::Rax });
        code.push(MInst::MovImm { dst: Reg::Rcx, imm: 1 });
        code.push(MInst::Shift { op: ShiftOp::Shr, dst: Reg::Rax });
        code.push(MInst::Alu { op: AluOp::Or, dst: Reg::Rax, src: Reg::Rdx });
        code.push(MInst::CvtIntToF { width, dst: Xmm::X0, src: Reg::Rax });
        code.push(MInst::FAlu { op: FAluOp::Add, width, dst: Xmm::X0, src: Xmm::X0 });
        code.push(MInst::Label(done));
    }

    // `xmm0` to a `u64` in `rax`: below 2^63 a plain truncating convert;
    // at or above, convert `x - 2^63` and set the top bit back.
    fn float_to_u64(&self, width: FloatWidth, code: &mut Vec<MInst>) {
        let (big, done) = (self.new_label(), self.new_label());
        code.push(MInst::MovImm { dst: Reg::Rax, imm: width.bits(9223372036854775808.0) });
        code.push(MInst::MovqToXmm { dst: Xmm::X1, src: Reg::Rax });
        code.push(MInst::Ucomi { width, a: Xmm::X0, b: Xmm::X1 });
        code.push(MInst::JmpCc { cc: Cc::Ae, target: big });
        code.push(MInst::CvtFToInt { width, dst: Reg::Rax, src: Xmm::X0 });
        code.push(MInst::Jmp(done));
        code.push(MInst::Label(big));
        code.push(MInst::FAlu { op: FAluOp::Sub, width, dst: Xmm::X0, src: Xmm::X1 });
        code.push(MInst::CvtFToInt { width, dst: Reg::Rax, src: Xmm::X0 });
        code.push(MInst::MovImm { dst: Reg::Rcx, imm: i64::MIN });
        code.push(MInst::Alu { op: AluOp::Xor, dst: Reg::Rax, src: Reg::Rcx });
        code.push(MInst::Label(done));
    }

    fn convert(&self, inst: &ir::Inst, code: &mut Vec<MInst>) -> Result<()> {
        let InstKind::Convert { dst, kind, val } = &inst.kind else {
            unreachable!("convert() takes a Convert instruction");
        };
        let span = &inst.span;
        match *kind {
            CastKind::SIToF(t) | CastKind::UIToF(t) => {
                let width = fwidth(t, span)?;
                self.load_val(val, Reg::Rax, code)?;
                if matches!(kind, CastKind::UIToF(_)) {
                    self.u64_to_float(width, code);
                } else {
                    code.push(MInst::CvtIntToF { width, dst: Xmm::X0, src: Reg::Rax });
                }
                self.store_fspill(*dst, Xmm::X0, width, code);
            }
            CastKind::FToSI(t) | CastKind::FToUI(t) => {
                let width = fwidth(t, span)?;
                self.load_fval(val, width, Xmm::X0, code)?;
                if matches!(kind, CastKind::FToUI(_)) {
                    self.float_to_u64(width, code);
                } else {
                    code.push(MInst::CvtFToInt { width, dst: Reg::Rax, src: Xmm::X0 });
                }
                self.store_spill(*dst, Reg::Rax, code);
            }
            CastKind::FExt | CastKind::FTrunc => {
                let (from, to) = match kind {
                    CastKind::FExt => (FloatWidth::F32, FloatWidth::F64),
                    _ => (FloatWidth::F64, FloatWidth::F32),
                };
                self.load_fval(val, from, Xmm::X0, code)?;
                code.push(MInst::CvtFToF { to, dst: Xmm::X0, src: Xmm::X0 });
                self.store_fspill(*dst, Xmm::X0, to, code);
            }
            int_kind => {
                self.load_val(val, Reg::Rax, code)?;
                let (width, ext) = extend_of(int_kind);
                code.push(MInst::Extend { dst: Reg::Rax, src: Reg::Rax, width, ext });
                self.store_spill(*dst, Reg::Rax, code);
            }
        }
        Ok(())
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
            InstKind::FBin { dst, op, lhs, rhs, ty, .. } => {
                let width = fwidth(*ty, &inst.span)?;
                self.load_fval(lhs, width, Xmm::X0, code)?;
                self.load_fval(rhs, width, Xmm::X1, code)?;
                let op = match op {
                    FBinOp::Add => FAluOp::Add,
                    FBinOp::Sub => FAluOp::Sub,
                    FBinOp::Mul => FAluOp::Mul,
                    FBinOp::Div => FAluOp::Div,
                };
                code.push(MInst::FAlu { op, width, dst: Xmm::X0, src: Xmm::X1 });
                self.store_fspill(*dst, Xmm::X0, width, code);
                Ok(())
            }
            InstKind::FCmp { dst, pred, lhs, rhs, ty, .. } => {
                let width = fwidth(*ty, &inst.span)?;
                self.load_fval(lhs, width, Xmm::X0, code)?;
                self.load_fval(rhs, width, Xmm::X1, code)?;
                self.fcmp(*pred, width, code);
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            // flip the sign bit in a GPR: `x ^ -0.0`
            InstKind::FNeg { dst, val, ty, .. } => {
                let mask = match fwidth(*ty, &inst.span)? {
                    FloatWidth::F32 => 0x8000_0000,
                    FloatWidth::F64 => i64::MIN,
                };
                self.load_bits(val, *ty, Reg::Rax, code)?;
                code.push(MInst::MovImm { dst: Reg::Rcx, imm: mask });
                code.push(MInst::Alu { op: AluOp::Xor, dst: Reg::Rax, src: Reg::Rcx });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::Convert { .. } => self.convert(inst, code),
            InstKind::Load { dst, slot, ty, signed } => {
                let mode = mem_load_mode(*ty, *signed)
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar load type (TBD)"))?;
                let offset = self.local_offset(*slot, &inst.span)?;
                code.push(MInst::Load { dst: Reg::Rax, addr: Mem::Frame(offset), mode });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::Store { slot, val, ty } => {
                let width = mem_width(*ty)
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar store type (TBD)"))?;
                let offset = self.local_offset(*slot, &inst.span)?;
                self.load_bits(val, *ty, Reg::Rax, code)?;
                code.push(MInst::Store { addr: Mem::Frame(offset), src: Reg::Rax, width });
                Ok(())
            }
            InstKind::SlotAddr { dst, slot } => {
                let offset = self.local_offset(*slot, &inst.span)?;
                code.push(MInst::LeaFrame { dst: Reg::Rax, offset });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::FuncAddr { dst, func } => {
                let sym = self.decls[*func].name.clone();
                code.push(MInst::LoadGot { dst: Reg::Rax, sym });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::GlobalAddr { dst, global } => {
                let g = self
                    .globals
                    .get(*global)
                    .ok_or_else(|| diag(&inst.span, "internal: reference to nonexistent global"))?;
                let sym = g.name.clone();
                if g.init.is_some() {
                    code.push(MInst::LeaSymbol { dst: Reg::Rax, sym });
                } else {
                    code.push(MInst::LoadGot { dst: Reg::Rax, sym });
                }
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::LoadPtr { dst, addr, ty, signed } => {
                let mode = mem_load_mode(*ty, *signed)
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar load type (TBD)"))?;
                self.load_val(addr, Reg::Rcx, code)?;
                code.push(MInst::Load { dst: Reg::Rax, addr: Mem::Indirect(Reg::Rcx), mode });
                self.store_spill(*dst, Reg::Rax, code);
                Ok(())
            }
            InstKind::StorePtr { addr, val, ty } => {
                let width = mem_width(*ty)
                    .ok_or_else(|| diag(&inst.span, "unsupported scalar store type (TBD)"))?;
                self.load_bits(val, *ty, Reg::Rax, code)?;
                self.load_val(addr, Reg::Rcx, code)?;
                code.push(MInst::Store { addr: Mem::Indirect(Reg::Rcx), src: Reg::Rax, width });
                Ok(())
            }
            // nothing is live in registers between instructions, so the
            // string-move registers are free (and DF is clear, psABI §3.2.1)
            InstKind::Copy { dst, src, size } => {
                self.load_val(src, Reg::Rsi, code)?;
                self.load_val(dst, Reg::Rdi, code)?;
                code.push(MInst::MovImm { dst: Reg::Rcx, imm: *size as i64 });
                code.push(MInst::RepMovsb);
                Ok(())
            }
            InstKind::Call { dst, callee, args } => {
                let call_plan = match callee {
                    Callee::Direct(id) => &self.call_plans[*id],
                    Callee::Indirect { sig, .. } => {
                        &self
                            .indirect_plans
                            .iter()
                            .find(|(s, _)| s == sig)
                            .expect("every indirect signature was planned")
                            .1
                    }
                };
                if args.len() != call_plan.args().len() {
                    return Err(diag(
                        &inst.span,
                        "internal: call argument count does not match ABI plan",
                    ));
                }
                // Aggregates go first, while no argument register is live:
                // stack ones are copied whole into the outgoing area, register
                // ones into the stage, from where whole eightbytes load
                // without reading past the source object.
                let mut staged = 0;
                let mut stage_at = Vec::new();
                for (i, loc) in call_plan.args().iter().enumerate() {
                    let (dst, size) = match *loc {
                        ArgLoc::AggStack { offset, size } => {
                            let dst = Mem::Outgoing(OutgoingOffset::new(offset as i32));
                            (dst, size)
                        }
                        ArgLoc::AggReg { hi, size, .. } => {
                            stage_at.push((i, staged));
                            let dst = Mem::Frame(self.frame.stage(staged));
                            staged += 1 + usize::from(hi.is_some());
                            (dst, size)
                        }
                        _ => continue,
                    };
                    self.load_val(&args[i], Reg::Rsi, code)?;
                    code.push(MInst::Lea { dst: Reg::Rdi, addr: dst });
                    code.push(MInst::MovImm { dst: Reg::Rcx, imm: size as i64 });
                    code.push(MInst::RepMovsb);
                }
                // Marshall stack arguments via `rax` before populating argument
                // registers so scratch use cannot clobber any register argument.
                // `TransportPlan` guarantees all stack slots are disjoint and
                // all argument registers are distinct.
                let params = &callee.sig(self.decls).expect("planned above").params;
                for (i, slot, pass) in call_plan.stack_args() {
                    self.load_bits(&args[i], params[i].ty(), Reg::Rax, code)?;
                    emit_pass_norm(Reg::Rax, pass, code);
                    code.push(MInst::Store {
                        addr: Mem::Outgoing(self.frame.outgoing(slot)),
                        src: Reg::Rax,
                        width: slot.slot_width(),
                    });
                }
                // float constants go through `rax`, which passes nothing
                for (i, reg, width) in call_plan.xmm_args() {
                    self.load_fval(&args[i], width, reg, code)?;
                }
                for (i, reg, pass) in call_plan.reg_args() {
                    self.load_val(&args[i], reg, code)?;
                    emit_pass_norm(reg, pass, code);
                }
                for (i, k) in stage_at {
                    let ArgLoc::AggReg { lo, hi, .. } = call_plan.args()[i] else {
                        unreachable!("staged only register aggregates");
                    };
                    for (j, part) in [Some(lo), hi].into_iter().flatten().enumerate() {
                        load_eightbyte(part, Mem::Frame(self.frame.stage(k + j)), code);
                    }
                }
                let ret_buf = dst.and_then(|d| self.frame.ret_bufs.get(&d).copied());
                if let (RetLoc::AggMemory { ptr, .. }, Some(buf)) = (call_plan.ret(), ret_buf) {
                    code.push(MInst::LeaFrame { dst: ptr, offset: buf });
                }
                match callee {
                    Callee::Direct(id) => {
                        code.push(MInst::Call { callee: self.decls[*id].name.clone() });
                    }
                    // `rax` carries no argument in this (non-variadic)
                    // convention and nothing above leaves a value in it, so
                    // the target loads last without clobbering one (a
                    // variadic call would need `%al`)
                    Callee::Indirect { ptr, .. } => {
                        self.load_val(ptr, Reg::Rax, code)?;
                        code.push(MInst::CallIndirect { target: Reg::Rax });
                    }
                }
                match (*dst, call_plan.ret()) {
                    (Some(dst), RetLoc::Reg { reg, pass }) => {
                        emit_pass_norm(reg, pass, code);
                        self.store_spill(dst, reg, code);
                    }
                    (Some(dst), RetLoc::Xmm { reg, width }) => {
                        self.store_fspill(dst, reg, width, code);
                    }
                    // the result's value is its storage's address
                    (Some(dst), RetLoc::AggReg { lo, hi, .. }) if ret_buf.is_some() => {
                        let buf = ret_buf.unwrap();
                        for (j, part) in [Some(lo), hi].into_iter().flatten().enumerate() {
                            let addr = Mem::Frame(FrameOffset::new(buf.disp() + 8 * j as i32));
                            store_eightbyte(part, addr, code);
                        }
                        code.push(MInst::LeaFrame { dst: Reg::Rax, offset: buf });
                        self.store_spill(dst, Reg::Rax, code);
                    }
                    (Some(dst), RetLoc::AggMemory { .. }) if ret_buf.is_some() => {
                        code.push(MInst::LeaFrame { dst: Reg::Rax, offset: ret_buf.unwrap() });
                        self.store_spill(dst, Reg::Rax, code);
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
                    (Some(v), RetLoc::Xmm { reg, width }) => {
                        self.load_fval(v, width, reg, code)?;
                    }
                    // `v` is the returned aggregate's address: copy it into
                    // the stage, then load whole eightbytes from there
                    (Some(v), RetLoc::AggReg { lo, hi, size }) => {
                        self.load_val(v, Reg::Rsi, code)?;
                        code.push(MInst::LeaFrame { dst: Reg::Rdi, offset: self.frame.stage(0) });
                        code.push(MInst::MovImm { dst: Reg::Rcx, imm: size as i64 });
                        code.push(MInst::RepMovsb);
                        for (j, part) in [Some(lo), hi].into_iter().flatten().enumerate() {
                            load_eightbyte(part, Mem::Frame(self.frame.stage(j)), code);
                        }
                    }
                    // copy it to the caller's storage, whose address returns
                    (Some(v), RetLoc::AggMemory { ret, size, .. }) => {
                        let save = Mem::Frame(self.frame.sret_save.expect("sret pointer saved"));
                        self.load_val(v, Reg::Rsi, code)?;
                        code.push(MInst::Load { dst: Reg::Rdi, addr: save, mode: LoadMode::Qword });
                        code.push(MInst::MovImm { dst: Reg::Rcx, imm: size as i64 });
                        code.push(MInst::RepMovsb);
                        code.push(MInst::Load { dst: ret, addr: save, mode: LoadMode::Qword });
                    }
                    (None, _) => {}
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

// Move one eightbyte of a register aggregate between its register and memory.
fn store_eightbyte(part: Eightbyte<Reg>, addr: Mem, code: &mut Vec<MInst>) {
    code.push(match part {
        Eightbyte::Int(src) => MInst::Store { addr, src, width: ScalarWidth::B8 },
        Eightbyte::Sse(src) => MInst::FStore { addr, src, width: FloatWidth::F64 },
    });
}

fn load_eightbyte(part: Eightbyte<Reg>, addr: Mem, code: &mut Vec<MInst>) {
    code.push(match part {
        Eightbyte::Int(dst) => MInst::Load { dst, addr, mode: LoadMode::Qword },
        Eightbyte::Sse(dst) => MInst::FLoad { dst, addr, width: FloatWidth::F64 },
    });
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
        _ => unreachable!("float casts are selected in `convert`"),
    }
}

fn fwidth(ty: Type, span: &Span) -> Result<FloatWidth> {
    FloatWidth::from_type(ty)
        .ok_or_else(|| diag(span, &format!("internal: `{ty}` float operation")))
}

// Memory accesses move a float's raw bits through a GPR, unextended.
fn mem_load_mode(ty: Type, signed: bool) -> Option<LoadMode> {
    match FloatWidth::from_type(ty) {
        Some(w) => Some(LoadMode::from_width(w.scalar_width(), Extend::Zero)),
        None => LoadMode::from_int_ptr_type(ty, signed),
    }
}

fn mem_width(ty: Type) -> Option<ScalarWidth> {
    match FloatWidth::from_type(ty) {
        Some(w) => Some(w.scalar_width()),
        None => ScalarWidth::from_int_ptr_type(ty),
    }
}

fn diag(span: &Span, msg: &str) -> Error {
    span.clone().into_error(anyhow!("{msg}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{
        AbiParam, Block, BlockId, Function, Inst, Linkage, NarrowInt, Program, Signature, Type,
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
            linkage: Linkage::External,
        });
        let ext7_id = decls.push(FuncDecl {
            name: "ext7".into(),
            sig: Signature { params: vec![AbiParam::signed(NarrowInt::I32); 7], ret: None },
            linkage: Linkage::External,
        });
        let ext9_id = decls.push(FuncDecl {
            name: "ext9".into(),
            sig: Signature { params: vec![AbiParam::signed(NarrowInt::I32); 9], ret: None },
            linkage: Linkage::External,
        });
        let caller_id = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None },
            linkage: Linkage::External,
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
                kind: InstKind::Call {
                    dst: None,
                    callee: Callee::Direct(ext7_id),
                    args: vec![Value::Const(1); 7],
                },
                span: span(),
            },
            Inst {
                kind: InstKind::Call {
                    dst: None,
                    callee: Callee::Direct(ext9_id),
                    args: vec![Value::Const(2); 9],
                },
                span: span(),
            },
        ];
        let caller = Function {
            id: caller_id,
            slots: vec![],
            blocks: vec![Block { id: BlockId(0), insts: calls, term: Terminator::Ret(None) }],
            span: span(),
        };
        let prog = select_program(&Program {
            decls,
            globals: IdTable::new(),
            funcs: vec![callee, caller],
        })
        .unwrap();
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
            linkage: Linkage::External,
        });
        let caller_id = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None },
            linkage: Linkage::External,
        });
        let call = Inst {
            kind: InstKind::Call {
                dst: None,
                callee: Callee::Direct(ext7_id),
                args: vec![Value::Const(7); 7],
            },
            span: span(),
        };
        let func = Function {
            id: caller_id,
            slots: vec![],
            blocks: vec![Block { id: BlockId(0), insts: vec![call], term: Terminator::Ret(None) }],
            span: span(),
        };
        let prog =
            select_program(&Program { decls, globals: IdTable::new(), funcs: vec![func] }).unwrap();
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
            linkage: Linkage::External,
        });
        let caller_id = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None },
            linkage: Linkage::External,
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
                        callee: Callee::Direct(narrow_id),
                        args: vec![Value::Const(-5); 7],
                    },
                    span: span(),
                }],
                term: Terminator::Ret(None),
            }],
            span: span(),
        };
        let prog = select_program(&Program {
            decls,
            globals: IdTable::new(),
            funcs: vec![callee, caller],
        })
        .unwrap();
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
            linkage: Linkage::External,
        });
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature { params: vec![], ret: Some(AbiParam::signed(NarrowInt::I8)) },
            linkage: Linkage::External,
        });
        let call = Inst {
            kind: InstKind::Call {
                dst: Some(RegId(0)),
                callee: Callee::Direct(narrow_id),
                args: vec![],
            },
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
        let prog =
            select_program(&Program { decls, globals: IdTable::new(), funcs: vec![func] }).unwrap();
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
            linkage: Linkage::External,
        });
        let ext_a = decls.push(FuncDecl {
            name: "ext_a".into(),
            sig: Signature {
                params: vec![AbiParam::signed(NarrowInt::I8)],
                ret: Some(AbiParam::unsigned(NarrowInt::I16)),
            },
            linkage: Linkage::External,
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
            linkage: Linkage::External,
        });
        let caller = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None },
            linkage: Linkage::External,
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
                            callee: Callee::Direct(ext_a),
                            args: vec![Value::Const(-1)],
                        },
                        span: span(),
                    },
                    Inst {
                        kind: InstKind::Call {
                            dst: None,
                            callee: Callee::Direct(ext_b),
                            args: vec![Value::Const(1); 7],
                        },
                        span: span(),
                    },
                    Inst {
                        kind: InstKind::Call {
                            dst: Some(RegId(1)),
                            callee: Callee::Direct(ext_a),
                            args: vec![Value::Const(-2)],
                        },
                        span: span(),
                    },
                ],
                term: Terminator::Ret(None),
            }],
            span: span(),
        };
        let prog =
            select_program(&Program { decls, globals: IdTable::new(), funcs: vec![func] }).unwrap();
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
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature { params: vec![], ret: None },
            linkage: Linkage::External,
        });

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
            select_program(&Program {
                decls: decls.clone(),
                globals: IdTable::new(),
                funcs: vec![huge_reg],
            })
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
            select_program(&Program {
                decls: decls.clone(),
                globals: IdTable::new(),
                funcs: vec![huge_agg],
            })
            .is_err()
        );

        // Float types on IBin/ICmp, and integer constants stored as floats,
        // must be diagnosed rather than treated as int widths.
        for bad_inst in [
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
                select_program(&Program {
                    decls: decls.clone(),
                    globals: IdTable::new(),
                    funcs: vec![f],
                })
                .is_err()
            );
        }

        // Defined globals select into `.data`/`.rodata`/`.bss` and emit valid ELF.
        let mut globals = IdTable::new();
        let g_data = globals.push(GlobalDecl {
            name: "g".into(),
            linkage: Linkage::External,
            size: 4,
            align: 4,
            readonly: false,
            init: Some(GlobalInit::Bytes { bytes: vec![1, 2, 3, 4], relocs: vec![] }),
        });
        let g_bss = globals.push(GlobalDecl {
            name: "z".into(),
            linkage: Linkage::Internal,
            size: 8,
            align: 8,
            readonly: false,
            init: Some(GlobalInit::Zero),
        });
        let g_ext = globals.push(GlobalDecl {
            name: "ext_g".into(),
            linkage: Linkage::External,
            size: 4,
            align: 4,
            readonly: false,
            init: None,
        });
        let with_data = Program {
            decls: decls.clone(),
            globals,
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    id: BlockId(0),
                    insts: vec![
                        Inst {
                            kind: InstKind::GlobalAddr { dst: RegId(0), global: g_data },
                            span: span(),
                        },
                        Inst {
                            kind: InstKind::GlobalAddr { dst: RegId(1), global: g_bss },
                            span: span(),
                        },
                        Inst {
                            kind: InstKind::GlobalAddr { dst: RegId(2), global: g_ext },
                            span: span(),
                        },
                    ],
                    term: Terminator::Ret(None),
                }],
                span: span(),
            }],
        };
        let mprog = select_program(&with_data).unwrap();
        assert_eq!(mprog.data.len(), 2);
        assert_eq!(mprog.data[0].section, DataSection::Data);
        assert_eq!(mprog.data[1].section, DataSection::Bss);
        assert!(
            mprog.funcs[0]
                .insts
                .iter()
                .any(|i| matches!(i, MInst::LeaSymbol { sym, .. } if sym == "g"))
        );
        assert!(
            mprog.funcs[0]
                .insts
                .iter()
                .any(|i| matches!(i, MInst::LoadGot { sym, .. } if sym == "ext_g"))
        );

        // Out-of-bounds slot and mismatched call arity diagnose cleanly instead of panicking.
        let bad_slot = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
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
        };
        assert!(select_program(&bad_slot).is_err());

        let bad_arity = Program {
            decls,
            globals: IdTable::new(),
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    id: BlockId(0),
                    insts: vec![Inst {
                        kind: InstKind::Call {
                            dst: None,
                            callee: Callee::Direct(f_id),
                            args: vec![Value::Const(1)],
                        },
                        span: span(),
                    }],
                    term: Terminator::Ret(None),
                }],
                span: span(),
            }],
        };
        assert!(select_program(&bad_arity).is_err());
    }
}
