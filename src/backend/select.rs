//! Frame layout and spill-everything instruction selection (BB IR → `MProgram`).
//!
//! Callee prologue parameter saves, caller argument marshalling, stack frame
//! alignment, and return value moves all consume the `CallConv` and its
//! validated `TransportPlan` instead of embedding calling-convention rules here.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroI32;

use anyhow::anyhow;

use std::cell::{Cell, RefCell};

use super::abi::{
    ArgLoc, CallConv, Eightbyte, RetLoc, ScalarPass, StackSlot, SysV64, TransportPlan,
};
use super::machine::{
    AddrBase, AluOp, Cc, DataRelocRecord, DataRelocTarget, DataSection, EncodedData, Extend,
    FAluOp, FloatWidth, FrameEvent, FrameOffset, FrameSize, IncomingOffset, LabelId, LoadMode,
    MFunc, MInst, MProgram, Mem, NarrowWidth, OutgoingOffset, Reg, RegSet, ScalarWidth, Scale,
    ShiftOp, X87Mem, Xmm,
};
use super::regalloc::FoldedAddr;
use super::regalloc::{
    FoldPlan, MoveLoc, VCalflee, VClass, VEdge, VFunc, VInst, VInstKind, VOperand, VReg, VTerm,
    live_intervals, pack_slots, resolve_parallel_moves,
};
use crate::diagnostic::{Error, Span};
use crate::ir::{
    self, AbiParam, AtomicOrder, AtomicRmwOp, BlockCall, BlockId, Callee, CastKind, DataChunk, F80,
    FBinOp, FPred, FuncDecl, FuncId, GlobalDecl, GlobalId, GlobalInit, IBinOp, IPred, IdTable,
    InstKind, RegId, Signature, Signedness, SlotId, Terminator, Type, Value,
};
use crate::types::AtomicFenv;

type Result<T> = std::result::Result<T, Error>;

// Single source of truth for SSA spill-slot width and scratch registers used
// by instruction selection.
const SPILL_WIDTH: ScalarWidth = ScalarWidth::B8;
// Maximum stack realignment for over-aligned local objects: gcc's limit
// (2^28). The prologue's `and rsp, -align` realigns for any of them.
const MAX_LOCAL_ALIGN: usize = crate::types::MAX_STACK_ALIGN as usize;

#[derive(Debug, Clone, Copy)]
pub enum LocalLoc {
    Rbp(FrameOffset),
    Rsp(OutgoingOffset),
}

impl LocalLoc {
    // The prologue's operand, used before any dynamic allocation has
    // moved `rsp`, so rsp-relative storage is still at `[rsp + disp]`.
    fn mem(self) -> Mem {
        match self {
            Self::Rbp(off) => Mem::Frame(off),
            Self::Rsp(off) => Mem::Outgoing(off),
        }
    }

    // Memory operand for `add` bytes into this location. A rsp-relative
    // location in a dynamically sized frame must be reached through the
    // saved realigned stack pointer (staged in rcx), because `rsp` itself
    // moves with every VLA or alloca block.
    fn mem_at(self, add: i32, realigned_base: Option<FrameOffset>, code: &mut Vec<MInst>) -> Mem {
        match self {
            Self::Rbp(off) => match off.disp().checked_add(add) {
                Some(disp) => Mem::Frame(FrameOffset::new(disp)),
                None => {
                    code.push(MInst::LeaFrame { dst: Reg::Rcx, offset: off });
                    code.push(MInst::MovImm { dst: Reg::Rdx, imm: i64::from(add) });
                    code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rcx, src: Reg::Rdx });
                    Mem::Indirect(Reg::Rcx)
                }
            },
            Self::Rsp(off) => match realigned_base {
                Some(base) => {
                    code.push(MInst::Load {
                        dst: Reg::Rcx,
                        addr: Mem::Frame(base),
                        mode: LoadMode::Qword,
                    });
                    match off.disp().checked_add(add) {
                        Some(disp) => Mem::BaseDisp { base: Reg::Rcx, disp },
                        None => {
                            code.push(MInst::AluImm {
                                op: AluOp::Add,
                                dst: Reg::Rcx,
                                imm: off.disp(),
                            });
                            code.push(MInst::MovImm { dst: Reg::Rdx, imm: i64::from(add) });
                            code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rcx, src: Reg::Rdx });
                            Mem::Indirect(Reg::Rcx)
                        }
                    }
                }
                None => match off.disp().checked_add(add) {
                    Some(disp) => Mem::Outgoing(OutgoingOffset::new(disp)),
                    None => {
                        code.push(MInst::LeaRsp { dst: Reg::Rcx, offset: off });
                        code.push(MInst::MovImm { dst: Reg::Rdx, imm: i64::from(add) });
                        code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rcx, src: Reg::Rdx });
                        Mem::Indirect(Reg::Rcx)
                    }
                },
            },
        }
    }

    fn lea(self, dst: Reg, realigned_base: Option<FrameOffset>, code: &mut Vec<MInst>) {
        match self {
            Self::Rbp(offset) => code.push(MInst::LeaFrame { dst, offset }),
            Self::Rsp(offset) => match realigned_base {
                Some(base) => {
                    code.push(MInst::Load { dst, addr: Mem::Frame(base), mode: LoadMode::Qword });
                    if offset.disp() != 0 {
                        code.push(MInst::Lea {
                            dst,
                            addr: Mem::BaseDisp { base: dst, disp: offset.disp() },
                        });
                    }
                }
                None => code.push(MInst::LeaRsp { dst, offset }),
            },
        }
    }
}

/// A spill home named by its index within a size/alignment class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpillSlot {
    Scalar(usize),
    Wide(usize),
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SpillSlots {
    pub scalar: usize,
    pub wide: usize,
}

/// Single owner of stack-frame offsets for one function. Values use eightbyte
/// homes or aligned 16-byte f80 homes. Source locals, parameter homes and ABI
/// buffers are separate. Incoming stack parameters are above rbp, and outgoing
/// arguments and over-aligned locals use the stable rsp after realignment.
#[derive(Debug, Clone)]
pub struct FrameLayout {
    spills: SpillSlots,
    wide_base: usize,
    saved: Vec<(Reg, FrameOffset)>,
    x87_scratch: Option<FrameOffset>,
    locals: Vec<LocalLoc>,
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
    ret_bufs: HashMap<RegId, LocalLoc>,
    realign: Option<i32>,
    // saved realigned rsp for over-aligned locals when dynamic allocations move rsp
    realigned_base: Option<FrameOffset>,
    // base of a variadic function's register save area, if it uses `va_start`
    reg_save: Option<FrameOffset>,
    // the call_align-aligned bytes above rsp that a dynamic allocation leaves
    // below its block: the outgoing-argument area
    dynamic_bottom: i32,
    dynamic_align: u32,
}

// Bytes of `FrameLayout::stage`: one eightbyte per integer and SSE
// argument register (6 + 8).
const STAGE_BYTES: usize = 8 * 14;

fn plan_value_homes(
    func: &ir::Function,
    share_spills: bool,
    too_large: impl Fn() -> Error,
) -> Result<(HashMap<RegId, SpillSlot>, SpillSlots)> {
    // block parameters are eightbyte values too (never `f80`)
    let defs: Vec<_> = func
        .blocks
        .iter()
        .flat_map(|b| {
            let params = b.params.iter().map(|p| (p.reg, false));
            params.chain(b.insts.iter().filter_map(|i| {
                i.dst().map(|reg| {
                    (
                        reg,
                        matches!(i.kind.dst_type(), Some(Type::F80 | Type::I128)),
                    )
                })
            }))
        })
        .collect();
    let ((scalar, scalar_count), (wide, wide_count)) = if share_spills {
        let wide_regs: HashSet<_> = defs
            .iter()
            .filter(|(_, wide)| *wide)
            .map(|&(reg, _)| reg)
            .collect();
        let (wide, scalar) = live_intervals(func)
            .into_iter()
            .partition(|range| wide_regs.contains(&range.reg));
        (pack_slots(scalar), pack_slots(wide))
    } else {
        // Preserve the dedicated layout exactly, including holes and the
        // legacy eightbytes reserved for f80 IDs.
        let mut scalar = Vec::new();
        let mut wide = Vec::new();
        let mut scalar_count = 0;
        for (reg, is_wide) in defs {
            let index = reg.0 as usize;
            scalar_count = scalar_count.max(index.checked_add(1).ok_or_else(&too_large)?);
            if is_wide {
                wide.push((reg, wide.len()));
            } else {
                scalar.push((reg, index));
            }
        }
        let wide_count = wide.len();
        ((scalar, scalar_count), (wide, wide_count))
    };
    let homes = scalar
        .into_iter()
        .map(|(reg, slot)| (reg, SpillSlot::Scalar(slot)))
        .chain(
            wide.into_iter()
                .map(|(reg, slot)| (reg, SpillSlot::Wide(slot))),
        )
        .collect();
    Ok((homes, SpillSlots { scalar: scalar_count, wide: wide_count }))
}

impl FrameLayout {
    pub fn compute<'a>(
        func: &ir::Function,
        decls: &IdTable<FuncId, FuncDecl>,
        callee: &TransportPlan<Reg>,
        calls: impl IntoIterator<Item = &'a TransportPlan<Reg>>,
        agg_calls: &[(RegId, usize, usize)],
        spills: SpillSlots,
        callee_saved: RegSet,
    ) -> Result<Self> {
        let too_large = || diag(&func.span, "stack frame too large (over 2 GiB)");
        let scalar_bytes = spills
            .scalar
            .checked_mul(SPILL_WIDTH.bytes())
            .ok_or_else(too_large)?;
        let wide_base = if spills.wide == 0 {
            scalar_bytes
        } else {
            scalar_bytes
                .checked_next_multiple_of(16)
                .ok_or_else(too_large)?
        };
        let mut used = spills
            .wide
            .checked_mul(16)
            .and_then(|bytes| wide_base.checked_add(bytes))
            .ok_or_else(too_large)?;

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
        let mut call_align = frame_align;
        let mut needs_stage = matches!(
            callee.ret(),
            RetLoc::AggReg { .. } | RetLoc::Float128Agg { .. } | RetLoc::AggVec { .. }
        );
        for call_plan in calls {
            outgoing = outgoing.max(call_plan.stack_arg_bytes());
            call_align = call_align.max(call_plan.stack_arg_align() as usize);
            needs_stage |= call_plan.args().iter().any(|a| {
                matches!(
                    a,
                    ArgLoc::AggReg { .. } | ArgLoc::Float128Agg { .. } | ArgLoc::AggVec { .. }
                )
            });
        }
        if call_align > MAX_LOCAL_ALIGN {
            return Err(diag(
                &func.span,
                &format!(
                    "requested alignment {call_align} of a stack argument exceeds maximum \
                     {MAX_LOCAL_ALIGN}"
                ),
            ));
        }

        let slot16 = |used: &mut usize| -> Result<FrameOffset> {
            *used = used
                .checked_next_multiple_of(16)
                .and_then(|n| n.checked_add(16))
                .ok_or_else(too_large)?;
            Ok(FrameOffset::new(
                -i32::try_from(*used).map_err(|_| too_large())?,
            ))
        };
        let insts = || func.blocks.iter().flat_map(|b| b.insts.iter());
        let sig = &decls[func.id].sig;
        let x87 = spills.wide != 0
            || sig_mentions_f80(sig)
            || insts().any(|i| mentions_f80(&i.kind, decls));
        let x87_scratch = if x87 { Some(slot16(&mut used)?) } else { None };
        // With a dynamic stack, rsp moves while the frame lives: the
        // outgoing area is a whole number of 16-byte units, so the space a
        // block may reach up to stays clear of the rbp-addressed frame, and
        // nothing else may be rsp-addressed.
        let dynamic = insts().any(|i| matches!(i.kind, InstKind::Alloca { .. }));
        let mut rsp_used = if dynamic {
            (outgoing as usize)
                .checked_next_multiple_of(call_align)
                .ok_or_else(too_large)?
        } else {
            outgoing as usize
        };
        let dynamic_bottom = i32::try_from(rsp_used).map_err(|_| too_large())?;
        let mut max_align = call_align;
        let mut locals = Vec::with_capacity(func.slots.len());
        let mut reserve = |size: usize, align: usize| -> Result<FrameOffset> {
            // a zero-size slot still needs a (nonzero) frame offset
            let size = if size == 0 { 8 } else { size };
            used = used
                .checked_add(size)
                .and_then(|n| n.checked_next_multiple_of(align))
                .ok_or_else(too_large)?;
            let neg = -i32::try_from(used).map_err(|_| too_large())?;
            Ok(FrameOffset::new(neg))
        };
        for slot in &func.slots {
            let ty = slot.ty;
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
            debug_assert!(align.is_power_of_two());
            if align > MAX_LOCAL_ALIGN {
                return Err(diag(
                    &func.span,
                    &format!(
                        "requested alignment {align} of a local object exceeds maximum \
                         {MAX_LOCAL_ALIGN}"
                    ),
                ));
            }
            if align > frame_align {
                max_align = max_align.max(align);
                let off = rsp_used
                    .checked_next_multiple_of(align)
                    .ok_or_else(too_large)?;
                let disp = i32::try_from(off).map_err(|_| too_large())?;
                rsp_used = off.checked_add(size).ok_or_else(too_large)?;
                locals.push(LocalLoc::Rsp(OutgoingOffset::new(disp)));
            } else {
                locals.push(LocalLoc::Rbp(reserve(size, align)?));
            }
        }
        let stage = needs_stage.then(|| reserve(STAGE_BYTES, 8)).transpose()?;
        let sret_save = matches!(callee.ret(), RetLoc::AggMemory { .. })
            .then(|| reserve(8, 8))
            .transpose()?;
        let mut ret_bufs = HashMap::new();
        for &(dst, size, align) in agg_calls {
            let padded = size.checked_next_multiple_of(8).ok_or_else(too_large)?;
            let align = align.max(8);
            if align > MAX_LOCAL_ALIGN {
                return Err(diag(
                    &func.span,
                    &format!(
                        "requested alignment {align} of a return buffer exceeds maximum \
                         {MAX_LOCAL_ALIGN}"
                    ),
                ));
            }
            if align > frame_align {
                max_align = max_align.max(align);
                let off = rsp_used
                    .checked_next_multiple_of(align)
                    .ok_or_else(too_large)?;
                let disp = i32::try_from(off).map_err(|_| too_large())?;
                rsp_used = off.checked_add(padded).ok_or_else(too_large)?;
                ret_bufs.insert(dst, LocalLoc::Rsp(OutgoingOffset::new(disp)));
            } else {
                ret_bufs.insert(dst, LocalLoc::Rbp(reserve(padded, align)?));
            }
        }
        // Reserved after the return buffers: an over-aligned buffer may be
        // the only reason this frame realigns at all, and a dynamic frame
        // with any over-aligned rsp-relative storage (locals or return
        // buffers) saves the realigned stack pointer for the body.
        let realigned_base = (dynamic && max_align > frame_align)
            .then(|| reserve(8, 8))
            .transpose()?;
        let mut saved = Vec::new();
        for reg in callee_saved.iter() {
            if !SysV64::CALLEE_SAVED_GPRS.contains(reg) {
                return Err(diag(
                    &func.span,
                    "internal: caller-saved register in frame save set",
                ));
            }
            saved.push((reg, reserve(8, 8)?));
        }
        let uses_va_start = func
            .blocks
            .iter()
            .flat_map(|b| b.insts.iter())
            .any(|i| matches!(i.kind, InstKind::VaStart { .. }));
        let reg_save = if uses_va_start {
            used = used
                .checked_add(SysV64::REG_SAVE_AREA_SIZE as usize)
                .and_then(|n| n.checked_next_multiple_of(frame_align))
                .ok_or_else(too_large)?;
            Some(FrameOffset::new(
                -i32::try_from(used).map_err(|_| too_large())?,
            ))
        } else {
            None
        };

        let total = used.checked_add(rsp_used).ok_or_else(too_large)?;
        let aligned = total
            .checked_next_multiple_of(frame_align)
            .ok_or_else(too_large)?;
        let size = i32::try_from(aligned).map_err(|_| too_large())?;
        let alloc = NonZeroI32::new(size).map(FrameSize::new);
        let realign = (max_align > frame_align).then_some(-(max_align as i32));
        Ok(Self {
            spills,
            wide_base,
            saved,
            x87_scratch,
            locals,
            incoming_base,
            incoming,
            outgoing,
            alloc,
            stage,
            sret_save,
            ret_bufs,
            realign,
            realigned_base,
            reg_save,
            dynamic_bottom,
            dynamic_align: call_align as u32,
        })
    }

    pub fn dynamic_bottom(&self) -> i32 {
        self.dynamic_bottom
    }

    pub fn realigned_base(&self) -> Option<FrameOffset> {
        self.realigned_base
    }

    pub fn dynamic_align(&self) -> u32 {
        self.dynamic_align
    }

    /// The `k`th eightbyte of the aggregate staging area.
    fn stage(&self, k: usize) -> FrameOffset {
        let base = self
            .stage
            .expect("a frame passing aggregates in registers has a stage");
        FrameOffset::new(base.disp() + 8 * k as i32)
    }

    /// `[rbp + disp]` inside the register save area, `disp` bytes past its base.
    pub fn reg_save(&self, disp: i32) -> Option<FrameOffset> {
        let base = self.reg_save?.disp();
        debug_assert!((0..SysV64::REG_SAVE_AREA_SIZE as i32).contains(&disp));
        Some(FrameOffset::new(base + disp))
    }

    pub fn spill(&self, slot: SpillSlot) -> FrameOffset {
        let bytes = match slot {
            SpillSlot::Scalar(n) => {
                assert!(n < self.spills.scalar);
                (n + 1) * SPILL_WIDTH.bytes()
            }
            SpillSlot::Wide(n) => {
                assert!(n < self.spills.wide);
                self.wide_base + (n + 1) * 16
            }
        };
        FrameOffset::new(-(bytes as i32))
    }

    pub fn emit_prologue(&self, code: &mut Vec<MInst>) {
        code.extend([
            MInst::PushRbp,
            MInst::FrameEvent(FrameEvent::PushRbp),
            MInst::MovRbpRsp,
            MInst::FrameEvent(FrameEvent::EstablishRbp),
        ]);
        if let Some(size) = self.alloc_size() {
            code.push(MInst::SubRsp(size));
        }
        if let Some(mask) = self.realign_mask() {
            code.push(MInst::AndRsp(mask));
        }
        if let Some(off) = self.realigned_base {
            code.push(MInst::ReadRsp(Reg::R11));
            code.push(MInst::Store {
                addr: Mem::Frame(off),
                src: Reg::R11,
                width: ScalarWidth::B8,
            });
        }
        for &(reg, off) in &self.saved {
            code.push(MInst::Store { addr: Mem::Frame(off), src: reg, width: ScalarWidth::B8 });
            code.push(MInst::FrameEvent(FrameEvent::Save(reg, off)));
        }
    }

    pub fn emit_epilogue(&self, code: &mut Vec<MInst>) {
        code.push(MInst::FrameEvent(FrameEvent::BeginEpilogue));
        for &(reg, off) in self.saved.iter().rev() {
            code.push(MInst::Load { dst: reg, addr: Mem::Frame(off), mode: LoadMode::Qword });
            code.push(MInst::FrameEvent(FrameEvent::Restore(reg)));
        }
        code.extend([
            MInst::Leave,
            MInst::FrameEvent(FrameEvent::Leave),
            MInst::Ret,
            MInst::FrameEvent(FrameEvent::EndEpilogue),
        ]);
    }

    /// The x87 scratch slot, `byte` bytes in; only a function touching `f80`
    /// has one.
    pub fn x87_scratch(&self, byte: i32) -> Option<FrameOffset> {
        debug_assert!((0..16).contains(&byte));
        self.x87_scratch.map(|s| FrameOffset::new(s.disp() + byte))
    }

    /// A memory-passed `long double` parameter's 16-byte incoming slot.
    pub fn incoming_x87(&self, offset: u32) -> IncomingOffset {
        debug_assert!(
            offset + 16 <= self.incoming,
            "incoming x87 argument out of bounds"
        );
        IncomingOffset::new(self.incoming_base as i32 + offset as i32)
    }

    /// A memory-passed `long double` argument's 16-byte outgoing slot.
    pub fn outgoing_x87(&self, offset: u32) -> OutgoingOffset {
        debug_assert!(
            offset + 16 <= self.outgoing,
            "outgoing x87 argument out of bounds"
        );
        OutgoingOffset::new(offset as i32)
    }

    pub fn try_local(&self, slot: SlotId) -> Option<LocalLoc> {
        self.locals.get(slot.0 as usize).copied()
    }

    pub fn realign_mask(&self) -> Option<i32> {
        self.realign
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
    select_program_cfg(program, abi, &CodegenMode::virtual_cfg())
}

// How functions are code-generated. `Regalloc` implies the virtual CFG
// with linear-scan assignment finalized for this run; `VirtualCfg` is
// the stack-only virtual path. `pic` (`-fPIC`/`-fPIE`) switches global
// address materialization to GOT-relative form for preemptible symbols.
#[derive(Debug, Clone)]
pub struct CodegenMode {
    pub pic: bool,
    kind: CodegenKind,
}

#[derive(Debug, Clone)]
enum CodegenKind {
    VirtualCfg,
    Regalloc(super::regalloc::ScanOpts),
}

impl CodegenMode {
    pub fn virtual_cfg() -> Self {
        Self { pic: false, kind: CodegenKind::VirtualCfg }
    }

    pub fn regalloc(opts: super::regalloc::ScanOpts) -> Self {
        Self { pic: false, kind: CodegenKind::Regalloc(opts) }
    }
}

pub fn select_program_cfg<C: CallConv<Reg = Reg>>(
    program: &ir::Program,
    abi: &C,
    mode: &CodegenMode,
) -> Result<MProgram> {
    let mut funcs = program
        .funcs
        .iter()
        .map(|f| select_function(f, &program.decls, &program.globals, abi, mode))
        .collect::<Result<Vec<_>>>()?;
    let weak_undefined = collect_weak_undefined(program);
    let undef_visibility = collect_undef_visibility(program);
    let data = select_data(&program.decls, &program.globals);
    let aliases = collect_aliases(program, &mut funcs);
    let asm_fragments = super::asm::assemble_file(&program.file_asm)?;
    Ok(MProgram {
        funcs,
        data,
        aliases,
        asm_fragments,
        weak_undefined,
        undef_visibility,
    })
}

/// Like `select_program_cfg`, consuming `program` so initialized global chunks
/// move straight into `MProgram` without cloning.
pub fn select_program_owned<C: CallConv<Reg = Reg>>(
    mut program: ir::Program,
    abi: &C,
    mode: &CodegenMode,
) -> Result<MProgram> {
    let mut funcs = program
        .funcs
        .iter()
        .map(|f| select_function(f, &program.decls, &program.globals, abi, mode))
        .collect::<Result<Vec<_>>>()?;
    let weak_undefined = collect_weak_undefined(&program);
    let undef_visibility = collect_undef_visibility(&program);
    let data = select_data_owned(&program.decls, &mut program.globals);
    let aliases = collect_aliases(&program, &mut funcs);
    let asm_fragments = super::asm::assemble_file(&program.file_asm)?;
    Ok(MProgram {
        funcs,
        data,
        aliases,
        asm_fragments,
        weak_undefined,
        undef_visibility,
    })
}

fn collect_aliases(program: &ir::Program, code: &mut [MFunc]) -> Vec<super::machine::SymbolAlias> {
    use super::machine::SymbolAlias;
    use crate::types::{InlineKind, Linkage, Visibility};
    let funcs = program.decls.values().filter_map(|f| {
        Some(SymbolAlias {
            name: f.name.clone(),
            target: f.emission.alias.clone()?,
            linkage: f.linkage,
            weak: f.weak,
            visibility: f.visibility,
            function: true,
            ifunc: f.emission.ifunc,
            symver: false,
            weakref: f.emission.weakref,
        })
    });
    let objects = program.globals.values().filter_map(|g| {
        Some(SymbolAlias {
            name: g.name.clone(),
            target: g.emission.alias.clone()?,
            linkage: g.linkage,
            weak: g.weak,
            visibility: g.visibility,
            function: false,
            ifunc: false,
            symver: false,
            weakref: g.emission.weakref,
        })
    });
    let mut aliases: Vec<_> = funcs.chain(objects).collect();
    let version_sources = program
        .decls
        .values()
        .map(|f| (&f.name, &f.emission.symvers, f.weak, f.visibility, true))
        .chain(
            program
                .globals
                .values()
                .map(|g| (&g.name, &g.emission.symvers, g.weak, g.visibility, false)),
        );
    for (target, versions, weak, visibility, function) in version_sources {
        aliases.extend(versions.iter().map(|name| SymbolAlias {
            name: name.clone(),
            target: target.clone(),
            linkage: Linkage::External,
            weak,
            visibility,
            function,
            ifunc: false,
            symver: true,
            weakref: false,
        }));
    }

    // GCC binds direct calls to an exported inline definition locally in
    // position-independent code. Its address still names the public symbol.
    let candidates: HashSet<_> = program
        .funcs
        .iter()
        .map(|f| &program.decls[f.id])
        .filter(|d| {
            d.inline == InlineKind::ExternalDefinition
                && !d.weak
                && d.visibility == Visibility::Default
        })
        .map(|d| d.name.as_str())
        .collect();
    if candidates.is_empty() {
        return aliases;
    }
    let mut seen = HashSet::new();
    for inst in code.iter_mut().flat_map(|f| &mut f.insts) {
        if let MInst::Call { callee } = inst
            && let Some(&name) = candidates.get(callee.as_str())
        {
            callee.push_str(".localalias");
            if seen.insert(name) {
                aliases.push(SymbolAlias {
                    name: callee.clone(),
                    target: name.to_owned(),
                    linkage: Linkage::Internal,
                    weak: false,
                    visibility: Visibility::Default,
                    function: true,
                    ifunc: false,
                    symver: false,
                    weakref: false,
                });
            }
        }
    }
    aliases
}

// Non-default visibilities of undefined external declarations (defined
// symbols carry their visibility on `MFunc`/`EncodedData`).
fn collect_undef_visibility(program: &ir::Program) -> Vec<(String, crate::types::Visibility)> {
    let defined_funcs: std::collections::HashSet<_> = program.funcs.iter().map(|f| f.id).collect();
    let mut undef: Vec<(String, crate::types::Visibility)> = program
        .decls
        .iter()
        .filter(|(id, decl)| {
            decl.visibility != crate::types::Visibility::Default && !defined_funcs.contains(id)
        })
        .map(|(_, decl)| (decl.name.clone(), decl.visibility))
        .collect();
    undef.extend(
        program
            .globals
            .iter()
            .filter(|(_, g)| g.visibility != crate::types::Visibility::Default && g.init.is_none())
            .map(|(_, g)| (g.name.clone(), g.visibility)),
    );
    undef
}

// Undefined weak names: weak declarations with no definition here
// (a defined weak symbol is in `funcs`/`data` instead).
fn collect_weak_undefined(program: &ir::Program) -> Vec<String> {
    let defined_funcs: std::collections::HashSet<_> = program.funcs.iter().map(|f| f.id).collect();
    let mut weak_undefined: Vec<String> = program
        .decls
        .iter()
        .filter(|(id, decl)| decl.weak && !defined_funcs.contains(id))
        .map(|(_, decl)| decl.name.clone())
        .collect();
    weak_undefined.extend(
        program
            .globals
            .iter()
            .filter(|(_, g)| g.weak && g.init.is_none())
            .map(|(_, g)| g.name.clone()),
    );
    weak_undefined
}

fn select_one_data(
    g: &GlobalDecl,
    init: GlobalInit,
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
) -> EncodedData {
    let (section, chunks, relocs) = match init {
        GlobalInit::Common => (
            DataSection::Common { tls: g.thread_local },
            Vec::new(),
            Vec::new(),
        ),
        GlobalInit::Zero if g.thread_local => (DataSection::Tbss, Vec::new(), Vec::new()),
        GlobalInit::Zero if g.readonly => (
            DataSection::Rodata,
            vec![DataChunk::Zero(g.size)],
            Vec::new(),
        ),
        GlobalInit::Zero => (DataSection::Bss, Vec::new(), Vec::new()),
        GlobalInit::Data { chunks, relocs } => {
            let mut has_dynamic_relocs = false;
            let relocs: Vec<DataRelocRecord> = relocs
                .iter()
                .map(|r| {
                    let target = match r.target {
                        crate::types::RelocTarget::Global(_)
                        | crate::types::RelocTarget::Func(_) => {
                            has_dynamic_relocs = true;
                            DataRelocTarget::Symbol(
                                r.target
                                    .symbol(decls, globals)
                                    .expect("verified relocation target")
                                    .to_owned(),
                            )
                        }
                        crate::types::RelocTarget::Label(func, label) => {
                            has_dynamic_relocs = true;
                            DataRelocTarget::Label { func_name: decls[func].name.clone(), label }
                        }
                        crate::types::RelocTarget::LabelDiff { func, lhs, rhs, width } => {
                            DataRelocTarget::LabelDiff {
                                func_name: decls[func].name.clone(),
                                lhs,
                                rhs,
                                width,
                            }
                        }
                    };
                    DataRelocRecord { offset: r.offset, target, addend: r.addend }
                })
                .collect();
            // PIE links reject dynamic relocations in non-writable `.rodata`;
            // TLS objects always live in `.tdata` even when `const`.
            let section = if g.thread_local {
                DataSection::Tdata
            } else if g.readonly && !has_dynamic_relocs {
                DataSection::Rodata
            } else {
                DataSection::Data
            };
            (section, chunks, relocs)
        }
    };
    EncodedData {
        name: g.name.clone(),
        linkage: g.linkage,
        weak: g.weak,
        visibility: g.visibility,
        emission: g.emission.clone(),
        section,
        align: g.align,
        size: g.size,
        chunks,
        relocs,
    }
}

fn select_data(
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
) -> Vec<EncodedData> {
    globals
        .iter()
        .filter_map(|(_, g)| {
            let init = g.init.clone()?;
            Some(select_one_data(g, init, decls, globals))
        })
        .collect()
}

fn select_data_owned(
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &mut IdTable<GlobalId, GlobalDecl>,
) -> Vec<EncodedData> {
    // Take each global's initializer out first so `globals` can be borrowed
    // immutably to resolve relocation target names without cloning chunks.
    let inits: Vec<Option<GlobalInit>> = globals.iter_mut().map(|(_, g)| g.init.take()).collect();
    globals
        .iter()
        .zip(inits)
        .filter_map(|((_, g), init)| Some(select_one_data(g, init?, decls, globals)))
        .collect()
}

fn select_function<C: CallConv<Reg = Reg>>(
    func: &ir::Function,
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
    abi: &C,
    mode: &CodegenMode,
) -> Result<MFunc> {
    let decl = decls.get(func.id).ok_or_else(|| {
        diag(
            &func.span,
            "internal: function references nonexistent declaration",
        )
    })?;
    // Every function goes through the virtual CFG. A returns_twice
    // caller goes stack-only (no allocation, no slot sharing -- see
    // plan_value_homes) so its second return cannot read a home
    // another value overwrote across the setjmp edge.
    if vcfg_eligible(func, decl) {
        if let Some(vfunc) = select_vcfg(func) {
            let returns_twice = func.calls_returns_twice(decls);
            let folds = plan_folds(&vfunc, None);
            let alloc = match &mode.kind {
                CodegenKind::Regalloc(opts) if !returns_twice => {
                    let mut opts = opts.clone();
                    opts.folds = folds.clone();
                    if let Ok(plan) = abi.classify(&decl.sig) {
                        opts.precolored = precolored_slots(&vfunc, &plan)
                            .into_iter()
                            .map(|(slot, loc, _)| (slot, loc))
                            .collect();
                    }
                    Some(super::regalloc::linear_scan(&vfunc, &opts))
                }
                _ => None,
            };
            return select_function_vcfg(
                func, &vfunc, decl, decls, globals, abi, alloc, folds, mode.pic,
            );
        }
    }
    return Err(diag(
        &func.span,
        &format!(
            "function `{}` is not eligible for the virtual CFG",
            decl.name
        ),
    ));
}

type SwitchCase<E> = (i64, i64, E);

enum SwitchPlan<'a, E> {
    Linear(&'a [&'a SwitchCase<E>]),
    Pivot { case: &'a SwitchCase<E>, left: Box<Self>, right: Box<Self> },
    Split { boundary: i64, left: Box<Self>, right: Box<Self> },
    Table { cases: &'a [&'a SwitchCase<E>], len: usize },
}

const LINEAR_SWITCH_CASES: usize = 3;
const MIN_TABLE_CASES: usize = 5;
const MAX_TABLE_ENTRIES: i128 = 4096;
const MAX_CLUSTER_GAP: i128 = 8;

// Wide keys make even the full signed or unsigned 64-bit domain safe to count.
fn switch_key(value: i64, signed: bool) -> i128 {
    if signed {
        value as i128
    } else {
        (value as u64) as i128
    }
}

fn binary_switch<'a, E>(cases: &'a [&SwitchCase<E>]) -> SwitchPlan<'a, E> {
    if cases.len() <= 1 {
        return SwitchPlan::Linear(cases);
    }
    let middle = cases.len() / 2;
    SwitchPlan::Pivot {
        case: cases[middle],
        left: Box::new(binary_switch(&cases[..middle])),
        right: Box::new(binary_switch(&cases[middle + 1..])),
    }
}

// Cases are sorted in the discriminant's order for switches larger than the
// linear cutoff. A cluster covers at least five arms and 40% of its span.
// Limit the span and break at wide holes so sparse outliers cost comparisons.
fn plan_switch<'a, E>(cases: &'a [&SwitchCase<E>], signed: bool) -> SwitchPlan<'a, E> {
    if cases.len() <= LINEAR_SWITCH_CASES {
        return SwitchPlan::Linear(cases);
    }
    let key = |value| switch_key(value, signed);
    let mut clusters = Vec::new();
    let mut start = 0;
    while start < cases.len() {
        let min = key(cases[start].0);
        let mut end = start;
        let mut covered = 0;
        let mut best = None;
        while let Some(&&(lo, hi, _)) = cases.get(end) {
            let len = key(hi) - min + 1;
            if len > MAX_TABLE_ENTRIES
                || (end > start && key(lo) - key(cases[end - 1].1) - 1 > MAX_CLUSTER_GAP)
            {
                break;
            }
            end += 1;
            covered += key(hi) - key(lo) + 1;
            if end - start >= MIN_TABLE_CASES && covered * 5 >= len * 2 {
                best = Some((end, len as usize));
            }
        }
        if let Some((end, len)) = best {
            clusters.push((start, end, len));
            start = end;
        } else {
            start += 1;
        }
    }
    clustered_switch(cases, 0, &clusters)
}

fn clustered_switch<'a, E>(
    cases: &'a [&SwitchCase<E>],
    offset: usize,
    clusters: &[(usize, usize, usize)],
) -> SwitchPlan<'a, E> {
    if clusters.is_empty() {
        return binary_switch(cases);
    }
    let mid = clusters.len() / 2;
    let (start, end, len) = clusters[mid];
    let (start, end) = (start - offset, end - offset);
    let mut plan = SwitchPlan::Table { cases: &cases[start..end], len };
    if end < cases.len() {
        plan = SwitchPlan::Split {
            boundary: cases[end].0,
            left: Box::new(plan),
            right: Box::new(clustered_switch(
                &cases[end..],
                offset + end,
                &clusters[mid + 1..],
            )),
        };
    }
    if start > 0 {
        plan = SwitchPlan::Split {
            boundary: cases[start].0,
            left: Box::new(clustered_switch(&cases[..start], offset, &clusters[..mid])),
            right: Box::new(plan),
        };
    }
    plan
}

// Share the strategy and fixed-register templates across the two selectors.
fn emit_switch<E>(
    cases: &[SwitchCase<E>],
    default: &E,
    signed: bool,
    // yields the register holding the scrutinee (rax when staged there)
    load: impl Fn(&mut Vec<MInst>) -> Result<Reg>,
    label: impl Fn() -> LabelId,
    edge: impl Fn(&E) -> LabelId,
    code: &mut Vec<MInst>,
) -> Result<()> {
    let mut ordered: Vec<_> = cases.iter().collect();
    if ordered.len() > LINEAR_SWITCH_CASES {
        ordered.sort_by_key(|c| switch_key(c.0, signed));
    }
    let plan = plan_switch(&ordered, signed);
    let needs_miss_label = matches!(plan, SwitchPlan::Pivot { .. });
    let miss = if needs_miss_label {
        label()
    } else {
        edge(default)
    };
    let cc = if signed { Cc::L } else { Cc::B };
    emit_switch_plan(&plan, cc, &load, &label, &edge, miss, code)?;
    if needs_miss_label {
        code.push(MInst::Label(miss));
        code.push(MInst::Jmp(edge(default)));
    }
    Ok(())
}

fn emit_switch_plan<E>(
    plan: &SwitchPlan<'_, E>,
    below: Cc,
    load: &impl Fn(&mut Vec<MInst>) -> Result<Reg>,
    label: &impl Fn() -> LabelId,
    edge: &impl Fn(&E) -> LabelId,
    miss: LabelId,
    code: &mut Vec<MInst>,
) -> Result<()> {
    // `op reg, value`, through rcx when the value is no sign-extended imm32
    let alu_imm = |op, reg, value: i64, code: &mut Vec<MInst>| match i32::try_from(value) {
        Ok(imm) => code.push(MInst::AluImm { op, dst: reg, imm }),
        Err(_) => {
            code.push(MInst::MovImm { dst: Reg::Rcx, imm: value });
            code.push(MInst::Alu { op, dst: reg, src: Reg::Rcx });
        }
    };
    let compare = |value, code: &mut Vec<MInst>| -> Result<Reg> {
        let scrut = load(code)?;
        alu_imm(AluOp::Cmp, scrut, value, code);
        Ok(scrut)
    };
    // jump to `target` when the scrutinee in `scrut` is within `lo..=hi`;
    // a single value reuses the flags of the preceding `compare(lo)`
    let hit = |scrut: Reg, lo: i64, hi: i64, target, code: &mut Vec<MInst>| {
        let cc = if lo == hi {
            Cc::E
        } else {
            // (scrut - lo) mod 2^64 <= hi - lo, compared as unsigned.
            if scrut != Reg::Rax {
                code.push(MInst::MovRR { dst: Reg::Rax, src: scrut });
            }
            alu_imm(AluOp::Sub, Reg::Rax, lo, code);
            alu_imm(AluOp::Cmp, Reg::Rax, hi.wrapping_sub(lo), code);
            Cc::Be
        };
        code.push(MInst::JmpCc { cc, target: edge(target) });
    };
    let branch = |boundary, case_hi, left, right, code: &mut Vec<MInst>| {
        let left_label = label();
        let scrut = compare(boundary, code)?;
        code.push(MInst::JmpCc { cc: below, target: left_label });
        if let Some((hi, target)) = case_hi {
            hit(scrut, boundary, hi, target, code);
        }
        emit_switch_plan(right, below, load, label, edge, miss, code)?;
        code.push(MInst::Label(left_label));
        emit_switch_plan(left, below, load, label, edge, miss, code)
    };
    match plan {
        SwitchPlan::Linear(cases) => {
            for &&(lo, hi, ref target) in *cases {
                let scrut = if lo == hi {
                    compare(lo, code)?
                } else {
                    load(code)?
                };
                hit(scrut, lo, hi, target, code);
            }
            code.push(MInst::Jmp(miss));
            Ok(())
        }
        SwitchPlan::Pivot { case: (lo, hi, target), left, right } => {
            branch(*lo, Some((*hi, target)), left, right, code)
        }
        SwitchPlan::Split { boundary, left, right } => branch(*boundary, None, left, right, code),
        SwitchPlan::Table { cases, len } => {
            emit_switch_table(cases, *len, load, label(), edge, miss, code)
        }
    }
}

fn emit_switch_table<E>(
    cases: &[&SwitchCase<E>],
    len: usize,
    load: &impl Fn(&mut Vec<MInst>) -> Result<Reg>,
    label: LabelId,
    edge: &impl Fn(&E) -> LabelId,
    miss: LabelId,
    code: &mut Vec<MInst>,
) -> Result<()> {
    let min = cases[0].0;
    let scrut = load(code)?;
    if scrut != Reg::Rax {
        code.push(MInst::MovRR { dst: Reg::Rax, src: scrut });
    }
    if let Ok(imm) = i32::try_from(min) {
        if imm != 0 {
            code.push(MInst::AluImm { op: AluOp::Sub, dst: Reg::Rax, imm });
        }
    } else {
        code.push(MInst::MovImm { dst: Reg::Rcx, imm: min });
        code.push(MInst::Alu { op: AluOp::Sub, dst: Reg::Rax, src: Reg::Rcx });
    }
    code.push(MInst::AluImm { op: AluOp::Cmp, dst: Reg::Rax, imm: len as i32 - 1 });
    code.push(MInst::JmpCc { cc: Cc::A, target: miss });

    let mut targets = vec![miss; len];
    for &&(lo, hi, ref target) in cases {
        let first = lo.wrapping_sub(min) as usize;
        let last = hi.wrapping_sub(min) as usize;
        targets[first..=last].fill(edge(target));
    }
    code.push(MInst::LeaJumpTable { dst: Reg::Rcx, label, targets });
    code.push(MInst::Load {
        dst: Reg::Rax,
        addr: Mem::Indexed {
            base: AddrBase::Reg(Reg::Rcx),
            index: Reg::Rax,
            scale: Scale::Four,
            disp: 0,
        },
        mode: LoadMode::from_width(ScalarWidth::B4, Extend::Sign),
    });
    code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rax, src: Reg::Rcx });
    code.push(MInst::JmpIndirect { target: Reg::Rax });
    Ok(())
}

// ----- virtual-CFG selection (R3a, integer slice) ----------------------
//
// The block IR's integer slice lowers one-to-one into the virtual CFG:
// integer arithmetic/compare/convert, slot and pointer loads/stores,
// address materialization, branches, switches and integer returns.
// Anything else (calls, x87, varargs) keeps the legacy
// selector below, function by function.

fn vcfg_int_ty(ty: Type) -> bool {
    matches!(ty, Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::Ptr)
}

// A scalar type the virtual slice carries: integer/pointer, i128, f32/f64, or
// f80 (x87 and i128 values live in wide homes).
fn vcfg_scalar_ty(ty: Type) -> bool {
    vcfg_int_ty(ty)
        || matches!(
            ty,
            Type::I128 | Type::F32 | Type::F64 | Type::F80 | Type::F128 | Type::F16
        )
}

// Register classes by defining instruction result type: f32/f64 are XMM,
// f80 is x87, i128 is wide GPR-pair, everything else is a GPR.
fn class_of(ty: Type) -> VClass {
    match ty {
        Type::F32 | Type::F64 | Type::F128 | Type::F16 => VClass::Xmm,
        Type::F80 => VClass::X87,
        Type::I128 => VClass::I128,
        _ => VClass::Gpr,
    }
}

fn vclasses(func: &ir::Function) -> HashMap<RegId, VClass> {
    let mut classes = HashMap::new();
    for block in &func.blocks {
        for param in &block.params {
            classes.insert(param.reg, class_of(param.ty));
        }
    }
    for inst in func.blocks.iter().flat_map(|block| &block.insts) {
        if let (Some(dst), Some(ty)) = (inst.dst(), inst.kind.dst_type()) {
            let class = class_of(ty);
            classes.insert(dst, class);
        }
    }
    classes
}

fn voperand(value: &Value, classes: &HashMap<RegId, VClass>) -> Option<VOperand> {
    match *value {
        Value::Const(c) => Some(VOperand::Const(c)),
        Value::I128Const(c) => Some(VOperand::I128Const(c)),
        Value::FConst(x) => Some(VOperand::FConst(x)),
        Value::F80Const(x) => Some(VOperand::F80Const(x)),
        Value::F128Const(b) => Some(VOperand::F128Const(b)),
        Value::Reg(reg) => Some(VOperand::Reg(VReg {
            idx: reg.0,
            class: classes.get(&reg).copied().unwrap_or(VClass::Gpr),
        })),
    }
}

fn vdst(reg: RegId, classes: &HashMap<RegId, VClass>) -> VReg {
    VReg {
        idx: reg.0,
        class: classes.get(&reg).copied().unwrap_or(VClass::Gpr),
    }
}

fn vcfg_supported_inst(kind: &InstKind) -> bool {
    match kind {
        InstKind::Inline { .. } | InstKind::Allocation { .. } => false,
        InstKind::IBin { ty: Type::I128, op, .. } => !matches!(
            op,
            IBinOp::SDiv | IBinOp::UDiv | IBinOp::SRem | IBinOp::URem
        ),
        InstKind::IBin { ty, .. } => vcfg_int_ty(*ty),
        InstKind::ICmp { ty, .. } => vcfg_int_ty(*ty) || *ty == Type::I128,
        InstKind::Convert { kind, .. } => {
            let (from, to) = kind.float_sides();
            [from, to]
                .iter()
                .all(|side| side.is_none_or(|ty| vcfg_scalar_ty(ty)))
        }
        InstKind::Load { ty, .. }
        | InstKind::Store { ty, .. }
        | InstKind::LoadPtr { ty, .. }
        | InstKind::StorePtr { ty, .. } => vcfg_scalar_ty(*ty),
        InstKind::FBin { ty, .. } | InstKind::FCmp { ty, .. } | InstKind::FNeg { ty, .. } => {
            matches!(*ty, Type::F32 | Type::F64 | Type::F80)
        }
        InstKind::SlotAddr { .. }
        | InstKind::FuncAddr { .. }
        | InstKind::BlockAddr { .. }
        | InstKind::FrameAddr { .. }
        | InstKind::GlobalAddr { .. }
        | InstKind::Copy { .. }
        | InstKind::Trap
        | InstKind::InlineAsm { .. } => true,
        // Scalar and aggregate callees alike: marshalling goes through the
        // same TransportPlan (stage/outgoing) whatever the argument kinds.
        InstKind::Call { .. } => true,
        InstKind::VaStart { .. } | InstKind::VaArg { .. } => true,
        InstKind::AtomicLoad { ty, .. }
        | InstKind::AtomicStore { ty, .. }
        | InstKind::AtomicXchg { ty, .. }
        | InstKind::AtomicCmpXchg { ty, .. }
        | InstKind::AtomicRmw { ty, .. } => vcfg_int_ty(*ty),
        InstKind::SpeculationBarrier
        | InstKind::AtomicFence { .. }
        | InstKind::Alloca { .. }
        | InstKind::StackSave { .. }
        | InstKind::StackRestore { .. } => true,
    }
}

// Whether the whole function stays inside the virtual slice: supported
// instructions only, and Ret/Br/CondBr/Switch terminators only. Signature
// shapes (aggregates, variadic) are the prologue/ret templates' business,
// exactly as on the legacy path.
pub(super) fn vcfg_eligible(func: &ir::Function, _decl: &FuncDecl) -> bool {
    let classes = vclasses(func);
    func.blocks.iter().all(|block| {
        let insts_ok = block.insts.iter().all(|inst| {
            vcfg_supported_inst(&inst.kind)
                && inst
                    .kind
                    .uses()
                    .all(|value| voperand(value, &classes).is_some())
        });
        let term_ok = matches!(
            &block.term,
            Terminator::Ret(_)
                | Terminator::Unreachable
                | Terminator::Br(_)
                | Terminator::CondBr { .. }
                | Terminator::Switch { .. }
                | Terminator::IndirectBr { .. }
                | Terminator::AsmGoto { .. }
        ) && block
            .term
            .uses()
            .all(|value| voperand(value, &classes).is_some());
        insts_ok && term_ok
    })
}

// Lower one eligible function into the virtual CFG, mirroring the block
// IR instruction for instruction. Returns `None` defensively if anything
// unexpected survives the eligibility check (the caller then falls back).
pub(super) fn select_vcfg(func: &ir::Function) -> Option<VFunc> {
    let classes = vclasses(func);
    let mut blocks = Vec::with_capacity(func.blocks.len());
    for block in &func.blocks {
        let mut insts = Vec::with_capacity(block.insts.len());
        for inst in &block.insts {
            if !vcfg_supported_inst(&inst.kind) {
                return None;
            }
            let operand = |value: &Value| voperand(value, &classes);
            let kind = match &inst.kind {
                InstKind::Inline { .. } | InstKind::Allocation { .. } => return None,
                InstKind::IBin { dst, op, lhs, rhs, ty, flags } => VInstKind::IBin {
                    dst: vdst(*dst, &classes),
                    op: *op,
                    lhs: operand(lhs)?,
                    rhs: operand(rhs)?,
                    ty: *ty,
                    flags: *flags,
                },
                InstKind::ICmp { dst, pred, lhs, rhs, ty } => VInstKind::ICmp {
                    dst: vdst(*dst, &classes),
                    pred: *pred,
                    lhs: operand(lhs)?,
                    rhs: operand(rhs)?,
                    ty: *ty,
                },
                InstKind::Convert { dst, kind, val } => VInstKind::Convert {
                    dst: vdst(*dst, &classes),
                    kind: *kind,
                    val: operand(val)?,
                },
                InstKind::Load { dst, slot, ty, signed } => VInstKind::Load {
                    dst: vdst(*dst, &classes),
                    slot: *slot,
                    ty: *ty,
                    signed: *signed,
                },
                InstKind::Store { slot, val, ty } => {
                    VInstKind::Store { slot: *slot, val: operand(val)?, ty: *ty }
                }
                InstKind::SlotAddr { dst, slot } => {
                    VInstKind::SlotAddr { dst: vdst(*dst, &classes), slot: *slot }
                }
                InstKind::FrameAddr { dst } => VInstKind::FrameAddr { dst: vdst(*dst, &classes) },
                InstKind::FuncAddr { dst, func: callee } => {
                    VInstKind::FuncAddr { dst: vdst(*dst, &classes), func: *callee }
                }
                InstKind::BlockAddr { dst, block } => {
                    VInstKind::BlockAddr { dst: vdst(*dst, &classes), block: *block }
                }
                InstKind::GlobalAddr { dst, global } => {
                    VInstKind::GlobalAddr { dst: vdst(*dst, &classes), global: *global }
                }
                InstKind::LoadPtr { dst, addr, ty, signed, .. } => VInstKind::LoadPtr {
                    dst: vdst(*dst, &classes),
                    addr: operand(addr)?,
                    ty: *ty,
                    signed: *signed,
                },
                InstKind::StorePtr { addr, val, ty, .. } => {
                    VInstKind::StorePtr { addr: operand(addr)?, val: operand(val)?, ty: *ty }
                }
                InstKind::FBin { dst, op, lhs, rhs, ty, mode } => VInstKind::FBin {
                    dst: vdst(*dst, &classes),
                    op: *op,
                    lhs: operand(lhs)?,
                    rhs: operand(rhs)?,
                    ty: *ty,
                    mode: *mode,
                },
                InstKind::FCmp { dst, pred, lhs, rhs, ty, mode } => VInstKind::FCmp {
                    dst: vdst(*dst, &classes),
                    pred: *pred,
                    lhs: operand(lhs)?,
                    rhs: operand(rhs)?,
                    ty: *ty,
                    mode: *mode,
                },
                InstKind::FNeg { dst, val, ty, mode } => VInstKind::FNeg {
                    dst: vdst(*dst, &classes),
                    val: operand(val)?,
                    ty: *ty,
                    mode: *mode,
                },
                InstKind::Copy { dst, src, size } => {
                    VInstKind::Copy { dst: operand(dst)?, src: operand(src)?, size: *size }
                }
                InstKind::Call { dst, callee, args, varargs, forward_varargs: false } => {
                    VInstKind::Call {
                        dst: dst.map(|reg| vdst(reg, &classes)),
                        callee: match callee {
                            Callee::Direct(id, sig) | Callee::Symbol(id, sig) => {
                                VCalflee::Direct(*id, sig.clone())
                            }
                            Callee::Indirect { ptr, sig } => {
                                VCalflee::Indirect { ptr: operand(ptr)?, sig: sig.clone() }
                            }
                        },
                        args: args
                            .iter()
                            .map(|arg| operand(arg))
                            .collect::<Option<Vec<_>>>()?,
                        varargs: varargs.clone(),
                    }
                }
                InstKind::Call { forward_varargs: true, .. } => return None,
                InstKind::VaStart { ap } => VInstKind::VaStart { ap: operand(ap)? },
                InstKind::VaArg { dst, ap, param } => {
                    VInstKind::VaArg { dst: vdst(*dst, &classes), ap: operand(ap)?, param: *param }
                }
                InstKind::Trap => VInstKind::Trap,
                InstKind::InlineAsm { asm, args } => VInstKind::InlineAsm {
                    asm: asm.clone(),
                    args: args
                        .iter()
                        .map(|arg| operand(arg))
                        .collect::<Option<Vec<_>>>()?,
                },
                InstKind::AtomicLoad { dst, addr, ty, signed, order } => VInstKind::AtomicLoad {
                    dst: vdst(*dst, &classes),
                    addr: operand(addr)?,
                    ty: *ty,
                    signed: *signed,
                    order: *order,
                },
                InstKind::AtomicStore { addr, val, ty, order } => VInstKind::AtomicStore {
                    addr: operand(addr)?,
                    val: operand(val)?,
                    ty: *ty,
                    order: *order,
                },
                InstKind::AtomicXchg { dst, addr, val, ty, signed, order } => {
                    VInstKind::AtomicXchg {
                        dst: vdst(*dst, &classes),
                        addr: operand(addr)?,
                        val: operand(val)?,
                        ty: *ty,
                        signed: *signed,
                        order: *order,
                    }
                }
                InstKind::AtomicCmpXchg {
                    dst,
                    addr,
                    expected,
                    desired,
                    ty,
                    signed,
                    success,
                    failure,
                } => VInstKind::AtomicCmpXchg {
                    dst: vdst(*dst, &classes),
                    addr: operand(addr)?,
                    expected: operand(expected)?,
                    desired: operand(desired)?,
                    ty: *ty,
                    signed: *signed,
                    success: *success,
                    failure: *failure,
                },
                InstKind::AtomicRmw { dst, op, addr, val, ty, signed, order } => {
                    VInstKind::AtomicRmw {
                        dst: dst.map(|reg| vdst(reg, &classes)),
                        op: *op,
                        addr: operand(addr)?,
                        val: operand(val)?,
                        ty: *ty,
                        signed: *signed,
                        order: *order,
                    }
                }
                InstKind::SpeculationBarrier => VInstKind::SpeculationBarrier,
                InstKind::AtomicFence { order, signal } => {
                    VInstKind::AtomicFence { order: *order, signal: *signal }
                }
                InstKind::Alloca { dst, size, align } => VInstKind::Alloca {
                    dst: vdst(*dst, &classes),
                    size: operand(size)?,
                    align: *align,
                },
                InstKind::StackSave { dst } => VInstKind::StackSave { dst: vdst(*dst, &classes) },
                InstKind::StackRestore { val } => VInstKind::StackRestore { val: operand(val)? },
            };
            insts.push(VInst { kind, span: inst.span.clone() });
        }
        let vedge = |edge: &BlockCall| -> Option<VEdge> {
            Some(VEdge {
                block: edge.block,
                args: edge
                    .args
                    .iter()
                    .map(|arg| voperand(arg, &classes))
                    .collect::<Option<Vec<_>>>()?,
            })
        };
        let term = match &block.term {
            Terminator::Unreachable => VTerm::Unreachable,
            Terminator::Ret(v) => VTerm::Ret(match v {
                None => None,
                Some(value) => Some(voperand(value, &classes)?),
            }),
            Terminator::Br(edge) => VTerm::Br(vedge(edge)?),
            Terminator::CondBr { cond, then_bb, else_bb } => VTerm::CondBr {
                cond: voperand(cond, &classes)?,
                then_bb: vedge(then_bb)?,
                else_bb: vedge(else_bb)?,
            },
            Terminator::Switch { scrut, ty, signed, cases, default } => VTerm::Switch {
                scrut: voperand(scrut, &classes)?,
                ty: *ty,
                signed: *signed,
                cases: cases
                    .iter()
                    .map(|(lo, hi, edge)| Some((*lo, *hi, vedge(edge)?)))
                    .collect::<Option<Vec<_>>>()?,
                default: vedge(default)?,
            },
            Terminator::IndirectBr { target, targets } => VTerm::IndirectBr {
                target: voperand(target, &classes)?,
                targets: targets.iter().map(vedge).collect::<Option<Vec<_>>>()?,
            },
            Terminator::AsmGoto { asm, args, fallthrough, targets, span } => VTerm::AsmGoto {
                asm: asm.clone(),
                args: args
                    .iter()
                    .map(|a| voperand(a, &classes))
                    .collect::<Option<Vec<_>>>()?,
                fallthrough: vedge(fallthrough)?,
                targets: targets.iter().map(vedge).collect::<Option<Vec<_>>>()?,
                span: span.clone(),
            },
        };
        blocks.push(super::regalloc::VBlock {
            id: block.id,
            params: block.params.clone(),
            insts,
            term,
        });
    }
    Some(VFunc {
        id: func.id,
        locals: func.slots.clone(),
        blocks,
        span: func.span.clone(),
    })
}

// A compare fused into its block's CondBr (I7a): the compare is the
// block's last instruction and feeds only the branch.
enum FusedCmp {
    Int { pred: IPred, lhs: VOperand, rhs: VOperand },
    Float { pred: FPred, lhs: VOperand, rhs: VOperand, ty: Type },
}

fn inv_cc(cc: Cc) -> Cc {
    match cc {
        Cc::E => Cc::Ne,
        Cc::Ne => Cc::E,
        Cc::L => Cc::Ge,
        Cc::Ge => Cc::L,
        Cc::Le => Cc::G,
        Cc::G => Cc::Le,
        Cc::B => Cc::Ae,
        Cc::Ae => Cc::B,
        Cc::Be => Cc::A,
        Cc::A => Cc::Be,
        Cc::P => Cc::Np,
        Cc::Np => Cc::P,
    }
}

// Stack-only assignment for the virtual CFG: every virtual register's
// home is a (shared) spill slot planned over the block IR, and each
// virtual instruction expands through the fixed scratch registers rax/rcx
// (rdx for division), storing its result home. This produces the same
// code shape as the legacy selector while travelling through the new
// representation; homes and the frame layout are the legacy ones.
// Plan I7c address folds over one virtual function: same-block
// single-use address computations (slot+const, base+const,
// base+index*scale) become memory operands of their sole consumer;
// adds consumed as values become LEAs. Returns (load folds, lea folds,
// insts made dead by folding).
fn plan_folds(
    vfunc: &VFunc,
    homes: Option<&HashMap<RegId, SpillSlot>>,
) -> super::regalloc::FoldPlan {
    use std::collections::HashSet;
    let mut defs: HashMap<(usize, VReg), usize> = HashMap::new();
    let mut uses: HashMap<VReg, usize> = HashMap::new();
    for (bi, block) in vfunc.blocks.iter().enumerate() {
        for (ii, inst) in block.insts.iter().enumerate() {
            if let Some(dst) = inst.dst() {
                defs.insert((bi, dst), ii);
            }
            for op in inst.uses() {
                if let Some(r) = op.reg() {
                    *uses.entry(r).or_insert(0) += 1;
                }
            }
        }
        for op in block.term.uses() {
            if let Some(r) = op.reg() {
                *uses.entry(r).or_insert(0) += 1;
            }
        }
    }
    let single_use = |reg: VReg| uses.get(&reg).copied().unwrap_or(0) == 1;
    // Stack-only slot sharing ends a value's home at its last unfolder
    // use; a fold reads operands later, so reject folds where an
    // intervening definition reuses the operand's home slot. (Allocated
    // mode needs no check: intervals were extended to the fold point.)
    let fold_clobbered = |bi: usize, reg: VReg, from: usize, to: usize| -> bool {
        let Some(homes) = homes else { return false };
        let Some(home) = homes.get(&RegId::from(reg)) else {
            return false;
        };
        vfunc.blocks[bi].insts[from + 1..to]
            .iter()
            .filter_map(|inst| inst.dst())
            .any(|dst| homes.get(&RegId::from(dst)) == Some(home))
    };
    // The last use of `reg` strictly before inst `before` in its block
    // (the folded-away use), or its definition index if none.
    let orig_last_use = |bi: usize, reg: VReg, before: usize| -> usize {
        let mut last = defs.get(&(bi, reg)).copied().unwrap_or(0);
        for (ii, inst) in vfunc.blocks[bi].insts.iter().enumerate().take(before) {
            if inst.uses().any(|op| op.reg() == Some(reg)) {
                last = ii;
            }
        }
        last
    };
    let local_at = |slot: SlotId, add: i32| -> Option<FoldedAddr> {
        Some(FoldedAddr::Slot { slot, disp: add })
    };
    // Try to read `inst` (at bi,ii) as an address computation; on success
    // also returns insts it consumes (itself last).
    fn try_addr(
        vfunc: &VFunc,
        defs: &HashMap<(usize, VReg), usize>,
        uses: &HashMap<VReg, usize>,
        local_at: &dyn Fn(SlotId, i32) -> Option<FoldedAddr>,
        bi: usize,
        reg: VReg,
        allow_multi_dst: bool,
    ) -> Option<(FoldedAddr, Vec<(usize, usize)>)> {
        if !allow_multi_dst && uses.get(&reg).copied().unwrap_or(0) != 1 {
            return None;
        }
        let ii = *defs.get(&(bi, reg))?;
        let inst = &vfunc.blocks[bi].insts[ii];
        match &inst.kind {
            VInstKind::SlotAddr { slot, .. } => Some((local_at(*slot, 0)?, vec![(bi, ii)])),
            VInstKind::IBin { op: IBinOp::Add, lhs, rhs, ty, .. } if *ty != Type::I128 => {
                for (x, y) in [(lhs, rhs), (rhs, lhs)] {
                    // base + const
                    if let VOperand::Const(c) = y
                        && let Ok(disp) = i32::try_from(*c)
                    {
                        if let VOperand::Reg(base) = x {
                            if let Some(&bii) = defs.get(&(bi, *base))
                                && matches!(
                                    &vfunc.blocks[bi].insts[bii].kind,
                                    VInstKind::SlotAddr { .. }
                                )
                                && uses.get(base).copied().unwrap_or(0) == 1
                            {
                                let VInstKind::SlotAddr { slot, .. } =
                                    &vfunc.blocks[bi].insts[bii].kind
                                else {
                                    unreachable!()
                                };
                                return Some((local_at(*slot, disp)?, vec![(bi, ii), (bi, bii)]));
                            }
                            return Some((FoldedAddr::BaseDisp { base: *x, disp }, vec![(bi, ii)]));
                        }
                    }
                    // base +index*scale (mul folded or a plain register addend
                    // is left to the generic path)
                    if let VOperand::Reg(m) = y
                        && uses.get(m).copied().unwrap_or(0) == 1
                        && let Some(&mii) = defs.get(&(bi, *m))
                        && let VInstKind::IBin {
                            op: IBinOp::Mul, lhs: ml, rhs: mr, ty: mty, ..
                        } = &vfunc.blocks[bi].insts[mii].kind
                        && *mty != Type::I128
                    {
                        let (idx, scale) = match (ml, mr) {
                            (VOperand::Reg(ir), VOperand::Const(s)) => (*ir, *s),
                            (VOperand::Const(s), VOperand::Reg(ir)) => (*ir, *s),
                            _ => continue,
                        };
                        let scale = match scale {
                            1 => Scale::One,
                            2 => Scale::Two,
                            4 => Scale::Four,
                            8 => Scale::Eight,
                            _ => continue,
                        };
                        return Some((
                            FoldedAddr::Indexed { base: *x, index: VOperand::Reg(idx), scale },
                            vec![(bi, ii), (bi, mii)],
                        ));
                    }
                }
                None
            }
            _ => None,
        }
    }
    // A load fold is stack-only-safe iff no operand's home slot is
    // redefined between its last unfolder use and the load itself.
    let load_fold_ok =
        |bi: usize, ii: usize, fold: &FoldedAddr, consumed: &[(usize, usize)]| -> bool {
            let mut operands: Vec<VReg> = Vec::new();
            match fold {
                FoldedAddr::Slot { .. } => {
                    for &(_, ci) in consumed {
                        if let VInstKind::SlotAddr { dst, .. } = &vfunc.blocks[bi].insts[ci].kind
                            && operands.is_empty()
                        {
                            operands.push(*dst);
                        }
                    }
                }
                FoldedAddr::BaseDisp { base, .. } => {
                    if let VOperand::Reg(r) = base {
                        operands.push(*r);
                    }
                }
                FoldedAddr::Indexed { base, index, .. } => {
                    for op in [base, index] {
                        if let VOperand::Reg(r) = op {
                            operands.push(*r);
                        }
                    }
                }
            }
            operands
                .iter()
                .all(|&r| !fold_clobbered(bi, r, orig_last_use(bi, r, ii), ii))
        };
    let mut loads: HashMap<(usize, usize), FoldedAddr> = HashMap::new();
    let mut leas: HashMap<(usize, usize), FoldedAddr> = HashMap::new();
    let mut skip: HashSet<(usize, usize)> = HashSet::new();
    for (bi, block) in vfunc.blocks.iter().enumerate() {
        for (ii, inst) in block.insts.iter().enumerate() {
            let addr_op = match &inst.kind {
                VInstKind::LoadPtr { addr, ty, .. } | VInstKind::StorePtr { addr, ty, .. }
                    if *ty != Type::I128 =>
                {
                    Some(addr)
                }
                _ => None,
            };
            if let Some(VOperand::Reg(r)) = addr_op
                && let Some((fold, consumed)) =
                    try_addr(vfunc, &defs, &uses, &local_at, bi, *r, false)
                && load_fold_ok(bi, ii, &fold, &consumed)
            {
                loads.insert((bi, ii), fold);
                skip.extend(consumed);
            }
        }
        // LEA folds for adds consumed as plain values
        for (ii, inst) in block.insts.iter().enumerate() {
            if skip.contains(&(bi, ii)) {
                continue;
            }
            let VInstKind::IBin { dst, .. } = &inst.kind else {
                continue;
            };
            let multi_dst = !single_use(*dst);
            if let Some((fold, consumed)) =
                try_addr(vfunc, &defs, &uses, &local_at, bi, *dst, multi_dst)
            {
                if multi_dst && !matches!(fold, FoldedAddr::Indexed { .. }) {
                    continue;
                }
                // the index operand is read at the lea, later than its
                // unfolder last use (the mul): reject if its home was
                // reused in between (stack-only slot sharing)
                let idx_ok = match &fold {
                    FoldedAddr::Indexed { index: VOperand::Reg(ir), .. } => {
                        !fold_clobbered(bi, *ir, orig_last_use(bi, *ir, ii), ii)
                    }
                    _ => true,
                };
                if idx_ok {
                    // the add itself is replaced by the lea; its consumed
                    // helpers (mul/slotaddr) die too
                    leas.insert((bi, ii), fold);
                    skip.extend(consumed);
                }
            }
        }
    }
    FoldPlan { loads, leas, skip }
}

struct VFuncSel<'a> {
    func: &'a ir::Function,
    vfunc: &'a VFunc,
    decls: &'a IdTable<FuncId, FuncDecl>,
    globals: &'a IdTable<GlobalId, GlobalDecl>,
    frame: FrameLayout,
    homes: HashMap<RegId, SpillSlot>,
    plan: TransportPlan<Reg>,
    call_plans: HashMap<Signature, TransportPlan<Reg>>,
    // labels for branches inside one expansion, numbered past the blocks
    next_label: Cell<u32>,
    // the eightbyte that breaks a cycle of edge copies, if any edge has any
    edge_scratch: Option<SpillSlot>,
    // edges with arguments branched to through a stub (see `term`)
    edge_stubs: RefCell<Vec<(LabelId, VEdge)>>,
    // linear-scan assignment when allocated emission is on; `None` is the
    // stack-only assignment (every value in its planned spill home)
    alloc: Option<super::regalloc::Assignment>,
    // precolored parameter slots (allocated mode): loads of these slots
    // move straight from the incoming argument register
    precolored: HashMap<SlotId, (super::regalloc::AllocLoc, ScalarPass)>,
    // I7c: folded address computations keyed by (block, inst) index
    folded_loads: HashMap<(usize, usize), FoldedAddr>,
    lea_folds: HashMap<(usize, usize), FoldedAddr>,
    skip_insts: std::collections::HashSet<(usize, usize)>,
    // `-fPIC`/`-fPIE`: preemptible globals' addresses come through the GOT
    pic: bool,
    // A5: VRegs guaranteed 32-bit sign-/zero-extended after selection, and
    // i32 IBin sites that stay 64-bit to preserve a known-sext32 result.
    known_sext32: std::collections::HashSet<VReg>,
    known_zext32: std::collections::HashSet<VReg>,
    keep64_sext_ibin: std::collections::HashSet<(usize, usize)>,
}

enum AsmOrigin {
    Slot(SlotId),
    Global(GlobalId, i64),
    Func(FuncId, i64),
}

enum AsmInputLoad {
    ValGpr {
        dst: Reg,
        val: VOperand,
        ty: Type,
    },
    InOutGpr {
        dst: Reg,
        addr: VOperand,
        slot_off: Option<FrameOffset>,
        ty: Type,
    },
    ValXmm {
        dst: Xmm,
        val: VOperand,
        ty: Type,
    },
    InOutXmm {
        dst: Xmm,
        addr: VOperand,
        slot_off: Option<FrameOffset>,
        ty: Type,
    },
}

enum AsmWriteback {
    Gpr {
        src: Reg,
        addr: VOperand,
        slot_off: Option<FrameOffset>,
        ty: Type,
    },
    Xmm {
        src: Xmm,
        addr: VOperand,
        slot_off: Option<FrameOffset>,
        ty: Type,
    },
}

fn reg_of_code(code: u8) -> Option<Reg> {
    Reg::ALL.into_iter().find(|r| r.code() == code)
}

fn xmm_of_code(code: u8) -> Option<Xmm> {
    Xmm::ALL.into_iter().find(|x| x.code() == code)
}

fn asm_scalar_width(ty: Type) -> ScalarWidth {
    match ty {
        Type::I8 => ScalarWidth::B1,
        Type::I16 => ScalarWidth::B2,
        Type::I32 | Type::F32 => ScalarWidth::B4,
        _ => ScalarWidth::B8,
    }
}

fn asm_load_mode(ty: Type) -> LoadMode {
    match ty {
        Type::I8 => LoadMode::from_width(ScalarWidth::B1, Extend::Zero),
        Type::I16 => LoadMode::from_width(ScalarWidth::B2, Extend::Zero),
        Type::I32 | Type::F32 => LoadMode::from_width(ScalarWidth::B4, Extend::Zero),
        _ => LoadMode::Qword,
    }
}

fn asm_float_width(ty: Type) -> FloatWidth {
    match ty {
        Type::F32 | Type::I32 => FloatWidth::F32,
        _ => FloatWidth::F64,
    }
}

// Register-passed parameter slots that are never stored to or have their
// address taken: their incoming argument register can serve loads of the
// slot directly (I7d), so the scan precolors it until the last load.
fn precolored_slots(
    vfunc: &VFunc,
    plan: &TransportPlan<Reg>,
) -> Vec<(SlotId, super::regalloc::AllocLoc, ScalarPass)> {
    use super::regalloc::AllocLoc;
    let mut dead: std::collections::HashSet<SlotId> = std::collections::HashSet::new();
    for inst in vfunc.blocks.iter().flat_map(|b| &b.insts) {
        match &inst.kind {
            VInstKind::Store { slot, .. } | VInstKind::SlotAddr { slot, .. } => {
                dead.insert(*slot);
            }
            _ => {}
        }
    }
    // Calls/copies/vararg bundles clobber argument registers wholesale;
    // rcx/rdx/xmm0/xmm1 are template scratch. Neither may hold a
    // precolored value across such an instruction.
    // the prologue's aggregate stack copy drives rsi/rdi before any load
    if plan
        .args()
        .iter()
        .any(|loc| matches!(loc, ArgLoc::AggStack { .. }))
    {
        return Vec::new();
    }
    let has_clobbering_inst = vfunc.blocks.iter().any(|b| {
        matches!(
            b.term,
            VTerm::Switch { ty: Type::I128, .. } | VTerm::AsmGoto { .. }
        ) || b.insts.iter().any(|inst| {
            matches!(
                inst.kind,
                VInstKind::Call { .. }
                    | VInstKind::Copy { .. }
                    | VInstKind::VaStart { .. }
                    | VInstKind::VaArg { .. }
                    | VInstKind::IBin { ty: Type::I128, .. }
                    | VInstKind::ICmp { ty: Type::I128, .. }
                    | VInstKind::InlineAsm { .. }
            )
        })
    });
    if has_clobbering_inst {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (i, reg, pass) in plan.reg_args() {
        if matches!(reg, Reg::Rcx | Reg::Rdx | Reg::R10) {
            continue;
        }
        let slot = SlotId(i as u32);
        if !dead.contains(&slot) {
            out.push((slot, AllocLoc::Gpr(reg), pass));
        }
    }
    for (i, reg, _) in plan.xmm_args() {
        if matches!(reg, Xmm::X0 | Xmm::X1) {
            continue;
        }
        let slot = SlotId(i as u32);
        if !dead.contains(&slot) {
            out.push((slot, AllocLoc::Xmm(reg), ScalarPass::Wide));
        }
    }
    out
}

fn select_function_vcfg<C: CallConv<Reg = Reg>>(
    func: &ir::Function,
    vfunc: &VFunc,
    decl: &FuncDecl,
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
    abi: &C,
    alloc: Option<super::regalloc::Assignment>,
    folds: FoldPlan,
    pic: bool,
) -> Result<MFunc> {
    let plan = abi
        .classify(&decl.sig)
        .map_err(|e| diag(&func.span, &e.to_string()))?;
    if cfg!(debug_assertions) {
        if let Some(a) = &alloc {
            let pc: Vec<(SlotId, super::regalloc::AllocLoc)> = precolored_slots(vfunc, &plan)
                .into_iter()
                .map(|(slot, loc, _)| (slot, loc))
                .collect();
            super::regalloc::check_assignment(vfunc, a, &folds, &pc).map_err(|e| {
                diag(
                    &func.span,
                    &format!("internal: allocation check failed: {e}"),
                )
            })?;
        }
    }
    let (homes, mut spills, callee_saved) = match &alloc {
        Some(a) => (
            HashMap::new(),
            SpillSlots { scalar: a.scalar_spills, wide: a.wide_spills },
            a.callee_saved,
        ),
        None => {
            let (homes, spills) = plan_value_homes(func, !func.calls_returns_twice(decls), || {
                diag(&func.span, "stack frame too large (over 2 GiB)")
            })?;
            (homes, spills, super::regalloc::asm_callee_saved(vfunc))
        }
    };
    // one more eightbyte breaks cycles of edge copies, where edges pass values
    let passes_args = vfunc
        .blocks
        .iter()
        .any(|b| b.term.edge_refs().any(|e| !e.args.is_empty()));
    let edge_scratch = passes_args.then(|| {
        spills.scalar += 1;
        SpillSlot::Scalar(spills.scalar - 1)
    });
    let mut call_plans: HashMap<Signature, TransportPlan<Reg>> = HashMap::new();
    for inst in vfunc.blocks.iter().flat_map(|b| &b.insts) {
        if let VInstKind::Call { callee, varargs, .. } = &inst.kind {
            let sig = callee
                .sig(decls)
                .ok_or_else(|| {
                    diag(
                        &inst.span,
                        "internal: call references nonexistent declaration",
                    )
                })?
                .at_call(varargs);
            if !call_plans.contains_key(&sig) {
                let call_plan = abi
                    .classify(&sig)
                    .map_err(|e| diag(&inst.span, &e.to_string()))?;
                call_plans.insert(sig, call_plan);
            }
        }
    }
    let mut agg_calls: Vec<(RegId, usize, usize)> = Vec::new();
    for inst in vfunc.blocks.iter().flat_map(|b| &b.insts) {
        if let VInstKind::Call { dst: Some(dst), callee, .. } = &inst.kind
            && let Some(ret) = callee.sig(decls).and_then(|sig| sig.ret)
            && ret.ty().is_agg()
        {
            agg_calls.push((RegId::from(*dst), ret.ty().size(), ret.ty().align()));
        }
        if let VInstKind::VaArg { dst, param, .. } = &inst.kind
            && param.ty().is_agg()
            && param.ty().size() <= 16
        {
            agg_calls.push((RegId::from(*dst), param.ty().size(), param.ty().align()));
        }
    }
    let frame = FrameLayout::compute(
        func,
        decls,
        &plan,
        call_plans.values(),
        &agg_calls,
        spills,
        callee_saved,
    )?;
    // Stack-only slot sharing can reuse a folded operand's home between
    // its last unfolder use and the fold point: replan with the homes at
    // hand and drop folds that would read a reused slot. (Allocated mode
    // planned its folds before scanning, with intervals extended.)
    let folds = if alloc.is_none() {
        plan_folds(vfunc, Some(&homes))
    } else {
        folds
    };
    let FoldPlan { loads: folded_loads, leas: lea_folds, skip: skip_insts } = folds;
    let precolored: HashMap<SlotId, (super::regalloc::AllocLoc, ScalarPass)> = if alloc.is_some() {
        precolored_slots(vfunc, &plan)
            .into_iter()
            .map(|(s, l, p)| (s, (l, p)))
            .collect()
    } else {
        HashMap::new()
    };
    let (known_sext32, known_zext32, keep64_sext_ibin) = i32_ext_facts(vfunc, &lea_folds);
    let sel = VFuncSel {
        func,
        vfunc,
        decls,
        globals,
        frame,
        homes,
        plan,
        call_plans,
        next_label: Cell::new(func.blocks.len() as u32),
        edge_scratch,
        edge_stubs: RefCell::new(Vec::new()),
        alloc,
        precolored,
        folded_loads,
        lea_folds,
        skip_insts,
        known_sext32,
        known_zext32,
        keep64_sext_ibin,
        pic,
    };
    Ok(MFunc {
        name: decl.name.clone(),
        linkage: decl.linkage,
        weak: decl.weak,
        visibility: decl.visibility,
        emission: decl.emission.clone(),
        exported_labels: func
            .label_blocks
            .iter()
            .map(|&(c_label, block)| (c_label, LabelId::from(block)))
            .collect(),
        insts: sel.select()?,
    })
}

impl VFuncSel<'_> {
    fn select(&self) -> Result<Vec<MInst>> {
        let mut code = Vec::new();
        self.frame.emit_prologue(&mut code);
        // Parameter homing for the scalar slice: register arguments are
        // stored to their slots first, then stack arguments load through
        // rax (mirrors the legacy prologue order).
        for (i, reg, pass) in self.plan.reg_args() {
            if self.precolored.contains_key(&SlotId(i as u32)) {
                continue; // loads move straight from the argument register
            }
            let addr = self.local_mem(SlotId(i as u32))?;
            code.push(MInst::Store { addr, src: reg, width: pass.width() });
        }
        for (i, lo, hi) in self.plan.reg_pair_args() {
            let m0 = self.local_mem_at(SlotId(i as u32), 0)?;
            let m8 = self.local_mem_at(SlotId(i as u32), 8)?;
            code.push(MInst::Store { addr: m0, src: lo, width: ScalarWidth::B8 });
            code.push(MInst::Store { addr: m8, src: hi, width: ScalarWidth::B8 });
        }
        for (i, reg, width) in self.plan.xmm_args() {
            if self.precolored.contains_key(&SlotId(i as u32)) {
                continue;
            }
            let addr = self.local_mem(SlotId(i as u32))?;
            code.push(MInst::FStore { addr, src: reg, width });
        }
        // Before stack parameters load through `rax`, which holds `%al`.
        self.save_arg_regs(&mut code);
        for (i, offset) in self.plan.x87_args() {
            let addr = self.local_mem(SlotId(i as u32))?;
            let src = Mem::Incoming(self.frame.incoming_x87(offset));
            code.push(MInst::Fld { addr: src, fmt: X87Mem::F80 });
            code.push(MInst::Fstp { addr, fmt: X87Mem::F80 });
        }
        for (i, offset) in self.plan.float128_stack_args() {
            let addr = self.local_mem(SlotId(i as u32))?;
            let src = Mem::Incoming(self.frame.incoming_x87(offset));
            code.push(MInst::FLoad { dst: Xmm::X0, addr: src, width: FloatWidth::F128 });
            code.push(MInst::FStore { addr, src: Xmm::X0, width: FloatWidth::F128 });
        }
        for (i, reg) in self.plan.float128_agg_args() {
            let addr = self.local_mem(SlotId(i as u32))?;
            code.push(MInst::FStore { addr, src: reg, width: FloatWidth::F128 });
        }
        for (i, offset) in self.plan.stack128_args() {
            let base = self.frame.incoming_x87(offset);
            let src0 = Mem::Incoming(base);
            let src8 = Mem::Incoming(IncomingOffset::new(base.disp() + 8));
            code.push(MInst::Load { dst: Reg::Rax, addr: src0, mode: LoadMode::Qword });
            code.push(MInst::Load { dst: Reg::Rdx, addr: src8, mode: LoadMode::Qword });
            let m0 = self.local_mem_at(SlotId(i as u32), 0)?;
            let m8 = self.local_mem_at(SlotId(i as u32), 8)?;
            code.push(MInst::Store { addr: m0, src: Reg::Rax, width: ScalarWidth::B8 });
            code.push(MInst::Store { addr: m8, src: Reg::Rdx, width: ScalarWidth::B8 });
        }
        // Register aggregates land eightbyte by eightbyte in their slots;
        // the hidden return-storage pointer is kept for `ret`.
        for (i, loc) in self.plan.args().iter().enumerate() {
            if let ArgLoc::AggReg { lo, hi, .. } = *loc {
                for (k, part) in [Some(lo), hi].into_iter().flatten().enumerate() {
                    let addr = self.local_mem_at(SlotId(i as u32), 8 * k as i32)?;
                    store_eightbyte(part, addr, &mut code);
                }
            }
            if let ArgLoc::AggVec { reg, .. } = *loc
                && !self.precolored.contains_key(&SlotId(i as u32))
            {
                let addr = self.local_mem(SlotId(i as u32))?;
                code.push(MInst::FStore { addr, src: reg, width: FloatWidth::F128 });
            }
        }
        if let (RetLoc::AggMemory { ptr, .. }, Some(save)) = (self.plan.ret(), self.frame.sret_save)
        {
            code.push(MInst::Store { addr: Mem::Frame(save), src: ptr, width: ScalarWidth::B8 });
        }
        for (i, slot, pass) in self.plan.stack_args() {
            let addr = self.local_mem(SlotId(i as u32))?;
            code.push(MInst::Load {
                dst: Reg::Rax,
                addr: Mem::Incoming(self.frame.incoming(slot)),
                mode: LoadMode::from_width(slot.slot_width(), Extend::Zero),
            });
            code.push(MInst::Store { addr, src: Reg::Rax, width: pass.width() });
        }
        // Stack aggregates are copied in once every register is saved.
        for (i, loc) in self.plan.args().iter().enumerate() {
            if let ArgLoc::AggStack { offset, size } = *loc {
                let src = self.frame.incoming_base + offset;
                code.push(MInst::Lea {
                    dst: Reg::Rsi,
                    addr: Mem::Incoming(IncomingOffset::new(src as i32)),
                });
                match self.frame.try_local(SlotId(i as u32)) {
                    Some(LocalLoc::Rbp(off)) => {
                        code.push(MInst::LeaFrame { dst: Reg::Rdi, offset: off })
                    }
                    Some(LocalLoc::Rsp(off)) => {
                        code.push(MInst::LeaRsp { dst: Reg::Rdi, offset: off })
                    }
                    None => {
                        return Err(diag(&self.func.span, "internal: stack slot out of bounds"));
                    }
                }
                emit_block_copy(size as usize, &mut code);
            }
        }
        // Compare-and-branch fusion (I7a): a compare defined by the last
        // inst of a CondBr block, whose result feeds only that branch
        // (no edge argument, no other block), emits cmp+jcc directly.
        let mut uses: HashMap<VReg, usize> = HashMap::new();
        for block in &self.vfunc.blocks {
            let ops = block.insts.iter().flat_map(|i| i.uses());
            for r in ops.chain(block.term.uses()).filter_map(|op| op.reg()) {
                *uses.entry(r).or_insert(0) += 1;
            }
        }
        let mut fused: HashMap<BlockId, FusedCmp> = HashMap::new();
        for block in &self.vfunc.blocks {
            let VTerm::CondBr { cond, .. } = &block.term else {
                continue;
            };
            let (VOperand::Reg(cr), Some(last)) = (cond, block.insts.last()) else {
                continue;
            };
            if last.dst() != Some(*cr) || uses.get(cr) != Some(&1) {
                continue;
            }
            let entry = match &last.kind {
                VInstKind::ICmp { pred, lhs, rhs, ty, .. } if *ty != Type::I128 => {
                    FusedCmp::Int { pred: *pred, lhs: *lhs, rhs: *rhs }
                }
                VInstKind::FCmp { pred, lhs, rhs, ty, .. }
                    if matches!(ty, Type::F32 | Type::F64) =>
                {
                    FusedCmp::Float { pred: *pred, lhs: *lhs, rhs: *rhs, ty: *ty }
                }
                _ => continue,
            };
            fused.insert(block.id, entry);
        }
        for (bi, block) in self.vfunc.blocks.iter().enumerate() {
            code.push(MInst::Label(LabelId::from(block.id)));
            let next = self.vfunc.blocks.get(bi + 1).map(|b| b.id);
            let fused_here = fused.get(&block.id);
            for (ii, inst) in block.insts.iter().enumerate() {
                if fused_here.is_some() && ii + 1 == block.insts.len() {
                    continue; // fused into the terminator's branch
                }
                if self.skip_insts.contains(&(bi, ii)) && !self.lea_folds.contains_key(&(bi, ii)) {
                    continue; // consumed by an address fold
                }
                self.inst(inst, bi, ii, &mut code)?;
            }
            self.term(&block.term, next, fused_here, &mut code)?;
        }
        peephole_jumps(&mut code);
        Ok(code)
    }

    fn is_zext32(&self, op: &VOperand) -> bool {
        match op {
            VOperand::Const(c) => u32::try_from(*c).is_ok(),
            VOperand::Reg(r) => self.known_zext32.contains(r),
            _ => false,
        }
    }

    fn is_sext32(&self, op: &VOperand) -> bool {
        match op {
            VOperand::Const(c) => i32::try_from(*c).is_ok(),
            VOperand::Reg(r) => self.known_sext32.contains(r),
            _ => false,
        }
    }

    fn new_label(&self) -> LabelId {
        let n = self.next_label.get();
        self.next_label.set(n + 1);
        LabelId(n)
    }

    fn loc_of(&self, reg: VReg) -> super::regalloc::AllocLoc {
        use super::regalloc::AllocLoc;
        match &self.alloc {
            Some(a) => a.locs[&reg],
            None => AllocLoc::Spill(self.homes[&RegId::from(reg)]),
        }
    }

    fn home(&self, reg: VReg) -> Result<Mem> {
        match self.loc_of(reg) {
            super::regalloc::AllocLoc::Spill(slot) => Ok(Mem::Frame(self.frame.spill(slot))),
            _ => Err(diag(
                &self.func.span,
                "internal: register value has no spill home",
            )),
        }
    }

    fn home_pair(&self, reg: VReg) -> Result<(Mem, Mem)> {
        match self.loc_of(reg) {
            super::regalloc::AllocLoc::Spill(slot) => {
                let off = self.frame.spill(slot);
                Ok((
                    Mem::Frame(off),
                    Mem::Frame(FrameOffset::new(off.disp() + 8)),
                ))
            }
            _ => Err(diag(
                &self.func.span,
                "internal: i128 value has no wide spill home",
            )),
        }
    }

    fn load_i128_half(
        &self,
        op: &VOperand,
        hi_half: bool,
        dst: Reg,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        match *op {
            VOperand::I128Const(c) => {
                let imm = if hi_half {
                    ((c as u128) >> 64) as u64 as i64
                } else {
                    c as u64 as i64
                };
                code.push(MInst::MovImm { dst, imm });
                Ok(())
            }
            VOperand::Reg(r) => {
                let (m0, m8) = self.home_pair(r)?;
                let addr = if hi_half { m8 } else { m0 };
                code.push(MInst::Load { dst, addr, mode: LoadMode::Qword });
                Ok(())
            }
            _ => Err(diag(
                &self.func.span,
                "internal: non-i128 operand in i128 op",
            )),
        }
    }

    fn load_i128_pair(&self, op: &VOperand, lo: Reg, hi: Reg, code: &mut Vec<MInst>) -> Result<()> {
        self.load_i128_half(op, false, lo, code)?;
        self.load_i128_half(op, true, hi, code)
    }

    fn store_i128_pair(&self, dst: VReg, lo: Reg, hi: Reg, code: &mut Vec<MInst>) -> Result<()> {
        let (m0, m8) = self.home_pair(dst)?;
        code.push(MInst::Store { addr: m0, src: lo, width: ScalarWidth::B8 });
        code.push(MInst::Store { addr: m8, src: hi, width: ScalarWidth::B8 });
        Ok(())
    }

    fn vibin_i128(
        &self,
        dst: VReg,
        op: IBinOp,
        lhs: &VOperand,
        rhs: &VOperand,
        span: &Span,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        match op {
            IBinOp::Add | IBinOp::Sub | IBinOp::And | IBinOp::Or | IBinOp::Xor => {
                self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                self.load_i128_pair(rhs, Reg::Rsi, Reg::Rdi, code)?;
                let (lo_op, hi_op) = match op {
                    IBinOp::Add => (AluOp::Add, AluOp::Adc),
                    IBinOp::Sub => (AluOp::Sub, AluOp::Sbb),
                    IBinOp::And => (AluOp::And, AluOp::And),
                    IBinOp::Or => (AluOp::Or, AluOp::Or),
                    IBinOp::Xor => (AluOp::Xor, AluOp::Xor),
                    _ => unreachable!(),
                };
                code.push(MInst::Alu { op: lo_op, dst: Reg::Rax, src: Reg::Rsi });
                code.push(MInst::Alu { op: hi_op, dst: Reg::Rdx, src: Reg::Rdi });
                self.store_i128_pair(dst, Reg::Rax, Reg::Rdx, code)
            }
            IBinOp::Mul => {
                // (a_hi*2^64 + a_lo) * (b_hi*2^64 + b_lo) mod 2^128:
                // rcx = a_hi*b_lo + a_lo*b_hi; rdx:rax = a_lo*b_lo; rdx += rcx
                self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                self.load_i128_pair(rhs, Reg::Rsi, Reg::Rdi, code)?;
                code.push(MInst::MovRR { dst: Reg::Rcx, src: Reg::Rdx });
                code.push(MInst::IMul { dst: Reg::Rcx, src: Reg::Rsi });
                code.push(MInst::IMul { dst: Reg::Rdi, src: Reg::Rax });
                code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rcx, src: Reg::Rdi });
                code.push(MInst::Mul { src: Reg::Rsi });
                code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rdx, src: Reg::Rcx });
                self.store_i128_pair(dst, Reg::Rax, Reg::Rdx, code)
            }
            IBinOp::Shl => {
                if let VOperand::Const(c) = *rhs {
                    let k = (c & 127) as u8;
                    if k == 0 {
                        self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                    } else if k < 64 {
                        self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                        code.push(MInst::ShldImm { dst: Reg::Rdx, src: Reg::Rax, amount: k });
                        code.push(MInst::ShiftImm { op: ShiftOp::Shl, dst: Reg::Rax, amount: k });
                    } else {
                        self.load_i128_half(lhs, false, Reg::Rdx, code)?;
                        if k > 64 {
                            code.push(MInst::ShiftImm {
                                op: ShiftOp::Shl,
                                dst: Reg::Rdx,
                                amount: k - 64,
                            });
                        }
                        code.push(MInst::MovImm { dst: Reg::Rax, imm: 0 });
                    }
                    return self.store_i128_pair(dst, Reg::Rax, Reg::Rdx, code);
                }
                self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                self.load_operand(rhs, Reg::Rcx, code)?;
                code.push(MInst::ShldCl { dst: Reg::Rdx, src: Reg::Rax });
                code.push(MInst::Shift { op: ShiftOp::Shl, dst: Reg::Rax });
                code.push(MInst::MovImm { dst: Reg::Rsi, imm: 0 });
                code.push(MInst::TestImm { reg: Reg::Rcx, imm: 64 });
                code.push(MInst::CmovCc { cc: Cc::Ne, dst: Reg::Rdx, src: Reg::Rax });
                code.push(MInst::CmovCc { cc: Cc::Ne, dst: Reg::Rax, src: Reg::Rsi });
                self.store_i128_pair(dst, Reg::Rax, Reg::Rdx, code)
            }
            IBinOp::LShr => {
                if let VOperand::Const(c) = *rhs {
                    let k = (c & 127) as u8;
                    if k == 0 {
                        self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                    } else if k < 64 {
                        self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                        code.push(MInst::ShrdImm { dst: Reg::Rax, src: Reg::Rdx, amount: k });
                        code.push(MInst::ShiftImm { op: ShiftOp::Shr, dst: Reg::Rdx, amount: k });
                    } else {
                        self.load_i128_half(lhs, true, Reg::Rax, code)?;
                        if k > 64 {
                            code.push(MInst::ShiftImm {
                                op: ShiftOp::Shr,
                                dst: Reg::Rax,
                                amount: k - 64,
                            });
                        }
                        code.push(MInst::MovImm { dst: Reg::Rdx, imm: 0 });
                    }
                    return self.store_i128_pair(dst, Reg::Rax, Reg::Rdx, code);
                }
                self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                self.load_operand(rhs, Reg::Rcx, code)?;
                code.push(MInst::ShrdCl { dst: Reg::Rax, src: Reg::Rdx });
                code.push(MInst::Shift { op: ShiftOp::Shr, dst: Reg::Rdx });
                code.push(MInst::MovImm { dst: Reg::Rsi, imm: 0 });
                code.push(MInst::TestImm { reg: Reg::Rcx, imm: 64 });
                code.push(MInst::CmovCc { cc: Cc::Ne, dst: Reg::Rax, src: Reg::Rdx });
                code.push(MInst::CmovCc { cc: Cc::Ne, dst: Reg::Rdx, src: Reg::Rsi });
                self.store_i128_pair(dst, Reg::Rax, Reg::Rdx, code)
            }
            IBinOp::AShr => {
                if let VOperand::Const(c) = *rhs {
                    let k = (c & 127) as u8;
                    if k == 0 {
                        self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                    } else if k < 64 {
                        self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                        code.push(MInst::ShrdImm { dst: Reg::Rax, src: Reg::Rdx, amount: k });
                        code.push(MInst::ShiftImm { op: ShiftOp::Sar, dst: Reg::Rdx, amount: k });
                    } else {
                        self.load_i128_half(lhs, true, Reg::Rax, code)?;
                        code.push(MInst::Cqo);
                        if k > 64 {
                            code.push(MInst::ShiftImm {
                                op: ShiftOp::Sar,
                                dst: Reg::Rax,
                                amount: k - 64,
                            });
                        }
                    }
                    return self.store_i128_pair(dst, Reg::Rax, Reg::Rdx, code);
                }
                self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                self.load_operand(rhs, Reg::Rcx, code)?;
                code.push(MInst::ShrdCl { dst: Reg::Rax, src: Reg::Rdx });
                code.push(MInst::Shift { op: ShiftOp::Sar, dst: Reg::Rdx });
                code.push(MInst::MovRR { dst: Reg::Rsi, src: Reg::Rdx });
                code.push(MInst::ShiftImm { op: ShiftOp::Sar, dst: Reg::Rsi, amount: 63 });
                code.push(MInst::TestImm { reg: Reg::Rcx, imm: 64 });
                code.push(MInst::CmovCc { cc: Cc::Ne, dst: Reg::Rax, src: Reg::Rdx });
                code.push(MInst::CmovCc { cc: Cc::Ne, dst: Reg::Rdx, src: Reg::Rsi });
                self.store_i128_pair(dst, Reg::Rax, Reg::Rdx, code)
            }
            IBinOp::SDiv | IBinOp::UDiv | IBinOp::SRem | IBinOp::URem => Err(diag(
                span,
                "internal: 128-bit div/rem must be lowered to libgcc calls in HIR",
            )),
        }
    }

    fn vicmp_i128(
        &self,
        dst: VReg,
        pred: IPred,
        lhs: &VOperand,
        rhs: &VOperand,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        let cc = match pred {
            IPred::Eq | IPred::Ne => {
                self.load_i128_pair(lhs, Reg::Rax, Reg::Rdx, code)?;
                self.load_i128_pair(rhs, Reg::Rsi, Reg::Rdi, code)?;
                code.push(MInst::Alu { op: AluOp::Xor, dst: Reg::Rax, src: Reg::Rsi });
                code.push(MInst::Alu { op: AluOp::Xor, dst: Reg::Rdx, src: Reg::Rdi });
                code.push(MInst::Alu { op: AluOp::Or, dst: Reg::Rax, src: Reg::Rdx });
                if pred == IPred::Eq { Cc::E } else { Cc::Ne }
            }
            _ => {
                // `cmp lo; sbb hi` sets CF and SF^OF accurately for < and >=;
                // swap operands for > and <= so ZF is never consulted.
                let (a, b, cc) = match pred {
                    IPred::SLt => (lhs, rhs, Cc::L),
                    IPred::SGe => (lhs, rhs, Cc::Ge),
                    IPred::SGt => (rhs, lhs, Cc::L),
                    IPred::SLe => (rhs, lhs, Cc::Ge),
                    IPred::ULt => (lhs, rhs, Cc::B),
                    IPred::UGe => (lhs, rhs, Cc::Ae),
                    IPred::UGt => (rhs, lhs, Cc::B),
                    IPred::ULe => (rhs, lhs, Cc::Ae),
                    IPred::Eq | IPred::Ne => unreachable!(),
                };
                self.load_i128_pair(a, Reg::Rax, Reg::Rdx, code)?;
                self.load_i128_pair(b, Reg::Rsi, Reg::Rdi, code)?;
                code.push(MInst::Alu { op: AluOp::Cmp, dst: Reg::Rax, src: Reg::Rsi });
                code.push(MInst::Alu { op: AluOp::Sbb, dst: Reg::Rdx, src: Reg::Rdi });
                cc
            }
        };
        let rt = self.result_reg(dst);
        code.push(MInst::SetCc { cc, dst: rt });
        code.push(MInst::Extend { dst: rt, src: rt, width: NarrowWidth::B1, ext: Extend::Zero });
        self.store_result(dst, rt, code)
    }

    fn vconvert_i128(
        &self,
        dst: VReg,
        kind: CastKind,
        val: &VOperand,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        match kind {
            CastKind::Sext64To128 => {
                self.load_operand(val, Reg::Rax, code)?;
                code.push(MInst::Cqo);
                self.store_i128_pair(dst, Reg::Rax, Reg::Rdx, code)
            }
            CastKind::Zext64To128 => {
                self.load_operand(val, Reg::Rax, code)?;
                code.push(MInst::MovImm { dst: Reg::Rdx, imm: 0 });
                self.store_i128_pair(dst, Reg::Rax, Reg::Rdx, code)
            }
            CastKind::Trunc128To64 => {
                let rt = self.result_reg(dst);
                self.load_i128_half(val, false, rt, code)?;
                self.store_result(dst, rt, code)
            }
            _ => unreachable!("non-i128 cast in vconvert_i128"),
        }
    }

    fn vswitch_i128(
        &self,
        scrut: &VOperand,
        signed: bool,
        cases: &[(i128, i128, VEdge)],
        default: &VEdge,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        let lt_cc = if signed { Cc::L } else { Cc::B };
        let ge_cc = if signed { Cc::Ge } else { Cc::Ae };
        for (lo, hi, edge) in cases {
            let target = self.edge_label_v(edge);
            if lo == hi {
                self.load_i128_pair(scrut, Reg::Rax, Reg::Rdx, code)?;
                self.load_i128_pair(&VOperand::I128Const(*lo), Reg::Rsi, Reg::Rdi, code)?;
                code.push(MInst::Alu { op: AluOp::Xor, dst: Reg::Rax, src: Reg::Rsi });
                code.push(MInst::Alu { op: AluOp::Xor, dst: Reg::Rdx, src: Reg::Rdi });
                code.push(MInst::Alu { op: AluOp::Or, dst: Reg::Rax, src: Reg::Rdx });
                code.push(MInst::JmpCc { cc: Cc::E, target });
            } else {
                let next = self.new_label();
                // skip if scrut < lo
                self.load_i128_pair(scrut, Reg::Rax, Reg::Rdx, code)?;
                self.load_i128_pair(&VOperand::I128Const(*lo), Reg::Rsi, Reg::Rdi, code)?;
                code.push(MInst::Alu { op: AluOp::Cmp, dst: Reg::Rax, src: Reg::Rsi });
                code.push(MInst::Alu { op: AluOp::Sbb, dst: Reg::Rdx, src: Reg::Rdi });
                code.push(MInst::JmpCc { cc: lt_cc, target: next });
                // match if hi >= scrut (i.e. scrut <= hi)
                self.load_i128_pair(&VOperand::I128Const(*hi), Reg::Rax, Reg::Rdx, code)?;
                self.load_i128_pair(scrut, Reg::Rsi, Reg::Rdi, code)?;
                code.push(MInst::Alu { op: AluOp::Cmp, dst: Reg::Rax, src: Reg::Rsi });
                code.push(MInst::Alu { op: AluOp::Sbb, dst: Reg::Rdx, src: Reg::Rdi });
                code.push(MInst::JmpCc { cc: ge_cc, target });
                code.push(MInst::Label(next));
            }
        }
        code.push(MInst::Jmp(self.edge_label_v(default)));
        Ok(())
    }

    // Secure a GPR operand for a binary operation: its register directly
    // when it lives in one other than `avoid`, else loaded into rcx.
    fn load_rhs(&self, operand: &VOperand, avoid: Reg, code: &mut Vec<MInst>) -> Result<Reg> {
        use super::regalloc::AllocLoc;
        match operand {
            VOperand::Reg(reg) => match self.loc_of(*reg) {
                AllocLoc::Gpr(g) if g != avoid => Ok(g),
                AllocLoc::Gpr(_) | AllocLoc::Spill(_) => {
                    self.load_operand(operand, Reg::Rcx, code)?;
                    Ok(Reg::Rcx)
                }
                AllocLoc::Xmm(_) => Err(diag(
                    &self.func.span,
                    "internal: XMM value used as a GPR operand",
                )),
            },
            other => {
                self.load_operand(other, Reg::Rcx, code)?;
                Ok(Reg::Rcx)
            }
        }
    }

    fn load_rhs_xmm(
        &self,
        operand: &VOperand,
        avoid: Xmm,
        width: FloatWidth,
        code: &mut Vec<MInst>,
    ) -> Result<Xmm> {
        use super::regalloc::AllocLoc;
        match operand {
            VOperand::Reg(reg) => match self.loc_of(*reg) {
                AllocLoc::Xmm(x) if x != avoid => Ok(x),
                _ => {
                    self.load_xmm_operand(operand, width, Xmm::X1, code)?;
                    Ok(Xmm::X1)
                }
            },
            other => {
                self.load_xmm_operand(other, width, Xmm::X1, code)?;
                Ok(Xmm::X1)
            }
        }
    }

    fn load_operand(&self, operand: &VOperand, reg: Reg, code: &mut Vec<MInst>) -> Result<()> {
        use super::regalloc::AllocLoc;
        match *operand {
            VOperand::Const(imm) => code.push(MInst::MovImm { dst: reg, imm }),
            VOperand::Reg(src) => match self.loc_of(src) {
                AllocLoc::Gpr(g) => {
                    if g != reg {
                        code.push(MInst::MovRR { dst: reg, src: g });
                    }
                }
                AllocLoc::Spill(_) => code.push(MInst::Load {
                    dst: reg,
                    addr: self.home(src)?,
                    mode: LoadMode::from_width(SPILL_WIDTH, Extend::Zero),
                }),
                AllocLoc::Xmm(x) => code.push(MInst::MovqFromXmm { dst: reg, src: x }),
            },
            VOperand::I128Const(_)
            | VOperand::FConst(_)
            | VOperand::F80Const(_)
            | VOperand::F128Const(_) => {
                return Err(diag(
                    &self.func.span,
                    "internal: non-64-bit constant used as a GPR operand",
                ));
            }
        }
        Ok(())
    }

    // A float operand's raw bits into a GPR (stores and FNeg): constants
    // materialize their bit pattern, registers move/load their bits.
    fn load_bits_operand(
        &self,
        operand: &VOperand,
        ty: Type,
        reg: Reg,
        span: &Span,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        match *operand {
            VOperand::FConst(x) => {
                code.push(MInst::MovImm { dst: reg, imm: fwidth(ty, span)?.bits(x) });
                Ok(())
            }
            _ => self.load_operand(operand, reg, code),
        }
    }

    fn load_xmm_operand(
        &self,
        operand: &VOperand,
        width: FloatWidth,
        dst: Xmm,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        match *operand {
            VOperand::FConst(x) => {
                code.push(MInst::MovImm { dst: Reg::Rax, imm: width.bits(x) });
                code.push(MInst::MovqToXmm { dst, src: Reg::Rax });
            }
            VOperand::Reg(src) => match self.loc_of(src) {
                super::regalloc::AllocLoc::Xmm(x) => {
                    if x != dst {
                        code.push(MInst::FMov { dst, src: x, width });
                    }
                }
                super::regalloc::AllocLoc::Spill(_) => {
                    code.push(MInst::FLoad { dst, addr: self.home(src)?, width });
                }
                super::regalloc::AllocLoc::Gpr(g) => {
                    code.push(MInst::MovqToXmm { dst, src: g });
                }
            },
            VOperand::F128Const(b) => {
                let addr = self.materialize_f128(b, code)?;
                code.push(MInst::FLoad { dst, addr, width: FloatWidth::F128 });
            }
            VOperand::Const(_) | VOperand::I128Const(_) | VOperand::F80Const(_) => {
                return Err(diag(
                    &self.func.span,
                    "internal: integer constant used as a float operand",
                ));
            }
        }
        Ok(())
    }

    fn store_xmm_result(
        &self,
        dst: VReg,
        width: FloatWidth,
        src: Xmm,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        use super::regalloc::AllocLoc;
        match self.loc_of(dst) {
            AllocLoc::Xmm(x) => {
                if x != src {
                    code.push(MInst::FMov { dst: x, src, width });
                }
            }
            AllocLoc::Spill(_) => {
                code.push(MInst::FStore { addr: self.home(dst)?, src, width });
            }
            AllocLoc::Gpr(g) => code.push(MInst::MovqFromXmm { dst: g, src }),
        }
        Ok(())
    }

    fn x87_scratch(&self, byte: i32) -> Result<Mem> {
        self.frame.x87_scratch(byte).map(Mem::Frame).ok_or_else(|| {
            diag(
                &self.func.span,
                "internal: x87 operation without a scratch slot",
            )
        })
    }

    fn materialize_f128(&self, bits: u128, code: &mut Vec<MInst>) -> Result<Mem> {
        let (lo, hi) = (self.x87_scratch(0)?, self.x87_scratch(8)?);
        code.push(MInst::MovImm { dst: Reg::Rax, imm: bits as i64 });
        code.push(MInst::Store { addr: lo, src: Reg::Rax, width: ScalarWidth::B8 });
        code.push(MInst::MovImm { dst: Reg::Rax, imm: (bits >> 64) as i64 });
        code.push(MInst::Store { addr: hi, src: Reg::Rax, width: ScalarWidth::B8 });
        Ok(lo)
    }

    fn materialize_f80(&self, x: F80, code: &mut Vec<MInst>) -> Result<Mem> {
        let (lo, hi) = (self.x87_scratch(0)?, self.x87_scratch(8)?);
        code.push(MInst::MovImm { dst: Reg::Rax, imm: x.mant as i64 });
        code.push(MInst::Store { addr: lo, src: Reg::Rax, width: ScalarWidth::B8 });
        code.push(MInst::MovImm { dst: Reg::Rax, imm: i64::from(x.sign_exp) });
        code.push(MInst::Store { addr: hi, src: Reg::Rax, width: ScalarWidth::B2 });
        Ok(lo)
    }

    // Push a float operand onto the x87 stack (legacy `fld` template): a
    // register from its home in its own format, a constant as exact f80.
    fn fld_operand(&self, operand: &VOperand, ty: Type, code: &mut Vec<MInst>) -> Result<()> {
        let (addr, fmt) = match (*operand, ty) {
            (VOperand::Reg(src), Type::F80) => (self.home(src)?, X87Mem::F80),
            (VOperand::Reg(src), _) => {
                use super::regalloc::AllocLoc;
                let width = fwidth(ty, &self.func.span)?;
                let fmt = X87Mem::from_float(width);
                match self.loc_of(src) {
                    AllocLoc::Spill(_) => (self.home(src)?, fmt),
                    AllocLoc::Xmm(x) => {
                        let tmp = self.x87_scratch(0)?;
                        code.push(MInst::FStore { addr: tmp, src: x, width });
                        (tmp, fmt)
                    }
                    AllocLoc::Gpr(g) => {
                        let tmp = self.x87_scratch(0)?;
                        code.push(MInst::MovqToXmm { dst: Xmm::X0, src: g });
                        code.push(MInst::FStore { addr: tmp, src: Xmm::X0, width });
                        (tmp, fmt)
                    }
                }
            }
            (VOperand::FConst(x), _) => {
                (self.materialize_f80(F80::from_f64(x), code)?, X87Mem::F80)
            }
            (VOperand::F80Const(x), Type::F80) => (self.materialize_f80(x, code)?, X87Mem::F80),
            _ => {
                return Err(diag(
                    &self.func.span,
                    &format!("internal: non-float value used as `{ty}`"),
                ));
            }
        };
        code.push(MInst::Fld { addr, fmt });
        Ok(())
    }

    fn fstp_result(&self, dst: VReg, code: &mut Vec<MInst>) -> Result<()> {
        code.push(MInst::Fstp { addr: self.home(dst)?, fmt: X87Mem::F80 });
        Ok(())
    }

    // The call ABI places the environment pointer in rdi and already
    // accounts for the clobbers of libatomic's exception-raising helper.
    fn atomic_fenv(&self, op: AtomicFenv, code: &mut Vec<MInst>) {
        let x87 = Mem::Indirect(Reg::Rdi);
        let mxcsr_saved = Mem::BaseDisp { base: Reg::Rdi, disp: 28 };
        let mxcsr_work = Mem::BaseDisp { base: Reg::Rdi, disp: 32 };
        let word = LoadMode::Narrow { width: NarrowWidth::B4, ext: Extend::Zero };
        const EXCEPTIONS: i32 = 0x3f;
        const MASKS: i32 = EXCEPTIONS << 7;
        match op {
            AtomicFenv::Hold => {
                // fnstenv saves x87 state and masks its traps.
                code.push(MInst::Fnstenv { addr: x87 });
                code.push(MInst::Fnclex);
                code.push(MInst::Stmxcsr { addr: mxcsr_saved });
                code.push(MInst::Load { dst: Reg::Rax, addr: mxcsr_saved, mode: word });
                code.push(MInst::AluImm32 { op: AluOp::Or, dst: Reg::Rax, imm: MASKS });
                code.push(MInst::AluImm32 { op: AluOp::And, dst: Reg::Rax, imm: !EXCEPTIONS });
                code.push(MInst::Store { addr: mxcsr_work, src: Reg::Rax, width: ScalarWidth::B4 });
                code.push(MInst::Ldmxcsr { addr: mxcsr_work });
            }
            AtomicFenv::Clear => {
                code.push(MInst::Fnclex);
                code.push(MInst::Ldmxcsr { addr: mxcsr_work });
            }
            AtomicFenv::Update => {
                code.push(MInst::FnstswAx);
                code.push(MInst::Stmxcsr { addr: mxcsr_work });
                code.push(MInst::Load { dst: Reg::Rdx, addr: mxcsr_work, mode: word });
                code.push(MInst::Fldenv { addr: x87 });
                code.push(MInst::Ldmxcsr { addr: mxcsr_saved });
                code.push(MInst::Alu { op: AluOp::Or, dst: Reg::Rax, src: Reg::Rdx });
                code.push(MInst::AluImm32 { op: AluOp::And, dst: Reg::Rax, imm: EXCEPTIONS });
                code.push(MInst::MovRR { dst: Reg::Rdi, src: Reg::Rax });
                code.push(MInst::Call { callee: "__atomic_feraiseexcept".into() });
            }
        }
    }

    // Pop st(0) into `dst`, truncated toward zero via the control word
    // (legacy `fistp_trunc` template).
    fn fistp_trunc(&self, dst: Mem, code: &mut Vec<MInst>) -> Result<()> {
        let (saved, chop) = (self.x87_scratch(0)?, self.x87_scratch(2)?);
        code.push(MInst::Fnstcw { addr: saved });
        code.push(MInst::Load {
            dst: Reg::Rax,
            addr: saved,
            mode: LoadMode::Narrow { width: NarrowWidth::B2, ext: Extend::Zero },
        });
        code.push(MInst::MovImm { dst: Reg::Rcx, imm: 0x0C00 });
        code.push(MInst::Alu { op: AluOp::Or, dst: Reg::Rax, src: Reg::Rcx });
        code.push(MInst::Store { addr: chop, src: Reg::Rax, width: ScalarWidth::B2 });
        code.push(MInst::Fldcw { addr: chop });
        code.push(MInst::Fstp { addr: dst, fmt: X87Mem::I64 });
        code.push(MInst::Fldcw { addr: saved });
        Ok(())
    }

    // Conversions with an f80 side, as one bundle over the x87 stack
    // (legacy `convert_x87` template).
    fn vconvert_x87(
        &self,
        dst: VReg,
        kind: CastKind,
        val: &VOperand,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        match kind {
            CastKind::SIToF(_) | CastKind::UIToF(_) => {
                let out = self.home(dst)?;
                self.load_operand(val, Reg::Rax, code)?;
                code.push(MInst::Store { addr: out, src: Reg::Rax, width: ScalarWidth::B8 });
                code.push(MInst::Fld { addr: out, fmt: X87Mem::I64 });
                if matches!(kind, CastKind::UIToF(_)) {
                    let done = self.new_label();
                    code.push(MInst::Test { a: Reg::Rax, b: Reg::Rax });
                    code.push(MInst::JmpCc { cc: Cc::Ge, target: done });
                    let two64 = self.materialize_f80(F80::round(false, 1, 64, false), code)?;
                    code.push(MInst::Fld { addr: two64, fmt: X87Mem::F80 });
                    code.push(MInst::FArithP { op: FAluOp::Add });
                    code.push(MInst::Label(done));
                }
                self.fstp_result(dst, code)?;
            }
            CastKind::FToSI(_) => {
                self.fld_operand(val, Type::F80, code)?;
                // fistp_trunc keeps its saved control word at scratch+0 and
                // the chopped word at scratch+2: the result must not land
                // on either, so it goes at scratch+8.
                let tmp = self.x87_scratch(8)?;
                self.fistp_trunc(tmp, code)?;
                code.push(MInst::Load { dst: Reg::Rax, addr: tmp, mode: LoadMode::Qword });
                self.store_result(dst, Reg::Rax, code)?;
            }
            CastKind::FToUI(_) => {
                let (big, done) = (self.new_label(), self.new_label());
                let tmp = self.x87_scratch(8)?;
                self.fld_operand(val, Type::F80, code)?;
                let two63 = self.materialize_f80(F80::round(false, 1, 63, false), code)?;
                code.push(MInst::Fld { addr: two63, fmt: X87Mem::F80 });
                code.push(MInst::Fucomip);
                code.push(MInst::JmpCc { cc: Cc::Be, target: big });
                self.fistp_trunc(tmp, code)?;
                code.push(MInst::Load { dst: Reg::Rax, addr: tmp, mode: LoadMode::Qword });
                code.push(MInst::Jmp(done));
                code.push(MInst::Label(big));
                code.push(MInst::Fld { addr: two63, fmt: X87Mem::F80 });
                code.push(MInst::FArithP { op: FAluOp::Sub });
                self.fistp_trunc(tmp, code)?;
                code.push(MInst::Load { dst: Reg::Rax, addr: tmp, mode: LoadMode::Qword });
                code.push(MInst::MovImm { dst: Reg::Rcx, imm: i64::MIN });
                code.push(MInst::Alu { op: AluOp::Xor, dst: Reg::Rax, src: Reg::Rcx });
                code.push(MInst::Label(done));
                self.store_result(dst, Reg::Rax, code)?;
            }
            CastKind::FExt(from, _) => {
                self.fld_operand(val, from, code)?;
                self.fstp_result(dst, code)?;
            }
            CastKind::FTrunc(_, to) => {
                use super::regalloc::AllocLoc;
                self.fld_operand(val, Type::F80, code)?;
                let width = fwidth(to, &self.func.span)?;
                let fmt = X87Mem::from_float(width);
                let tmp = self.x87_scratch(0)?;
                code.push(MInst::Fstp { addr: tmp, fmt });
                match self.loc_of(dst) {
                    AllocLoc::Xmm(x) => code.push(MInst::FLoad { dst: x, addr: tmp, width }),
                    AllocLoc::Spill(_) => {
                        code.push(MInst::FLoad { dst: Xmm::X0, addr: tmp, width });
                        self.store_xmm_result(dst, width, Xmm::X0, code)?;
                    }
                    AllocLoc::Gpr(_) => {
                        code.push(MInst::Load {
                            dst: Reg::Rax,
                            addr: tmp,
                            mode: LoadMode::from_width(width.scalar_width(), Extend::Zero),
                        });
                        self.store_result(dst, Reg::Rax, code)?;
                    }
                }
            }
            _ => unreachable!("integer conversions are selected in `convert`"),
        }
        Ok(())
    }

    // The 0/1 `rax` of an fcmp from the flags, NaN-aware (legacy template).
    fn vfcmp_result(&self, pred: FPred, cc: Cc, rt: Reg, code: &mut Vec<MInst>) {
        code.push(MInst::SetCc { cc, dst: rt });
        match pred {
            FPred::OEq | FPred::ONe => {
                code.push(MInst::SetCc { cc: Cc::Np, dst: Reg::Rcx });
                code.push(MInst::Alu { op: AluOp::And, dst: rt, src: Reg::Rcx });
            }
            FPred::UNe => {
                code.push(MInst::SetCc { cc: Cc::P, dst: Reg::Rcx });
                code.push(MInst::Alu { op: AluOp::Or, dst: rt, src: Reg::Rcx });
            }
            _ => {}
        }
        code.push(MInst::Extend { dst: rt, src: rt, width: NarrowWidth::B1, ext: Extend::Zero });
    }

    // `rax` (a canonical `u64`) to a float in `xmm0` (legacy template).
    fn vu64_to_float(&self, width: FloatWidth, code: &mut Vec<MInst>) {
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

    // `xmm0` to a `u64` in `rax` (legacy template).
    fn vfloat_to_u64(&self, width: FloatWidth, code: &mut Vec<MInst>) {
        let (big, done) = (self.new_label(), self.new_label());
        code.push(MInst::MovImm { dst: Reg::Rax, imm: width.bits(9223372036854775808.0) });
        code.push(MInst::MovqToXmm { dst: Xmm::X1, src: Reg::Rax });
        code.push(MInst::Comi { width, a: Xmm::X0, b: Xmm::X1, signaling: false });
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

    fn store_result(&self, dst: VReg, src: Reg, code: &mut Vec<MInst>) -> Result<()> {
        use super::regalloc::AllocLoc;
        match self.loc_of(dst) {
            AllocLoc::Gpr(g) => {
                if g != src {
                    code.push(MInst::MovRR { dst: g, src });
                }
            }
            AllocLoc::Spill(_) => {
                code.push(MInst::Store { addr: self.home(dst)?, src, width: SPILL_WIDTH });
            }
            AllocLoc::Xmm(x) => code.push(MInst::MovqToXmm { dst: x, src }),
        }
        Ok(())
    }

    fn local_mem(&self, slot: SlotId) -> Result<Mem> {
        self.frame
            .try_local(slot)
            .map(|loc| loc.mem())
            .ok_or_else(|| diag(&self.func.span, "internal: stack slot out of bounds"))
    }

    fn local_mem_at(&self, slot: SlotId, add: i32) -> Result<Mem> {
        match self.frame.try_local(slot) {
            Some(LocalLoc::Rbp(off)) => Ok(Mem::Frame(FrameOffset::new(off.disp() + add))),
            Some(LocalLoc::Rsp(off)) => Ok(Mem::Outgoing(OutgoingOffset::new(off.disp() + add))),
            None => Err(diag(&self.func.span, "internal: stack slot out of bounds")),
        }
    }

    // Address a local slot from the function body: when dynamic stack
    // allocations may have moved `rsp`, over-aligned slots resolve through
    // the realigned stack pointer saved in the prologue (staged in `rcx`).
    fn body_local_mem_at(&self, slot: SlotId, add: i32, code: &mut Vec<MInst>) -> Result<Mem> {
        match self.frame.try_local(slot) {
            Some(LocalLoc::Rbp(off)) => match off.disp().checked_add(add) {
                Some(disp) => Ok(Mem::Frame(FrameOffset::new(disp))),
                None => {
                    code.push(MInst::LeaFrame { dst: Reg::Rcx, offset: off });
                    code.push(MInst::MovImm { dst: Reg::Rdx, imm: i64::from(add) });
                    code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rcx, src: Reg::Rdx });
                    Ok(Mem::Indirect(Reg::Rcx))
                }
            },
            Some(LocalLoc::Rsp(off)) => {
                if let Some(base) = self.frame.realigned_base() {
                    code.push(MInst::Load {
                        dst: Reg::Rcx,
                        addr: Mem::Frame(base),
                        mode: LoadMode::Qword,
                    });
                    match off.disp().checked_add(add) {
                        Some(disp) => Ok(Mem::BaseDisp { base: Reg::Rcx, disp }),
                        None => {
                            code.push(MInst::AluImm {
                                op: AluOp::Add,
                                dst: Reg::Rcx,
                                imm: off.disp(),
                            });
                            code.push(MInst::MovImm { dst: Reg::Rdx, imm: i64::from(add) });
                            code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rcx, src: Reg::Rdx });
                            Ok(Mem::Indirect(Reg::Rcx))
                        }
                    }
                } else {
                    match off.disp().checked_add(add) {
                        Some(disp) => Ok(Mem::Outgoing(OutgoingOffset::new(disp))),
                        None => {
                            code.push(MInst::LeaRsp { dst: Reg::Rcx, offset: off });
                            code.push(MInst::MovImm { dst: Reg::Rdx, imm: i64::from(add) });
                            code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rcx, src: Reg::Rdx });
                            Ok(Mem::Indirect(Reg::Rcx))
                        }
                    }
                }
            }
            None => Err(diag(&self.func.span, "internal: stack slot out of bounds")),
        }
    }

    // A `va_start`ing function's prologue spills every argument register
    // to the register save area (legacy template).
    fn save_arg_regs(&self, code: &mut Vec<MInst>) {
        let Some(_) = self.frame.reg_save(0) else {
            return;
        };
        let at = |disp: u32| Mem::Frame(self.frame.reg_save(disp as i32).expect("checked above"));
        for (k, &reg) in SysV64::INT_ARG_REGS.iter().enumerate() {
            code.push(MInst::Store { addr: at(8 * k as u32), src: reg, width: ScalarWidth::B8 });
        }
        let skip = self.new_label();
        code.push(MInst::Extend {
            dst: Reg::Rax,
            src: Reg::Rax,
            width: NarrowWidth::B1,
            ext: Extend::Zero,
        });
        code.push(MInst::Test { a: Reg::Rax, b: Reg::Rax });
        code.push(MInst::JmpCc { cc: Cc::E, target: skip });
        for (k, &reg) in SysV64::SSE_ARG_REGS.iter().enumerate() {
            let disp = SysV64::REG_SAVE_GP_END + SysV64::REG_SAVE_FP_SLOT * k as u32;
            // Full-register stores: a `_Float128` (or vector) variadic
            // argument occupies the whole 16-byte save slot, so its upper
            // half survives; narrower floats read only their low bits.
            code.push(MInst::FStore { addr: at(disp), src: reg, width: FloatWidth::F128 });
        }
        code.push(MInst::Label(skip));
    }

    // `rdx = rcx + disp`: the address of a `va_list` tag field.
    fn tag_field(&self, disp: i64, code: &mut Vec<MInst>) {
        code.push(MInst::MovImm { dst: Reg::Rdx, imm: disp });
        code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rdx, src: Reg::Rcx });
    }

    // psABI SS3.5.7 `va_start` (legacy template): offsets past the named
    // register arguments, the overflow area, and the register save area.
    fn resolve_asm_const(&self, op: &VOperand, depth: u8) -> Option<i64> {
        if depth > 6 {
            return None;
        }
        match *op {
            VOperand::Const(v) => Some(v),
            VOperand::Reg(vr) => {
                for inst in self.vfunc.blocks.iter().flat_map(|b| &b.insts) {
                    if inst.dst() != Some(vr) {
                        continue;
                    }
                    return match &inst.kind {
                        VInstKind::Convert { val, .. } => self.resolve_asm_const(val, depth + 1),
                        VInstKind::IBin { op, lhs, rhs, .. } => {
                            let a = self.resolve_asm_const(lhs, depth + 1)?;
                            let b = self.resolve_asm_const(rhs, depth + 1)?;
                            Some(match op {
                                IBinOp::Add => a.wrapping_add(b),
                                IBinOp::Sub => a.wrapping_sub(b),
                                IBinOp::Mul => a.wrapping_mul(b),
                                IBinOp::And => a & b,
                                IBinOp::Or => a | b,
                                IBinOp::Xor => a ^ b,
                                IBinOp::Shl => a.wrapping_shl(b as u32),
                                IBinOp::LShr => ((a as u64).wrapping_shr(b as u32)) as i64,
                                IBinOp::AShr => a.wrapping_shr(b as u32),
                                _ => return None,
                            })
                        }
                        _ => None,
                    };
                }
                None
            }
            _ => None,
        }
    }

    fn resolve_asm_origin(&self, op: &VOperand, depth: u8) -> Option<AsmOrigin> {
        if depth > 4 {
            return None;
        }
        let VOperand::Reg(vr) = *op else {
            return None;
        };
        for inst in self.vfunc.blocks.iter().flat_map(|b| &b.insts) {
            if inst.dst() != Some(vr) {
                continue;
            }
            return match &inst.kind {
                VInstKind::SlotAddr { slot, .. } => Some(AsmOrigin::Slot(*slot)),
                VInstKind::GlobalAddr { global, .. } => Some(AsmOrigin::Global(*global, 0)),
                VInstKind::FuncAddr { func, .. } => Some(AsmOrigin::Func(*func, 0)),
                VInstKind::Convert { val, .. } => self.resolve_asm_origin(val, depth + 1),
                VInstKind::IBin {
                    op: IBinOp::Add, lhs: base, rhs: VOperand::Const(off), ..
                }
                | VInstKind::IBin {
                    op: IBinOp::Add, lhs: VOperand::Const(off), rhs: base, ..
                } => match self.resolve_asm_origin(base, depth + 1)? {
                    AsmOrigin::Global(g, a) => Some(AsmOrigin::Global(g, a.wrapping_add(*off))),
                    AsmOrigin::Func(f, a) => Some(AsmOrigin::Func(f, a.wrapping_add(*off))),
                    AsmOrigin::Slot(_) => None,
                },
                _ => None,
            };
        }
        None
    }

    fn asm_direct_mem(&self, arg: &VOperand) -> Option<(String, Option<FrameOffset>)> {
        match self.resolve_asm_origin(arg, 0)? {
            AsmOrigin::Slot(slot) => match self.frame.try_local(slot) {
                Some(LocalLoc::Rbp(off)) => Some((format!("{}(%rbp)", off.disp()), Some(off))),
                _ => None,
            },
            AsmOrigin::Global(gid, off) => {
                let g = self.globals.get(gid)?;
                if !g.thread_local
                    && ((!self.pic && g.init.is_some())
                        || (!g.weak && g.visibility.is_local_to_dso()))
                {
                    let text = if off == 0 {
                        format!("{}(%rip)", g.name)
                    } else if off > 0 {
                        format!("{}+{off}(%rip)", g.name)
                    } else {
                        format!("{}{off}(%rip)", g.name)
                    };
                    Some((text, None))
                } else {
                    None
                }
            }
            AsmOrigin::Func(..) => None,
        }
    }

    fn prepare_inline_asm(
        &self,
        asm: &crate::types::InlineAsmMeta,
        args: &[VOperand],
        goto_targets: &[(Option<String>, String, LabelId)],
        span: &Span,
        code: &mut Vec<MInst>,
    ) -> Result<(Vec<AsmWriteback>, RegSet)> {
        use super::asm::BoundOperand;
        use super::regalloc::{AllocLoc, asm_reserved_regs};
        use crate::types::{AsmDir, AsmRegClass};

        let (reserved_gprs, reserved_xmms) = asm_reserved_regs(asm);
        if !asm.extended {
            let assembled = super::asm::assemble_inline(&asm.template, span)?;
            code.push(MInst::RawAsm(Box::new(super::machine::RawAsm {
                text: assembled.text,
                bytes: assembled.bytes,
                relocs: assembled.relocs,
                fixups: assembled.fixups,
            })));
            return Ok((Vec::new(), reserved_gprs));
        }

        let mut avail_gprs: u16 = 0;
        for r in reserved_gprs.iter() {
            avail_gprs |= 1u16 << r.code();
        }
        avail_gprs &= !asm.clobbers.gpr_mask;
        let mut avail_xmms: u16 = 0;
        for x in &reserved_xmms {
            avail_xmms |= 1u16 << x.code();
        }
        avail_xmms &= !asm.clobbers.xmm_mask;

        let mut used_out_gprs = 0u16;
        let mut used_in_gprs = 0u16;
        let mut early_gprs = 0u16;
        let mut used_out_xmms = 0u16;
        let mut used_in_xmms = 0u16;
        let mut early_xmms = 0u16;

        // Pre-mark fixed GPRs so general allocation never steals them.
        for op in &asm.outputs {
            if let Some(AsmRegClass::Fixed(c)) = op.constraint.allow_reg {
                used_out_gprs |= 1u16 << c;
                if op.constraint.earlyclobber {
                    early_gprs |= 1u16 << c;
                }
            }
        }
        for op in &asm.inputs {
            if op.constraint.tied_to.is_none()
                && let Some(AsmRegClass::Fixed(c)) = op.constraint.allow_reg
            {
                used_in_gprs |= 1u16 << c;
            }
        }

        let pick_gpr = |rc: AsmRegClass, forbidden: u16| -> Result<u8> {
            let cands: &[u8] = match rc {
                AsmRegClass::Fixed(c) => return Ok(c),
                AsmRegClass::ByteGpr => &[0, 1, 2, 3],
                AsmRegClass::LegacyGpr => &[0, 1, 2, 6, 7, 3],
                AsmRegClass::AnyGpr => &[0, 1, 2, 6, 7, 8, 9, 10, 11, 3, 12, 13, 14, 15],
                AsmRegClass::Xmm => unreachable!(),
            };
            let pool = avail_gprs & !forbidden;
            for &c in cands {
                if pool & (1u16 << c) != 0 {
                    return Ok(c);
                }
            }
            Err(diag(span, "impossible register constraints in `asm`"))
        };
        let pick_xmm = |forbidden: u16| -> Result<u8> {
            let pool = avail_xmms & !forbidden;
            for c in 0u8..8 {
                if pool & (1u16 << c) != 0 {
                    return Ok(c);
                }
            }
            Err(diag(span, "impossible XMM constraints in `asm`"))
        };

        let n_out = asm.outputs.len();
        let total = n_out + asm.inputs.len();
        let mut bound: Vec<BoundOperand> = Vec::with_capacity(total);
        let mut names: Vec<Option<String>> = Vec::with_capacity(total);
        let mut writebacks: Vec<AsmWriteback> = Vec::new();
        let mut mem_base_loads: Vec<(Reg, VOperand)> = Vec::new();
        let mut xmm_loads: Vec<AsmInputLoad> = Vec::new();
        let mut gpr_loads: Vec<AsmInputLoad> = Vec::new();
        let mut extra_inout_count = 0usize;

        // 1. Bind outputs.
        for (i, op) in asm.outputs.iter().enumerate() {
            names.push(op.name.clone());
            if op.constraint.dir == AsmDir::InOut {
                extra_inout_count += 1;
            }
            let arg = args[i];
            if let Some(rc) = op.constraint.allow_reg {
                if rc == AsmRegClass::Xmm {
                    let c = pick_xmm(used_out_xmms | used_in_xmms)?;
                    used_out_xmms |= 1u16 << c;
                    if op.constraint.earlyclobber {
                        early_xmms |= 1u16 << c;
                    }
                    let x = xmm_of_code(c).ok_or_else(|| diag(span, "internal: bad XMM"))?;
                    let slot_off = self.asm_direct_mem(&arg).and_then(|(_, o)| o);
                    if op.constraint.dir == AsmDir::InOut {
                        xmm_loads.push(AsmInputLoad::InOutXmm {
                            dst: x,
                            addr: arg,
                            slot_off,
                            ty: op.ty,
                        });
                    }
                    writebacks.push(AsmWriteback::Xmm { src: x, addr: arg, slot_off, ty: op.ty });
                    bound.push(BoundOperand::Xmm { code: c, ty: op.ty });
                    continue;
                }
                let forbidden_g = used_out_gprs | used_in_gprs;
                let c = match rc {
                    AsmRegClass::Fixed(c) => c,
                    _ => pick_gpr(rc, forbidden_g).or_else(|_| {
                        if !op.constraint.earlyclobber && op.constraint.dir == AsmDir::Out {
                            pick_gpr(rc, used_out_gprs)
                        } else {
                            Err(diag(span, "impossible register constraints in `asm`"))
                        }
                    })?,
                };
                used_out_gprs |= 1u16 << c;
                if op.constraint.earlyclobber {
                    early_gprs |= 1u16 << c;
                }
                let r = reg_of_code(c).ok_or_else(|| diag(span, "internal: bad GPR"))?;
                let slot_off = self.asm_direct_mem(&arg).and_then(|(_, o)| o);
                if op.constraint.dir == AsmDir::InOut {
                    gpr_loads.push(AsmInputLoad::InOutGpr {
                        dst: r,
                        addr: arg,
                        slot_off,
                        ty: op.ty,
                    });
                }
                writebacks.push(AsmWriteback::Gpr { src: r, addr: arg, slot_off, ty: op.ty });
                bound.push(BoundOperand::Gpr { code: c, ty: op.ty });
            } else {
                // Memory-only output (`=m` / `+m`).
                let text = if let Some((direct, _)) = self.asm_direct_mem(&arg) {
                    direct
                } else if let VOperand::Reg(vr) = arg
                    && let AllocLoc::Gpr(g) = self.loc_of(vr)
                    && !reserved_gprs.contains(g)
                {
                    format!("(%{})", g.name64())
                } else {
                    let c = pick_gpr(AsmRegClass::AnyGpr, used_out_gprs | used_in_gprs)?;
                    used_in_gprs |= 1u16 << c;
                    early_gprs |= 1u16 << c;
                    let r = reg_of_code(c).ok_or_else(|| diag(span, "internal: bad GPR"))?;
                    mem_base_loads.push((r, arg));
                    format!("(%{})", r.name64())
                };
                bound.push(BoundOperand::Mem { text, ty: op.ty });
            }
        }

        // 2. Bind inputs.
        for (j, op) in asm.inputs.iter().enumerate() {
            names.push(op.name.clone());
            let arg = args[n_out + j];
            if let Some(out_i) = op.constraint.tied_to {
                match &bound[out_i] {
                    BoundOperand::Gpr { code, .. } => {
                        let r =
                            reg_of_code(*code).ok_or_else(|| diag(span, "internal: bad GPR"))?;
                        gpr_loads.push(AsmInputLoad::ValGpr { dst: r, val: arg, ty: op.ty });
                        bound.push(BoundOperand::Gpr { code: *code, ty: op.ty });
                    }
                    BoundOperand::Xmm { code, .. } => {
                        let x =
                            xmm_of_code(*code).ok_or_else(|| diag(span, "internal: bad XMM"))?;
                        xmm_loads.push(AsmInputLoad::ValXmm { dst: x, val: arg, ty: op.ty });
                        bound.push(BoundOperand::Xmm { code: *code, ty: op.ty });
                    }
                    BoundOperand::Mem { text, .. } => {
                        bound.push(BoundOperand::Mem { text: text.clone(), ty: op.ty });
                    }
                    BoundOperand::Imm { .. } => unreachable!(),
                }
                continue;
            }

            // Try immediate binding when allowed and value is constant/symbol.
            if op.constraint.allow_imm {
                let imm_only = op.constraint.allow_reg.is_none() && !op.constraint.allow_mem;
                if let Some(v) = self.resolve_asm_const(&arg, 0)
                    && (imm_only || i32::try_from(v).is_ok())
                {
                    bound.push(BoundOperand::Imm { sym: None, addend: v, ty: op.ty });
                    continue;
                }
                if !op.constraint.imm_int_only {
                    match self.resolve_asm_origin(&arg, 0) {
                        Some(AsmOrigin::Global(gid, off)) => {
                            let g = self.globals.get(gid).ok_or_else(|| {
                                diag(span, "internal: nonexistent global in `asm`")
                            })?;
                            if !g.thread_local {
                                bound.push(BoundOperand::Imm {
                                    sym: Some(g.name.clone()),
                                    addend: off,
                                    ty: op.ty,
                                });
                                continue;
                            }
                        }
                        Some(AsmOrigin::Func(fid, off)) => {
                            let f = self
                                .decls
                                .get(fid)
                                .ok_or_else(|| diag(span, "internal: nonexistent func in `asm`"))?;
                            bound.push(BoundOperand::Imm {
                                sym: Some(f.name.clone()),
                                addend: off,
                                ty: op.ty,
                            });
                            continue;
                        }
                        _ => {}
                    }
                }
                if imm_only {
                    return Err(diag(
                        span,
                        "impossible constraint in `asm` (expected constant)",
                    ));
                }
            }

            if let Some(rc) = op.constraint.allow_reg {
                if rc == AsmRegClass::Xmm {
                    let c = pick_xmm(used_in_xmms | used_out_xmms)
                        .or_else(|_| pick_xmm(used_in_xmms | early_xmms))?;
                    used_in_xmms |= 1u16 << c;
                    let x = xmm_of_code(c).ok_or_else(|| diag(span, "internal: bad XMM"))?;
                    xmm_loads.push(AsmInputLoad::ValXmm { dst: x, val: arg, ty: op.ty });
                    bound.push(BoundOperand::Xmm { code: c, ty: op.ty });
                    continue;
                }
                let c = match rc {
                    AsmRegClass::Fixed(c) => c,
                    _ => pick_gpr(rc, used_in_gprs | used_out_gprs)
                        .or_else(|_| pick_gpr(rc, used_in_gprs | early_gprs))?,
                };
                used_in_gprs |= 1u16 << c;
                let r = reg_of_code(c).ok_or_else(|| diag(span, "internal: bad GPR"))?;
                gpr_loads.push(AsmInputLoad::ValGpr { dst: r, val: arg, ty: op.ty });
                bound.push(BoundOperand::Gpr { code: c, ty: op.ty });
            } else {
                // Memory-only input (`m`).
                let text = if let Some((direct, _)) = self.asm_direct_mem(&arg) {
                    direct
                } else if let VOperand::Reg(vr) = arg
                    && let AllocLoc::Gpr(g) = self.loc_of(vr)
                    && !reserved_gprs.contains(g)
                {
                    format!("(%{})", g.name64())
                } else {
                    let c = pick_gpr(AsmRegClass::AnyGpr, used_in_gprs | used_out_gprs)
                        .or_else(|_| pick_gpr(AsmRegClass::AnyGpr, used_in_gprs | early_gprs))?;
                    used_in_gprs |= 1u16 << c;
                    let r = reg_of_code(c).ok_or_else(|| diag(span, "internal: bad GPR"))?;
                    mem_base_loads.push((r, arg));
                    format!("(%{})", r.name64())
                };
                bound.push(BoundOperand::Mem { text, ty: op.ty });
            }
        }

        // 3. Emit input loads: XMM first (since `load_xmm_operand` may use rax),
        //    then GPR inputs/inouts and memory base pointers.
        for load in xmm_loads {
            match load {
                AsmInputLoad::ValXmm { dst, val, ty } => {
                    let fw = asm_float_width(ty);
                    if let VOperand::Const(imm) = val {
                        code.push(MInst::MovImm { dst: Reg::Rax, imm });
                        code.push(MInst::MovqToXmm { dst, src: Reg::Rax });
                    } else {
                        self.load_xmm_operand(&val, fw, dst, code)?;
                    }
                }
                AsmInputLoad::InOutXmm { dst, addr, slot_off, ty } => {
                    let fw = asm_float_width(ty);
                    let mem =
                        self.asm_addr_mem(addr, slot_off, reserved_gprs, || Ok(Reg::Rax), code)?;
                    code.push(MInst::FLoad { dst, addr: mem, width: fw });
                }
                _ => unreachable!(),
            }
        }
        for load in gpr_loads {
            match load {
                AsmInputLoad::ValGpr { dst, val, ty } => {
                    self.load_bits_operand(&val, ty, dst, span, code)?;
                }
                AsmInputLoad::InOutGpr { dst, addr, slot_off, ty } => {
                    let mode = asm_load_mode(ty);
                    let mem = self.asm_addr_mem(addr, slot_off, reserved_gprs, || Ok(dst), code)?;
                    code.push(MInst::Load { dst, addr: mem, mode });
                }
                _ => unreachable!(),
            }
        }
        for (dst, addr) in mem_base_loads {
            self.load_operand(&addr, dst, code)?;
        }

        // 4. Expand template and assemble into RawAsm.
        let goto_names: Vec<(Option<String>, String)> = goto_targets
            .iter()
            .map(|(n, lbl, _)| (n.clone(), lbl.clone()))
            .collect();
        let goto_ids: Vec<(String, LabelId)> = goto_targets
            .iter()
            .map(|(_, lbl, id)| (lbl.clone(), *id))
            .collect();
        let expanded = super::asm::expand_template(
            &asm.template,
            &bound,
            &names,
            &goto_names,
            extra_inout_count,
            span,
        )?;
        let assembled = super::asm::assemble_inline_with_gotos(&expanded, &goto_ids, span)?;
        code.push(MInst::RawAsm(Box::new(super::machine::RawAsm {
            text: assembled.text,
            bytes: assembled.bytes,
            relocs: assembled.relocs,
            fixups: assembled.fixups,
        })));
        Ok((writebacks, reserved_gprs))
    }

    fn asm_addr_mem(
        &self,
        addr: VOperand,
        slot_off: Option<FrameOffset>,
        reserved_gprs: RegSet,
        scratch: impl FnOnce() -> Result<Reg>,
        code: &mut Vec<MInst>,
    ) -> Result<Mem> {
        if let Some(off) = slot_off {
            Ok(Mem::Frame(off))
        } else if let VOperand::Reg(vr) = addr
            && let super::regalloc::AllocLoc::Gpr(g) = self.loc_of(vr)
            && !reserved_gprs.contains(g)
        {
            Ok(Mem::Indirect(g))
        } else {
            let s = scratch()?;
            self.load_operand(&addr, s, code)?;
            Ok(Mem::Indirect(s))
        }
    }

    fn emit_asm_writebacks(
        &self,
        writebacks: &[AsmWriteback],
        reserved_gprs: RegSet,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        let mut live_outs: u16 = 0;
        for wb in writebacks {
            if let AsmWriteback::Gpr { src, .. } = *wb {
                live_outs |= 1u16 << src.code();
            }
        }
        let pick_scratch = |live_outs: u16| -> Result<Reg> {
            for r in reserved_gprs
                .iter()
                .chain([Reg::Rax, Reg::Rcx, Reg::Rdx, Reg::Rsi, Reg::Rdi])
            {
                if live_outs & (1u16 << r.code()) == 0 {
                    return Ok(r);
                }
            }
            Err(diag(
                &self.func.span,
                "no scratch register available for `asm` output writeback",
            ))
        };

        for wb in writebacks {
            if let AsmWriteback::Xmm { src, addr, slot_off, ty } = *wb {
                let mem = self.asm_addr_mem(
                    addr,
                    slot_off,
                    reserved_gprs,
                    || pick_scratch(live_outs),
                    code,
                )?;
                code.push(MInst::FStore { addr: mem, src, width: asm_float_width(ty) });
            }
        }
        for wb in writebacks {
            if let AsmWriteback::Gpr { src, addr, slot_off, ty } = *wb {
                let mem = self.asm_addr_mem(
                    addr,
                    slot_off,
                    reserved_gprs,
                    || pick_scratch(live_outs),
                    code,
                )?;
                code.push(MInst::Store { addr: mem, src, width: asm_scalar_width(ty) });
                live_outs &= !(1u16 << src.code());
            }
        }
        Ok(())
    }

    fn vva_start(&self, ap: &VOperand, span: &Span, code: &mut Vec<MInst>) -> Result<()> {
        let save = self
            .frame
            .reg_save(0)
            .ok_or_else(|| diag(span, "internal: va_start without a register save area"))?;
        let (ints, sses) = self.plan.regs_used();
        let gp = ints as i64 * 8;
        let fp = SysV64::REG_SAVE_GP_END as i64 + sses as i64 * SysV64::REG_SAVE_FP_SLOT as i64;
        self.load_operand(ap, Reg::Rcx, code)?;
        for (field, value) in [(SysV64::VA_GP_OFFSET, gp), (SysV64::VA_FP_OFFSET, fp)] {
            self.tag_field(field, code);
            code.push(MInst::MovImm { dst: Reg::Rax, imm: value });
            code.push(MInst::Store {
                addr: Mem::Indirect(Reg::Rdx),
                src: Reg::Rax,
                width: ScalarWidth::B4,
            });
        }
        let overflow = i64::from(SysV64::INCOMING_ARG_BASE)
            + i64::from(self.plan.stack_arg_bytes())
            - i64::from(save.disp());
        code.push(MInst::LeaFrame { dst: Reg::Rax, offset: save });
        code.push(MInst::MovImm { dst: Reg::Rdx, imm: overflow });
        code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rax, src: Reg::Rdx });
        self.tag_field(SysV64::VA_OVERFLOW_ARG_AREA, code);
        code.push(MInst::Store {
            addr: Mem::Indirect(Reg::Rdx),
            src: Reg::Rax,
            width: ScalarWidth::B8,
        });
        code.push(MInst::LeaFrame { dst: Reg::Rax, offset: save });
        self.tag_field(SysV64::VA_REG_SAVE_AREA, code);
        code.push(MInst::Store {
            addr: Mem::Indirect(Reg::Rdx),
            src: Reg::Rax,
            width: ScalarWidth::B8,
        });
        Ok(())
    }

    // psABI SS3.5.7 `va_arg` (legacy template): register arguments come
    // from the save area while offsets leave room, everything else from
    // the overflow area; the argument's address ends up in `rdx`.
    fn vva_arg(
        &self,
        dst: VReg,
        ap: &VOperand,
        param: AbiParam,
        span: &Span,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        let probe = Signature { params: vec![param], ret: None, variadic: false };
        let plan = SysV64
            .classify(&probe)
            .map_err(|e| diag(span, &e.to_string()))?;
        let classes: Vec<bool> = match plan.args()[0] {
            ArgLoc::Reg { .. } => vec![true],
            ArgLoc::RegPair { .. } => vec![true, true],
            ArgLoc::Xmm { .. } | ArgLoc::Float128Agg { .. } => vec![false],
            ArgLoc::AggReg { lo, hi, .. } => [Some(lo), hi]
                .into_iter()
                .flatten()
                .map(|e| matches!(e, Eightbyte::Int(_)))
                .collect(),
            ArgLoc::AggVec { .. } => vec![false],
            ArgLoc::Stack { .. }
            | ArgLoc::Stack128 { .. }
            | ArgLoc::X87 { .. }
            | ArgLoc::Float128Stack { .. }
            | ArgLoc::AggStack { .. }
            | ArgLoc::AggEmpty => Vec::new(),
        };
        let ty = param.ty();
        let buf = match (ty.is_agg(), classes.is_empty()) {
            (true, false) => Some(
                self.frame
                    .ret_bufs
                    .get(&RegId::from(dst))
                    .copied()
                    .ok_or_else(|| {
                        diag(span, "internal: register aggregate va_arg without a buffer")
                    })?,
            ),
            _ => None,
        };
        let gp = (SysV64::VA_GP_OFFSET, SysV64::REG_SAVE_GP_END, 8);
        let fp = (
            SysV64::VA_FP_OFFSET,
            SysV64::REG_SAVE_AREA_SIZE,
            SysV64::REG_SAVE_FP_SLOT,
        );
        let (overflow, done) = (self.new_label(), self.new_label());
        self.load_operand(ap, Reg::Rcx, code)?;
        if !classes.is_empty() {
            let ints = classes.iter().filter(|&&int| int).count() as u32;
            let sses = classes.len() as u32 - ints;
            for ((field, end, step), n) in [(gp, ints), (fp, sses)] {
                if n == 0 {
                    continue;
                }
                self.tag_field(field, code);
                code.push(MInst::Load {
                    dst: Reg::Rax,
                    addr: Mem::Indirect(Reg::Rdx),
                    mode: LoadMode::from_width(ScalarWidth::B4, Extend::Zero),
                });
                let limit = end - step * (n - 1);
                code.push(MInst::MovImm { dst: Reg::Rdi, imm: i64::from(limit) });
                code.push(MInst::Alu { op: AluOp::Cmp, dst: Reg::Rax, src: Reg::Rdi });
                code.push(MInst::JmpCc { cc: Cc::Ae, target: overflow });
            }
            if ty == Type::I128 {
                self.tag_field(SysV64::VA_GP_OFFSET, code);
                code.push(MInst::MovRR { dst: Reg::Rsi, src: Reg::Rdx });
                code.push(MInst::Load {
                    dst: Reg::Rax,
                    addr: Mem::Indirect(Reg::Rsi),
                    mode: LoadMode::from_width(ScalarWidth::B4, Extend::Zero),
                });
                self.tag_field(SysV64::VA_REG_SAVE_AREA, code);
                code.push(MInst::Load {
                    dst: Reg::Rdx,
                    addr: Mem::Indirect(Reg::Rdx),
                    mode: LoadMode::Qword,
                });
                code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rdx, src: Reg::Rax });
                code.push(MInst::AluImm { op: AluOp::Add, dst: Reg::Rax, imm: 16 });
                code.push(MInst::Store {
                    addr: Mem::Indirect(Reg::Rsi),
                    src: Reg::Rax,
                    width: ScalarWidth::B4,
                });
            } else {
                for (j, &int) in classes.iter().enumerate() {
                    let (field, _, step) = if int { gp } else { fp };
                    self.tag_field(field, code);
                    code.push(MInst::MovImm { dst: Reg::Rsi, imm: 0 });
                    code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rsi, src: Reg::Rdx });
                    code.push(MInst::Load {
                        dst: Reg::Rax,
                        addr: Mem::Indirect(Reg::Rsi),
                        mode: LoadMode::from_width(ScalarWidth::B4, Extend::Zero),
                    });
                    self.tag_field(SysV64::VA_REG_SAVE_AREA, code);
                    code.push(MInst::Load {
                        dst: Reg::Rdx,
                        addr: Mem::Indirect(Reg::Rdx),
                        mode: LoadMode::Qword,
                    });
                    code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rdx, src: Reg::Rax });
                    code.push(MInst::MovImm { dst: Reg::Rdi, imm: i64::from(step) });
                    code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rax, src: Reg::Rdi });
                    code.push(MInst::Store {
                        addr: Mem::Indirect(Reg::Rsi),
                        src: Reg::Rax,
                        width: ScalarWidth::B4,
                    });
                    if let Some(buf) = buf {
                        let part = buf.mem_at(8 * j as i32, self.frame.realigned_base(), code);
                        if matches!(plan.args()[0], ArgLoc::AggVec { .. }) {
                            code.push(MInst::FLoad {
                                dst: Xmm::X0,
                                addr: Mem::Indirect(Reg::Rdx),
                                width: FloatWidth::F128,
                            });
                            code.push(MInst::FStore {
                                addr: part,
                                src: Xmm::X0,
                                width: FloatWidth::F128,
                            });
                        } else {
                            code.push(MInst::Load {
                                dst: Reg::R8,
                                addr: Mem::Indirect(Reg::Rdx),
                                mode: LoadMode::Qword,
                            });
                            code.push(MInst::Store {
                                addr: part,
                                src: Reg::R8,
                                width: ScalarWidth::B8,
                            });
                        }
                    }
                }
                if let Some(buf) = buf {
                    buf.lea(Reg::Rdx, self.frame.realigned_base(), code);
                }
            }
            code.push(MInst::Jmp(done));
        }
        code.push(MInst::Label(overflow));
        self.tag_field(SysV64::VA_OVERFLOW_ARG_AREA, code);
        code.push(MInst::MovImm { dst: Reg::Rsi, imm: 0 });
        code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rsi, src: Reg::Rdx });
        code.push(MInst::Load {
            dst: Reg::Rdx,
            addr: Mem::Indirect(Reg::Rsi),
            mode: LoadMode::Qword,
        });
        if param.stack_align() > 8 {
            let align = param.stack_align() as i64;
            code.push(MInst::MovImm { dst: Reg::Rdi, imm: align - 1 });
            code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rdx, src: Reg::Rdi });
            code.push(MInst::MovImm { dst: Reg::Rdi, imm: -align });
            code.push(MInst::Alu { op: AluOp::And, dst: Reg::Rdx, src: Reg::Rdi });
        }
        let advance = ty.size().next_multiple_of(8) as i64;
        code.push(MInst::MovImm { dst: Reg::Rax, imm: advance });
        code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rax, src: Reg::Rdx });
        code.push(MInst::Store {
            addr: Mem::Indirect(Reg::Rsi),
            src: Reg::Rax,
            width: ScalarWidth::B8,
        });
        code.push(MInst::Label(done));
        let at = Mem::Indirect(Reg::Rdx);
        match (ty, FloatWidth::from_type(ty)) {
            (Type::Agg { .. }, _) => self.store_result(dst, Reg::Rdx, code),
            (Type::F80, _) => {
                code.push(MInst::Fld { addr: at, fmt: X87Mem::F80 });
                self.fstp_result(dst, code)
            }
            (Type::I128, _) => {
                code.push(MInst::Load { dst: Reg::Rax, addr: at, mode: LoadMode::Qword });
                code.push(MInst::Load {
                    dst: Reg::Rdx,
                    addr: Mem::BaseDisp { base: Reg::Rdx, disp: 8 },
                    mode: LoadMode::Qword,
                });
                self.store_i128_pair(dst, Reg::Rax, Reg::Rdx, code)
            }
            (_, Some(width)) => {
                code.push(MInst::FLoad { dst: Xmm::X0, addr: at, width });
                self.store_xmm_result(dst, width, Xmm::X0, code)
            }
            (_, None) => {
                let signed = param.sign() == Some(Signedness::Signed);
                let mode = mem_load_mode(ty, signed)
                    .ok_or_else(|| diag(span, &format!("internal: va_arg of `{ty}`")))?;
                code.push(MInst::Load { dst: Reg::Rax, addr: at, mode });
                self.store_result(dst, Reg::Rax, code)
            }
        }
    }

    // A GPR operand read in place: its assigned register when it lives in
    // one, else loaded into `scratch`.
    fn operand_reg(&self, operand: &VOperand, scratch: Reg, code: &mut Vec<MInst>) -> Result<Reg> {
        use super::regalloc::AllocLoc;
        match operand {
            VOperand::Reg(reg) => match self.loc_of(*reg) {
                AllocLoc::Gpr(g) => Ok(g),
                _ => {
                    self.load_operand(operand, scratch, code)?;
                    Ok(scratch)
                }
            },
            other => {
                self.load_operand(other, scratch, code)?;
                Ok(scratch)
            }
        }
    }

    // An XMM operand read in place: its assigned register when it lives in
    // one, else loaded into `scratch`.
    fn operand_xmm(
        &self,
        operand: &VOperand,
        width: FloatWidth,
        scratch: Xmm,
        code: &mut Vec<MInst>,
    ) -> Result<Xmm> {
        use super::regalloc::AllocLoc;
        match operand.reg().map(|r| self.loc_of(r)) {
            Some(AllocLoc::Xmm(x)) => Ok(x),
            _ => {
                self.load_xmm_operand(operand, width, scratch, code)?;
                Ok(scratch)
            }
        }
    }

    // Where a result is computed: the destination's own register, else
    // rax / xmm0 ahead of the store to its spill home.
    fn result_reg(&self, dst: VReg) -> Reg {
        match self.loc_of(dst) {
            super::regalloc::AllocLoc::Gpr(r) => r,
            _ => Reg::Rax,
        }
    }

    fn result_xmm(&self, dst: VReg) -> Xmm {
        match self.loc_of(dst) {
            super::regalloc::AllocLoc::Xmm(x) => x,
            _ => Xmm::X0,
        }
    }

    // The memory operand of a pointer load/store: its folded address, else
    // `[ptr]` through the pointer's register (staged in rcx when it has none).
    fn ptr_mem(&self, addr: &VOperand, key: (usize, usize), code: &mut Vec<MInst>) -> Result<Mem> {
        match self.folded_loads.get(&key) {
            Some(fa) => self.resolve_folded(fa, code),
            None => Ok(Mem::Indirect(self.operand_reg(addr, Reg::Rcx, code)?)),
        }
    }

    // Store a scalar from its own register (GPR, or XMM for a float), or a
    // constant as an immediate when its stored bytes fit one; otherwise
    // its bits stage through rax. `addr` runs after any staging and must
    // leave rax alone.
    fn store_value(
        &self,
        val: &VOperand,
        ty: Type,
        width: ScalarWidth,
        span: &Span,
        code: &mut Vec<MInst>,
        addr: impl FnOnce(&mut Vec<MInst>) -> Result<Mem>,
    ) -> Result<()> {
        use super::regalloc::AllocLoc;
        let bits = match *val {
            VOperand::Const(c) => Some(c),
            VOperand::FConst(x) => Some(fwidth(ty, span)?.bits(x)),
            _ => None,
        };
        // narrower stores keep only the low bytes; a qword sign-extends imm32
        let imm = bits.and_then(|b| match width {
            ScalarWidth::B8 => i32::try_from(b).ok(),
            _ => Some(b as i32),
        });
        if let Some(imm) = imm {
            let addr = addr(code)?;
            code.push(MInst::StoreImm { addr, imm, width });
            return Ok(());
        }
        match (val.reg().map(|r| self.loc_of(r)), FloatWidth::from_type(ty)) {
            (Some(AllocLoc::Xmm(src)), Some(fw)) => {
                let addr = addr(code)?;
                code.push(MInst::FStore { addr, src, width: fw });
            }
            (Some(AllocLoc::Gpr(src)), _) => {
                let addr = addr(code)?;
                code.push(MInst::Store { addr, src, width });
            }
            _ => {
                self.load_bits_operand(val, ty, Reg::Rax, span, code)?;
                let addr = addr(code)?;
                code.push(MInst::Store { addr, src: Reg::Rax, width });
            }
        }
        Ok(())
    }

    fn resolve_folded(&self, fa: &FoldedAddr, code: &mut Vec<MInst>) -> Result<Mem> {
        match fa {
            FoldedAddr::Slot { slot, disp } => match self.frame.try_local(*slot) {
                Some(LocalLoc::Rbp(off))
                    if off.disp().checked_add(*disp).is_none_or(|d| d >= 0) =>
                {
                    // folded displacement would reach rbp: materialize instead
                    code.push(MInst::LeaFrame { dst: Reg::Rcx, offset: off });
                    code.push(MInst::MovImm { dst: Reg::Rdx, imm: i64::from(*disp) });
                    code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rcx, src: Reg::Rdx });
                    Ok(Mem::Indirect(Reg::Rcx))
                }
                Some(LocalLoc::Rsp(off))
                    if self.frame.realigned_base().is_none()
                        && off.disp().checked_add(*disp).is_none_or(|d| d < 0) =>
                {
                    code.push(MInst::LeaRsp { dst: Reg::Rcx, offset: off });
                    code.push(MInst::MovImm { dst: Reg::Rdx, imm: i64::from(*disp) });
                    code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rcx, src: Reg::Rdx });
                    Ok(Mem::Indirect(Reg::Rcx))
                }
                _ => self.body_local_mem_at(*slot, *disp, code),
            },
            FoldedAddr::BaseDisp { base, disp } => {
                let b = self.operand_reg(base, Reg::Rcx, code)?;
                Ok(Mem::BaseDisp { base: b, disp: *disp })
            }
            FoldedAddr::Indexed { base, index, scale } => {
                let b = self.operand_reg(base, Reg::Rcx, code)?;
                let i = self.operand_reg(index, Reg::Rdx, code)?;
                Ok(Mem::Indexed { base: AddrBase::Reg(b), index: i, scale: *scale, disp: 0 })
            }
        }
    }

    fn inst(&self, inst: &VInst, bi: usize, ii: usize, code: &mut Vec<MInst>) -> Result<()> {
        let span = &inst.span;
        match &inst.kind {
            VInstKind::IBin { dst, ty, .. } if self.lea_folds.contains_key(&(bi, ii)) => {
                use super::regalloc::AllocLoc;
                let rt = match self.loc_of(*dst) {
                    AllocLoc::Gpr(r) => r,
                    _ => Reg::Rax,
                };
                let mem = self.resolve_folded(&self.lea_folds[&(bi, ii)], code)?;
                if *ty == Type::I32 {
                    code.push(MInst::Lea32 { dst: rt, addr: mem });
                } else {
                    code.push(MInst::Lea { dst: rt, addr: mem });
                }
                self.store_result(*dst, rt, code)
            }
            VInstKind::IBin { dst, op, lhs, rhs, ty, .. } if *ty == Type::I128 => {
                self.vibin_i128(*dst, *op, lhs, rhs, span, code)
            }
            VInstKind::IBin { dst, op, lhs, rhs, ty, .. } => {
                use super::regalloc::AllocLoc;
                // result register: the assigned GPR, else rax (spilled dst)
                let rt = match self.loc_of(*dst) {
                    AllocLoc::Gpr(r) => r,
                    _ => Reg::Rax,
                };
                let is_i32 = *ty == Type::I32 && !self.keep64_sext_ibin.contains(&(bi, ii));
                let result = match op {
                    IBinOp::SDiv | IBinOp::SRem | IBinOp::UDiv | IBinOp::URem => {
                        self.load_operand(lhs, Reg::Rax, code)?;
                        let src = self.load_rhs(rhs, Reg::Rax, code)?;
                        match (op, is_i32) {
                            (IBinOp::SDiv, true) => {
                                code.push(MInst::Cdq);
                                code.push(MInst::Idiv32 { src });
                                Reg::Rax
                            }
                            (IBinOp::SRem, true) => {
                                code.push(MInst::Cdq);
                                code.push(MInst::Idiv32 { src });
                                Reg::Rdx
                            }
                            (IBinOp::UDiv, true) => {
                                code.push(MInst::Alu32 {
                                    op: AluOp::Xor,
                                    dst: Reg::Rdx,
                                    src: Reg::Rdx,
                                });
                                code.push(MInst::Div32 { src });
                                Reg::Rax
                            }
                            (_, true) => {
                                code.push(MInst::Alu32 {
                                    op: AluOp::Xor,
                                    dst: Reg::Rdx,
                                    src: Reg::Rdx,
                                });
                                code.push(MInst::Div32 { src });
                                Reg::Rdx
                            }
                            (IBinOp::SDiv, false) => {
                                code.push(MInst::Cqo);
                                code.push(MInst::Idiv { src });
                                Reg::Rax
                            }
                            (IBinOp::SRem, false) => {
                                code.push(MInst::Cqo);
                                code.push(MInst::Idiv { src });
                                Reg::Rdx
                            }
                            (IBinOp::UDiv, false) => {
                                code.push(MInst::Alu {
                                    op: AluOp::Xor,
                                    dst: Reg::Rdx,
                                    src: Reg::Rdx,
                                });
                                code.push(MInst::Div { src });
                                Reg::Rax
                            }
                            (_, false) => {
                                code.push(MInst::Alu {
                                    op: AluOp::Xor,
                                    dst: Reg::Rdx,
                                    src: Reg::Rdx,
                                });
                                code.push(MInst::Div { src });
                                Reg::Rdx
                            }
                        }
                    }
                    IBinOp::Shl | IBinOp::AShr | IBinOp::LShr => {
                        let sop = match op {
                            IBinOp::Shl => ShiftOp::Shl,
                            IBinOp::AShr => ShiftOp::Sar,
                            _ => ShiftOp::Shr,
                        };
                        if let VOperand::Const(count) = rhs {
                            if is_i32 {
                                let amount = (*count & 31) as u8;
                                self.load_operand(lhs, rt, code)?;
                                if amount != 0 {
                                    code.push(MInst::ShiftImm32 { op: sop, dst: rt, amount });
                                } else if !self.is_zext32(lhs) {
                                    code.push(MInst::Extend {
                                        dst: rt,
                                        src: rt,
                                        width: NarrowWidth::B4,
                                        ext: Extend::Zero,
                                    });
                                }
                            } else {
                                // the count `shl r, cl` would take, masked alike
                                let amount = (*count & 63) as u8;
                                self.load_operand(lhs, rt, code)?;
                                if amount != 0 {
                                    code.push(MInst::ShiftImm { op: sop, dst: rt, amount });
                                }
                            }
                        } else {
                            self.load_operand(rhs, Reg::Rcx, code)?;
                            self.load_operand(lhs, rt, code)?;
                            if is_i32 {
                                code.push(MInst::Shift32 { op: sop, dst: rt });
                            } else {
                                code.push(MInst::Shift { op: sop, dst: rt });
                            }
                        }
                        rt
                    }
                    IBinOp::Sub if matches!(lhs, VOperand::Const(0)) => {
                        self.load_operand(rhs, rt, code)?;
                        if is_i32 {
                            code.push(MInst::Neg32 { dst: rt });
                        } else {
                            code.push(MInst::Neg { dst: rt });
                        }
                        rt
                    }
                    _ => {
                        use super::regalloc::AllocLoc;
                        let emit_op = |code: &mut Vec<MInst>, src: Reg| match (op, is_i32) {
                            (IBinOp::Add, true) => {
                                code.push(MInst::Alu32 { op: AluOp::Add, dst: rt, src })
                            }
                            (IBinOp::Sub, true) => {
                                code.push(MInst::Alu32 { op: AluOp::Sub, dst: rt, src })
                            }
                            (IBinOp::Mul, true) => code.push(MInst::IMul32 { dst: rt, src }),
                            (IBinOp::And, true) => {
                                code.push(MInst::Alu32 { op: AluOp::And, dst: rt, src })
                            }
                            (IBinOp::Or, true) => {
                                code.push(MInst::Alu32 { op: AluOp::Or, dst: rt, src })
                            }
                            (IBinOp::Xor, true) => {
                                code.push(MInst::Alu32 { op: AluOp::Xor, dst: rt, src })
                            }
                            (IBinOp::Add, false) => {
                                code.push(MInst::Alu { op: AluOp::Add, dst: rt, src })
                            }
                            (IBinOp::Sub, false) => {
                                code.push(MInst::Alu { op: AluOp::Sub, dst: rt, src })
                            }
                            (IBinOp::Mul, false) => code.push(MInst::IMul { dst: rt, src }),
                            (IBinOp::And, false) => {
                                code.push(MInst::Alu { op: AluOp::And, dst: rt, src })
                            }
                            (IBinOp::Or, false) => {
                                code.push(MInst::Alu { op: AluOp::Or, dst: rt, src })
                            }
                            (IBinOp::Xor, false) => {
                                code.push(MInst::Alu { op: AluOp::Xor, dst: rt, src })
                            }
                            _ => unreachable!("div/rem and shifts handled above"),
                        };
                        let imm32_fits = |v: i64| -> Option<i32> {
                            if is_i32 {
                                if i32::try_from(v).is_ok() || u32::try_from(v).is_ok() {
                                    Some(v as i32)
                                } else {
                                    None
                                }
                            } else {
                                i32::try_from(v).ok()
                            }
                        };
                        let emit_lea = |code: &mut Vec<MInst>, addr: Mem| {
                            if is_i32 {
                                code.push(MInst::Lea32 { dst: rt, addr });
                            } else {
                                code.push(MInst::Lea { dst: rt, addr });
                            }
                        };
                        let gpr_of = |op: &VOperand| match op {
                            VOperand::Reg(r) => match self.loc_of(*r) {
                                AllocLoc::Gpr(g) => Some(g),
                                _ => None,
                            },
                            _ => None,
                        };
                        let commutative = matches!(
                            op,
                            IBinOp::Add | IBinOp::Mul | IBinOp::And | IBinOp::Or | IBinOp::Xor
                        );
                        let lhs_gpr = gpr_of(lhs);
                        let rhs_gpr = gpr_of(rhs);
                        let rhs_in_rt = rhs_gpr == Some(rt);
                        let lhs_in_rt = lhs_gpr == Some(rt);
                        if *op == IBinOp::Mul
                            && let Some((other, c)) = match (lhs, rhs) {
                                (other, VOperand::Const(c)) | (VOperand::Const(c), other)
                                    if matches!(c, 2 | 3 | 4 | 5 | 8 | 9) =>
                                {
                                    Some((other, *c))
                                }
                                _ => None,
                            }
                        {
                            if let Some(scale) = match c {
                                2 => Some(Scale::One),
                                3 => Some(Scale::Two),
                                5 => Some(Scale::Four),
                                9 => Some(Scale::Eight),
                                _ => None,
                            } {
                                let src = self.operand_reg(other, rt, code)?;
                                emit_lea(
                                    code,
                                    Mem::Indexed {
                                        base: AddrBase::Reg(src),
                                        index: src,
                                        scale,
                                        disp: 0,
                                    },
                                );
                            } else {
                                let amount = if c == 4 { 2 } else { 3 };
                                self.load_operand(other, rt, code)?;
                                if is_i32 {
                                    code.push(MInst::ShiftImm32 {
                                        op: ShiftOp::Shl,
                                        dst: rt,
                                        amount,
                                    });
                                } else {
                                    code.push(MInst::ShiftImm {
                                        op: ShiftOp::Shl,
                                        dst: rt,
                                        amount,
                                    });
                                }
                            }
                        } else if *op == IBinOp::Add
                            && !lhs_in_rt
                            && !rhs_in_rt
                            && let Some((base, disp)) = match (lhs, rhs) {
                                (_, VOperand::Const(c)) => lhs_gpr.zip(imm32_fits(*c)),
                                (VOperand::Const(c), _) => rhs_gpr.zip(imm32_fits(*c)),
                                _ => None,
                            }
                        {
                            emit_lea(code, Mem::BaseDisp { base, disp });
                        } else if *op == IBinOp::Sub
                            && !lhs_in_rt
                            && let (Some(base), VOperand::Const(c)) = (lhs_gpr, rhs)
                            && let Some(disp) = c.checked_neg().and_then(|n| i32::try_from(n).ok())
                        {
                            emit_lea(code, Mem::BaseDisp { base, disp });
                        } else if *op == IBinOp::Add
                            && !lhs_in_rt
                            && !rhs_in_rt
                            && (lhs_gpr.is_some() || rhs_gpr.is_some())
                            && !matches!(lhs, VOperand::Const(_))
                            && !matches!(rhs, VOperand::Const(_))
                        {
                            let (base, index) = match (lhs_gpr, rhs_gpr) {
                                (Some(a), Some(b)) => (a, b),
                                (Some(a), None) => (a, self.load_rhs(rhs, rt, code)?),
                                (None, Some(b)) => (b, self.load_rhs(lhs, rt, code)?),
                                (None, None) => unreachable!(),
                            };
                            emit_lea(
                                code,
                                Mem::Indexed {
                                    base: AddrBase::Reg(base),
                                    index,
                                    scale: Scale::One,
                                    disp: 0,
                                },
                            );
                        } else if commutative && rhs_in_rt {
                            // rt already holds the rhs; fold lhs in from the
                            // other side (commutative ops only)
                            let src = self.load_rhs(lhs, rt, code)?;
                            emit_op(code, src);
                        } else if let VOperand::Const(imm) = rhs
                            && let Some(imm) = imm32_fits(*imm)
                            && *op == IBinOp::Mul
                        {
                            // three-operand form: lhs is read in place
                            let src = self.operand_reg(lhs, rt, code)?;
                            if is_i32 {
                                code.push(MInst::IMulImm32 { dst: rt, src, imm });
                            } else {
                                code.push(MInst::IMulImm { dst: rt, src, imm });
                            }
                        } else if let VOperand::Const(imm) = rhs
                            && let Some(imm) = imm32_fits(*imm)
                        {
                            self.load_operand(lhs, rt, code)?;
                            let aop = match op {
                                IBinOp::Add => AluOp::Add,
                                IBinOp::Sub => AluOp::Sub,
                                IBinOp::And => AluOp::And,
                                IBinOp::Or => AluOp::Or,
                                _ => AluOp::Xor,
                            };
                            if is_i32 {
                                code.push(MInst::AluImm32 { op: aop, dst: rt, imm });
                            } else {
                                code.push(MInst::AluImm { op: aop, dst: rt, imm });
                            }
                        } else {
                            let src = self.load_rhs(rhs, rt, code)?;
                            self.load_operand(lhs, rt, code)?;
                            emit_op(code, src);
                        }
                        rt
                    }
                };
                self.store_result(*dst, result, code)
            }
            VInstKind::ICmp { dst, pred, lhs, rhs, ty } if *ty == Type::I128 => {
                self.vicmp_i128(*dst, *pred, lhs, rhs, code)
            }
            VInstKind::ICmp { dst, pred, lhs, rhs, .. } => {
                self.int_compare(lhs, rhs, code)?;
                let rt = match self.loc_of(*dst) {
                    super::regalloc::AllocLoc::Gpr(r) => r,
                    _ => Reg::Rax,
                };
                code.push(MInst::SetCc { cc: cc_of(*pred), dst: rt });
                code.push(MInst::Extend {
                    dst: rt,
                    src: rt,
                    width: NarrowWidth::B1,
                    ext: Extend::Zero,
                });
                self.store_result(*dst, rt, code)
            }
            VInstKind::Convert { dst, kind, val }
                if matches!(
                    kind.float_sides(),
                    (Some(Type::F80), _) | (_, Some(Type::F80))
                ) =>
            {
                self.vconvert_x87(*dst, *kind, val, code)
            }
            VInstKind::Convert { dst, kind, val } if kind.takes_i128() || kind.returns_i128() => {
                self.vconvert_i128(*dst, *kind, val, code)
            }
            VInstKind::Convert { dst, kind, val } => match *kind {
                CastKind::UIToF(t) => {
                    let width = fwidth(t, span)?;
                    self.load_operand(val, Reg::Rax, code)?;
                    self.vu64_to_float(width, code);
                    self.store_xmm_result(*dst, width, Xmm::X0, code)
                }
                CastKind::SIToF(t) => {
                    let width = fwidth(t, span)?;
                    let src = self.operand_reg(val, Reg::Rax, code)?;
                    let dx = self.result_xmm(*dst);
                    code.push(MInst::CvtIntToF { width, dst: dx, src });
                    self.store_xmm_result(*dst, width, dx, code)
                }
                CastKind::FToUI(t) => {
                    let width = fwidth(t, span)?;
                    self.load_xmm_operand(val, width, Xmm::X0, code)?;
                    self.vfloat_to_u64(width, code);
                    self.store_result(*dst, Reg::Rax, code)
                }
                CastKind::FToSI(t) => {
                    let width = fwidth(t, span)?;
                    let src = self.operand_xmm(val, width, Xmm::X0, code)?;
                    let rt = self.result_reg(*dst);
                    code.push(MInst::CvtFToInt { width, dst: rt, src });
                    self.store_result(*dst, rt, code)
                }
                CastKind::FExt(from, to) | CastKind::FTrunc(from, to) => {
                    let (fw, tw) = (fwidth(from, span)?, fwidth(to, span)?);
                    let src = self.operand_xmm(val, fw, Xmm::X0, code)?;
                    let dx = self.result_xmm(*dst);
                    code.push(MInst::CvtFToF { to: tw, dst: dx, src });
                    self.store_xmm_result(*dst, tw, dx, code)
                }
                int_kind => {
                    let redundant = match int_kind {
                        CastKind::Zext32 => self.is_zext32(val),
                        CastKind::Sext32 => self.is_sext32(val),
                        _ => false,
                    };
                    let rt = self.result_reg(*dst);
                    let src = self.operand_reg(val, rt, code)?;
                    if redundant {
                        match self.loc_of(*dst) {
                            super::regalloc::AllocLoc::Spill(_) => {
                                self.store_result(*dst, src, code)
                            }
                            _ => {
                                if rt != src {
                                    if int_kind == CastKind::Zext32 {
                                        code.push(MInst::Extend {
                                            dst: rt,
                                            src,
                                            width: NarrowWidth::B4,
                                            ext: Extend::Zero,
                                        });
                                    } else {
                                        code.push(MInst::MovRR { dst: rt, src });
                                    }
                                }
                                Ok(())
                            }
                        }
                    } else {
                        let (width, ext) = extend_of(int_kind);
                        code.push(MInst::Extend { dst: rt, src, width, ext });
                        self.store_result(*dst, rt, code)
                    }
                }
            },
            VInstKind::Load { dst, slot, ty, signed } if *ty == Type::F80 => {
                let addr = self.body_local_mem_at(*slot, 0, code)?;
                code.push(MInst::Fld { addr, fmt: X87Mem::F80 });
                self.fstp_result(*dst, code)
            }
            VInstKind::Load { dst, slot, ty, .. } if *ty == Type::F128 => {
                use super::regalloc::AllocLoc;
                if let Some(&(ploc, _)) = self.precolored.get(slot) {
                    match (self.loc_of(*dst), ploc) {
                        (AllocLoc::Xmm(x), AllocLoc::Xmm(a)) => {
                            if x != a {
                                code.push(MInst::FMov { dst: x, src: a, width: FloatWidth::F128 });
                            }
                        }
                        (AllocLoc::Spill(_), AllocLoc::Xmm(a)) => {
                            let addr = self.home(*dst)?;
                            code.push(MInst::FStore { addr, src: a, width: FloatWidth::F128 });
                        }
                        _ => return Err(diag(span, "internal: _Float128 parameter home mismatch")),
                    }
                    return Ok(());
                }
                let addr = self.body_local_mem_at(*slot, 0, code)?;
                match self.loc_of(*dst) {
                    AllocLoc::Xmm(x) => {
                        code.push(MInst::FLoad { dst: x, addr, width: FloatWidth::F128 })
                    }
                    _ => {
                        code.push(MInst::FLoad { dst: Xmm::X0, addr, width: FloatWidth::F128 });
                        let dst_addr = self.home(*dst)?;
                        code.push(MInst::FStore {
                            addr: dst_addr,
                            src: Xmm::X0,
                            width: FloatWidth::F128,
                        });
                    }
                }
                Ok(())
            }
            VInstKind::Load { dst, slot, ty, .. } if *ty == Type::I128 => {
                let m0 = self.body_local_mem_at(*slot, 0, code)?;
                code.push(MInst::Load { dst: Reg::Rax, addr: m0, mode: LoadMode::Qword });
                let m8 = self.body_local_mem_at(*slot, 8, code)?;
                code.push(MInst::Load { dst: Reg::Rdx, addr: m8, mode: LoadMode::Qword });
                self.store_i128_pair(*dst, Reg::Rax, Reg::Rdx, code)
            }
            VInstKind::Load { dst, slot, ty, signed } => {
                use super::regalloc::AllocLoc;
                let mode = mem_load_mode(*ty, *signed)
                    .ok_or_else(|| diag(span, "unsupported scalar load type (TBD)"))?;
                if let Some(&(ploc, _pass)) = self.precolored.get(slot) {
                    // the slot was never homed: move from the argument register,
                    // canonicalizing exactly as a homing load would (narrow
                    // arguments arrive with garbage above their low bits)
                    let extend = |reg: Reg, code: &mut Vec<MInst>| {
                        if let LoadMode::Narrow { width, ext } = mode {
                            code.push(MInst::Extend { dst: reg, src: reg, width, ext });
                        }
                    };
                    match (self.loc_of(*dst), ploc) {
                        (AllocLoc::Gpr(g), AllocLoc::Gpr(a)) => {
                            if g != a {
                                code.push(MInst::MovRR { dst: g, src: a });
                            }
                            extend(g, code);
                        }
                        (AllocLoc::Spill(_), AllocLoc::Gpr(a)) => {
                            code.push(MInst::MovRR { dst: Reg::Rax, src: a });
                            extend(Reg::Rax, code);
                            code.push(MInst::Store {
                                addr: self.home(*dst)?,
                                src: Reg::Rax,
                                width: SPILL_WIDTH,
                            });
                        }
                        (AllocLoc::Xmm(x), AllocLoc::Xmm(a)) => {
                            if x != a {
                                code.push(MInst::FMov {
                                    dst: x,
                                    src: a,
                                    width: fwidth(*ty, span)?,
                                });
                            }
                        }
                        (AllocLoc::Spill(_), AllocLoc::Xmm(a)) => {
                            let width = fwidth(*ty, span)?;
                            code.push(MInst::FStore { addr: self.home(*dst)?, src: a, width });
                        }
                        _ => {
                            return Err(diag(span, "internal: precolored load class mismatch"));
                        }
                    }
                    return Ok(());
                }
                let addr = self.body_local_mem_at(*slot, 0, code)?;
                match self.loc_of(*dst) {
                    AllocLoc::Gpr(g) => code.push(MInst::Load { dst: g, addr, mode }),
                    AllocLoc::Xmm(x) => {
                        code.push(MInst::FLoad { dst: x, addr, width: fwidth(*ty, span)? })
                    }
                    AllocLoc::Spill(_) => {
                        code.push(MInst::Load { dst: Reg::Rax, addr, mode });
                        self.store_result(*dst, Reg::Rax, code)?;
                    }
                }
                Ok(())
            }
            VInstKind::Store { slot, val, ty } if *ty == Type::F80 => {
                self.fld_operand(val, Type::F80, code)?;
                let addr = self.body_local_mem_at(*slot, 0, code)?;
                code.push(MInst::Fstp { addr, fmt: X87Mem::F80 });
                Ok(())
            }
            VInstKind::Store { slot, val, ty } if *ty == Type::F128 => {
                self.load_xmm_operand(val, FloatWidth::F128, Xmm::X0, code)?;
                let addr = self.body_local_mem_at(*slot, 0, code)?;
                code.push(MInst::FStore { addr, src: Xmm::X0, width: FloatWidth::F128 });
                Ok(())
            }
            VInstKind::Store { slot, val, ty } if *ty == Type::I128 => {
                self.load_i128_pair(val, Reg::Rax, Reg::Rdx, code)?;
                let m0 = self.body_local_mem_at(*slot, 0, code)?;
                code.push(MInst::Store { addr: m0, src: Reg::Rax, width: ScalarWidth::B8 });
                let m8 = self.body_local_mem_at(*slot, 8, code)?;
                code.push(MInst::Store { addr: m8, src: Reg::Rdx, width: ScalarWidth::B8 });
                Ok(())
            }
            VInstKind::Store { slot, val, ty } => {
                let width = mem_width(*ty)
                    .ok_or_else(|| diag(span, "unsupported scalar store type (TBD)"))?;
                self.store_value(val, *ty, width, span, code, |code| {
                    self.body_local_mem_at(*slot, 0, code)
                })
            }
            VInstKind::SlotAddr { dst, slot } => {
                use super::regalloc::AllocLoc;
                let rt = match self.loc_of(*dst) {
                    AllocLoc::Gpr(r) => r,
                    _ => Reg::Rax,
                };
                match self.frame.try_local(*slot) {
                    Some(LocalLoc::Rbp(offset)) => code.push(MInst::LeaFrame { dst: rt, offset }),
                    Some(LocalLoc::Rsp(offset)) => {
                        if let Some(base) = self.frame.realigned_base() {
                            code.push(MInst::Load {
                                dst: rt,
                                addr: Mem::Frame(base),
                                mode: LoadMode::Qword,
                            });
                            if offset.disp() != 0 {
                                code.push(MInst::Lea {
                                    dst: rt,
                                    addr: Mem::BaseDisp { base: rt, disp: offset.disp() },
                                });
                            }
                        } else {
                            code.push(MInst::LeaRsp { dst: rt, offset });
                        }
                    }
                    None => {
                        return Err(diag(span, "internal: stack slot out of bounds"));
                    }
                }
                self.store_result(*dst, rt, code)
            }
            VInstKind::FrameAddr { dst } => {
                let rt = match self.loc_of(*dst) {
                    super::regalloc::AllocLoc::Gpr(r) => r,
                    _ => Reg::Rax,
                };
                code.push(MInst::ReadRbp(rt));
                self.store_result(*dst, rt, code)
            }
            VInstKind::FuncAddr { dst, func } => {
                use super::regalloc::AllocLoc;
                let rt = match self.loc_of(*dst) {
                    AllocLoc::Gpr(r) => r,
                    _ => Reg::Rax,
                };
                let decl = &self.decls[*func];
                let sym = decl.name.clone();
                if !decl.weak && !decl.emission.ifunc && decl.visibility.is_local_to_dso() {
                    code.push(MInst::LeaSymbol { dst: rt, sym });
                } else {
                    code.push(MInst::LoadGot { dst: rt, sym });
                }
                self.store_result(*dst, rt, code)
            }
            VInstKind::BlockAddr { dst, block } => {
                use super::regalloc::AllocLoc;
                let rt = match self.loc_of(*dst) {
                    AllocLoc::Gpr(r) => r,
                    _ => Reg::Rax,
                };
                code.push(MInst::LeaLabel { dst: rt, target: LabelId::from(*block) });
                self.store_result(*dst, rt, code)
            }
            VInstKind::GlobalAddr { dst, global } => {
                use super::regalloc::AllocLoc;
                let rt = match self.loc_of(*dst) {
                    AllocLoc::Gpr(r) => r,
                    _ => Reg::Rax,
                };
                let g = self
                    .globals
                    .get(*global)
                    .ok_or_else(|| diag(span, "internal: reference to nonexistent global"))?;
                let sym = g.name.clone();
                if g.thread_local {
                    use crate::types::TlsModel;
                    let model = g.emission.tls_model.unwrap_or(if g.init.is_some() {
                        TlsModel::LocalExec
                    } else {
                        TlsModel::InitialExec
                    });
                    match model {
                        TlsModel::LocalExec => {
                            code.push(MInst::LoadThreadPtr { dst: rt });
                            code.push(MInst::AddTlsOffset { dst: rt, sym });
                        }
                        TlsModel::InitialExec => {
                            code.push(MInst::LoadThreadPtr { dst: Reg::Rcx });
                            code.push(MInst::LoadGotTls { dst: rt, sym });
                            code.push(MInst::Alu { op: AluOp::Add, dst: rt, src: Reg::Rcx });
                        }
                        TlsModel::Dynamic => {
                            code.push(MInst::CallTlsDesc { sym });
                            code.push(MInst::LoadThreadPtr { dst: Reg::Rcx });
                            code.push(MInst::Alu { op: AluOp::Add, dst: Reg::Rax, src: Reg::Rcx });
                            return self.store_result(*dst, Reg::Rax, code);
                        }
                    }
                } else if (!self.pic && g.init.is_some())
                    || (!g.weak && g.visibility.is_local_to_dso())
                {
                    code.push(MInst::LeaSymbol { dst: rt, sym });
                } else {
                    code.push(MInst::LoadGot { dst: rt, sym });
                }
                self.store_result(*dst, rt, code)
            }
            VInstKind::LoadPtr { dst, addr, ty, signed } if *ty == Type::F80 => {
                let mem = self.ptr_mem(addr, (bi, ii), code)?;
                code.push(MInst::Fld { addr: mem, fmt: X87Mem::F80 });
                self.fstp_result(*dst, code)
            }
            VInstKind::LoadPtr { dst, addr, ty, .. } if *ty == Type::F128 => {
                use super::regalloc::AllocLoc;
                let mem = self.ptr_mem(addr, (bi, ii), code)?;
                match self.loc_of(*dst) {
                    AllocLoc::Xmm(x) => {
                        code.push(MInst::FLoad { dst: x, addr: mem, width: FloatWidth::F128 })
                    }
                    _ => {
                        code.push(MInst::FLoad {
                            dst: Xmm::X0,
                            addr: mem,
                            width: FloatWidth::F128,
                        });
                        let dst_addr = self.home(*dst)?;
                        code.push(MInst::FStore {
                            addr: dst_addr,
                            src: Xmm::X0,
                            width: FloatWidth::F128,
                        });
                    }
                }
                Ok(())
            }
            VInstKind::LoadPtr { dst, addr, ty, .. } if *ty == Type::I128 => {
                let base = self.operand_reg(addr, Reg::Rcx, code)?;
                code.push(MInst::Load {
                    dst: Reg::Rax,
                    addr: Mem::Indirect(base),
                    mode: LoadMode::Qword,
                });
                code.push(MInst::Load {
                    dst: Reg::Rdx,
                    addr: Mem::BaseDisp { base, disp: 8 },
                    mode: LoadMode::Qword,
                });
                self.store_i128_pair(*dst, Reg::Rax, Reg::Rdx, code)
            }
            VInstKind::LoadPtr { dst, addr, ty, signed } => {
                use super::regalloc::AllocLoc;
                let mode = mem_load_mode(*ty, *signed)
                    .ok_or_else(|| diag(span, "unsupported scalar load type (TBD)"))?;
                let mem = self.ptr_mem(addr, (bi, ii), code)?;
                match self.loc_of(*dst) {
                    AllocLoc::Gpr(g) => code.push(MInst::Load { dst: g, addr: mem, mode }),
                    AllocLoc::Xmm(x) => {
                        code.push(MInst::FLoad { dst: x, addr: mem, width: fwidth(*ty, span)? })
                    }
                    AllocLoc::Spill(_) => {
                        code.push(MInst::Load { dst: Reg::Rax, addr: mem, mode });
                        self.store_result(*dst, Reg::Rax, code)?;
                    }
                }
                Ok(())
            }
            VInstKind::StorePtr { addr, val, ty } if *ty == Type::F128 => {
                self.load_xmm_operand(val, FloatWidth::F128, Xmm::X0, code)?;
                let mem = self.ptr_mem(addr, (bi, ii), code)?;
                code.push(MInst::FStore { addr: mem, src: Xmm::X0, width: FloatWidth::F128 });
                Ok(())
            }
            VInstKind::StorePtr { addr, val, ty } if *ty == Type::F80 => {
                self.fld_operand(val, Type::F80, code)?;
                let mem = self.ptr_mem(addr, (bi, ii), code)?;
                code.push(MInst::Fstp { addr: mem, fmt: X87Mem::F80 });
                Ok(())
            }
            VInstKind::StorePtr { addr, val, ty } if *ty == Type::I128 => {
                self.load_i128_pair(val, Reg::Rax, Reg::Rdx, code)?;
                let base = self.operand_reg(addr, Reg::Rcx, code)?;
                code.push(MInst::Store {
                    addr: Mem::Indirect(base),
                    src: Reg::Rax,
                    width: ScalarWidth::B8,
                });
                code.push(MInst::Store {
                    addr: Mem::BaseDisp { base, disp: 8 },
                    src: Reg::Rdx,
                    width: ScalarWidth::B8,
                });
                Ok(())
            }
            VInstKind::StorePtr { addr, val, ty } => {
                let width = mem_width(*ty)
                    .ok_or_else(|| diag(span, "unsupported scalar store type (TBD)"))?;
                self.store_value(val, *ty, width, span, code, |code| {
                    self.ptr_mem(addr, (bi, ii), code)
                })
            }
            VInstKind::FBin { dst, op, lhs, rhs, ty, .. } if *ty == Type::F80 => {
                self.fld_operand(lhs, Type::F80, code)?;
                self.fld_operand(rhs, Type::F80, code)?;
                let op = match op {
                    FBinOp::Add => FAluOp::Add,
                    FBinOp::Sub => FAluOp::Sub,
                    FBinOp::Mul => FAluOp::Mul,
                    FBinOp::Div => FAluOp::Div,
                };
                code.push(MInst::FArithP { op });
                self.fstp_result(*dst, code)
            }
            VInstKind::FBin { dst, op, lhs, rhs, ty, .. } => {
                use super::regalloc::AllocLoc;
                let width = fwidth(*ty, span)?;
                let dx = match self.loc_of(*dst) {
                    AllocLoc::Xmm(x) => x,
                    _ => Xmm::X0,
                };
                let src = self.load_rhs_xmm(rhs, dx, width, code)?;
                self.load_xmm_operand(lhs, width, dx, code)?;
                let op = match op {
                    FBinOp::Add => FAluOp::Add,
                    FBinOp::Sub => FAluOp::Sub,
                    FBinOp::Mul => FAluOp::Mul,
                    FBinOp::Div => FAluOp::Div,
                };
                code.push(MInst::FAlu { op, width, dst: dx, src });
                self.store_xmm_result(*dst, width, dx, code)
            }
            VInstKind::FCmp { dst, pred, lhs, rhs, ty, .. } if *ty == Type::F80 => {
                let (swap, cc) = fcmp_flags(*pred);
                let (a, b) = if swap { (rhs, lhs) } else { (lhs, rhs) };
                self.fld_operand(b, Type::F80, code)?;
                self.fld_operand(a, Type::F80, code)?;
                code.push(if pred.signaling() {
                    MInst::Fcomip
                } else {
                    MInst::Fucomip
                });
                code.push(MInst::FPop);
                let rt = match self.loc_of(*dst) {
                    super::regalloc::AllocLoc::Gpr(r) => r,
                    _ => Reg::Rax,
                };
                self.vfcmp_result(*pred, cc, rt, code);
                self.store_result(*dst, rt, code)
            }
            VInstKind::FCmp { dst, pred, lhs, rhs, ty, .. } => {
                let cc = self.float_compare(*pred, lhs, rhs, fwidth(*ty, span)?, code)?;
                let rt = match self.loc_of(*dst) {
                    super::regalloc::AllocLoc::Gpr(r) => r,
                    _ => Reg::Rax,
                };
                self.vfcmp_result(*pred, cc, rt, code);
                self.store_result(*dst, rt, code)
            }
            VInstKind::FNeg { dst, val, ty, .. } if *ty == Type::F80 => {
                self.fld_operand(val, Type::F80, code)?;
                code.push(MInst::Fchs);
                self.fstp_result(*dst, code)
            }
            VInstKind::FNeg { dst, val, ty, .. } => {
                let mask = match fwidth(*ty, span)? {
                    FloatWidth::F32 => 0x8000_0000,
                    FloatWidth::F64 => i64::MIN,
                    FloatWidth::F128 | FloatWidth::F16 => 0,
                };
                self.load_bits_operand(val, *ty, Reg::Rax, span, code)?;
                code.push(MInst::MovImm { dst: Reg::Rcx, imm: mask });
                code.push(MInst::Alu { op: AluOp::Xor, dst: Reg::Rax, src: Reg::Rcx });
                self.store_result(*dst, Reg::Rax, code)
            }
            VInstKind::Copy { dst, src, size } => {
                if self.alloc.is_some() {
                    // stage the source through rax first: loading it into
                    // rsi could clobber the destination address held in rsi
                    // (and symmetrically for rdi)
                    self.load_operand(src, Reg::Rax, code)?;
                    self.load_operand(dst, Reg::Rdi, code)?;
                    code.push(MInst::MovRR { dst: Reg::Rsi, src: Reg::Rax });
                } else {
                    self.load_operand(src, Reg::Rsi, code)?;
                    self.load_operand(dst, Reg::Rdi, code)?;
                }
                emit_block_copy(*size, code);
                Ok(())
            }
            VInstKind::Call { dst, callee, args, varargs } => {
                let sig = callee
                    .sig(self.decls)
                    .expect("planned above")
                    .at_call(varargs);
                let call_plan = &self.call_plans[&sig];
                if args.len() != call_plan.args().len() {
                    return Err(diag(
                        span,
                        "internal: call argument count does not match ABI plan",
                    ));
                }
                // Aggregates first (legacy order): stack ones copied whole
                // into the outgoing area, register ones into the stage.
                let mut staged = 0;
                let mut stage_at = Vec::new();
                for (i, loc) in call_plan.args().iter().enumerate() {
                    let (dst, size) = match *loc {
                        ArgLoc::AggStack { offset, size } => {
                            (Mem::Outgoing(OutgoingOffset::new(offset as i32)), size)
                        }
                        ArgLoc::AggReg { hi, size, .. } => {
                            stage_at.push((i, staged));
                            let dst = Mem::Frame(self.frame.stage(staged));
                            staged += 1 + usize::from(hi.is_some());
                            (dst, size)
                        }
                        ArgLoc::AggVec { size, .. } => {
                            stage_at.push((i, staged));
                            let dst = Mem::Frame(self.frame.stage(staged));
                            staged += 2;
                            (dst, size)
                        }
                        _ => continue,
                    };
                    self.load_operand(&args[i], Reg::Rsi, code)?;
                    code.push(MInst::Lea { dst: Reg::Rdi, addr: dst });
                    emit_block_copy(size as usize, code);
                }
                let params = &sig.params;
                for (i, offset) in call_plan.x87_args() {
                    self.fld_operand(&args[i], Type::F80, code)?;
                    let addr = Mem::Outgoing(self.frame.outgoing_x87(offset));
                    code.push(MInst::Fstp { addr, fmt: X87Mem::F80 });
                }
                for (i, offset) in call_plan.float128_stack_args() {
                    self.load_xmm_operand(&args[i], FloatWidth::F128, Xmm::X0, code)?;
                    let addr = Mem::Outgoing(self.frame.outgoing_x87(offset));
                    code.push(MInst::FStore { addr, src: Xmm::X0, width: FloatWidth::F128 });
                }
                for (i, reg) in call_plan.float128_agg_args() {
                    let mem = self.ptr_mem(&args[i], (bi, ii), code)?;
                    code.push(MInst::FLoad { dst: reg, addr: mem, width: FloatWidth::F128 });
                }
                for (i, offset) in call_plan.stack128_args() {
                    let base = self.frame.outgoing_x87(offset);
                    self.load_i128_half(&args[i], false, Reg::Rax, code)?;
                    code.push(MInst::Store {
                        addr: Mem::Outgoing(base),
                        src: Reg::Rax,
                        width: ScalarWidth::B8,
                    });
                    self.load_i128_half(&args[i], true, Reg::Rax, code)?;
                    code.push(MInst::Store {
                        addr: Mem::Outgoing(OutgoingOffset::new(base.disp() + 8)),
                        src: Reg::Rax,
                        width: ScalarWidth::B8,
                    });
                }
                for (i, slot, pass) in call_plan.stack_args() {
                    self.load_bits_operand(&args[i], params[i].ty(), Reg::Rax, span, code)?;
                    emit_pass_norm(Reg::Rax, pass, code);
                    code.push(MInst::Store {
                        addr: Mem::Outgoing(self.frame.outgoing(slot)),
                        src: Reg::Rax,
                        width: slot.slot_width(),
                    });
                }
                let mut indirect_target: Option<Reg> = None;
                if self.alloc.is_some() {
                    if let VCalflee::Indirect { .. } = callee {
                        indirect_target = Some(Reg::R11);
                    }
                    // Register-resident arguments land by parallel moves
                    // (a later argument's register may hold an earlier
                    // argument's value); spilled/constant arguments load
                    // afterwards from their homes/immediates.
                    use super::regalloc::AllocLoc;
                    let mut gpr_moves: Vec<(MoveLoc, MoveLoc)> = Vec::new();
                    let mut xmm_moves: Vec<(MoveLoc, MoveLoc)> = Vec::new();
                    let mut deferred_gp: Vec<(VOperand, Reg, ScalarPass)> = Vec::new();
                    let mut deferred_xmm: Vec<(VOperand, Xmm, FloatWidth)> = Vec::new();
                    for (i, reg, pass) in call_plan.reg_args() {
                        match &args[i] {
                            VOperand::Reg(src) => match self.loc_of(*src) {
                                AllocLoc::Gpr(g) => {
                                    if g != reg {
                                        gpr_moves.push((MoveLoc::Gpr(reg), MoveLoc::Gpr(g)));
                                    }
                                }
                                AllocLoc::Spill(slot) => gpr_moves.push((
                                    MoveLoc::Gpr(reg),
                                    MoveLoc::Spill(self.frame.spill(slot).disp()),
                                )),
                                AllocLoc::Xmm(_) => {
                                    return Err(diag(
                                        span,
                                        "internal: XMM value passed as integer argument",
                                    ));
                                }
                            },
                            other => deferred_gp.push((*other, reg, pass)),
                        }
                    }
                    for (i, reg, width) in call_plan.xmm_args() {
                        match &args[i] {
                            VOperand::Reg(src) => match self.loc_of(*src) {
                                AllocLoc::Xmm(x) => {
                                    if x != reg {
                                        xmm_moves.push((
                                            MoveLoc::Xmm(reg, width),
                                            MoveLoc::Xmm(x, width),
                                        ));
                                    }
                                }
                                AllocLoc::Spill(slot) => xmm_moves.push((
                                    MoveLoc::Xmm(reg, width),
                                    MoveLoc::Spill(self.frame.spill(slot).disp()),
                                )),
                                AllocLoc::Gpr(_) => deferred_xmm.push((args[i], reg, width)),
                            },
                            other => deferred_xmm.push((*other, reg, width)),
                        }
                    }
                    // an indirect target lands in r11 as one more resolved
                    // move: its source register may be an argument register
                    // the other moves are about to overwrite
                    if let VCalflee::Indirect { ptr, .. } = callee {
                        match ptr {
                            VOperand::Reg(src) => match self.loc_of(*src) {
                                AllocLoc::Gpr(g) => {
                                    if g != Reg::R11 {
                                        gpr_moves.push((MoveLoc::Gpr(Reg::R11), MoveLoc::Gpr(g)));
                                    }
                                }
                                AllocLoc::Spill(slot) => gpr_moves.push((
                                    MoveLoc::Gpr(Reg::R11),
                                    MoveLoc::Spill(self.frame.spill(slot).disp()),
                                )),
                                AllocLoc::Xmm(_) => {
                                    return Err(diag(
                                        span,
                                        "internal: XMM value used as indirect target",
                                    ));
                                }
                            },
                            constant => {
                                let constant = *constant;
                                deferred_gp.push((constant, Reg::R11, ScalarPass::Wide));
                            }
                        }
                    }
                    for (dst, src) in resolve_parallel_moves(&gpr_moves, MoveLoc::Gpr(Reg::Rax)) {
                        self.exec_move_v(dst, src, code);
                    }
                    for (dst, src) in resolve_parallel_moves(&xmm_moves, MoveLoc::Gpr(Reg::Rax)) {
                        self.exec_move_v(dst, src, code);
                    }
                    for (arg, reg, pass) in deferred_gp {
                        self.load_operand(&arg, reg, code)?;
                        emit_pass_norm(reg, pass, code);
                    }
                    for (arg, reg, width) in deferred_xmm {
                        self.load_xmm_operand(&arg, width, reg, code)?;
                    }
                    for (_, reg, pass) in call_plan.reg_args() {
                        emit_pass_norm(reg, pass, code);
                    }
                } else {
                    for (i, reg, width) in call_plan.xmm_args() {
                        self.load_xmm_operand(&args[i], width, reg, code)?;
                    }
                    for (i, reg, pass) in call_plan.reg_args() {
                        self.load_operand(&args[i], reg, code)?;
                        emit_pass_norm(reg, pass, code);
                    }
                }
                for (i, k) in stage_at {
                    match call_plan.args()[i] {
                        ArgLoc::AggReg { lo, hi, .. } => {
                            for (j, part) in [Some(lo), hi].into_iter().flatten().enumerate() {
                                load_eightbyte(part, Mem::Frame(self.frame.stage(k + j)), code);
                            }
                        }
                        ArgLoc::AggVec { reg, .. } => {
                            code.push(MInst::FLoad {
                                dst: reg,
                                addr: Mem::Frame(self.frame.stage(k)),
                                width: FloatWidth::F128,
                            });
                        }
                        _ => unreachable!("staged only register aggregates"),
                    }
                }
                for (i, lo, hi) in call_plan.reg_pair_args() {
                    self.load_i128_pair(&args[i], lo, hi, code)?;
                }
                let ret_buf = dst.and_then(|d| {
                    let reg = RegId::from(d);
                    self.frame.ret_bufs.get(&reg).copied()
                });
                if let (RetLoc::AggMemory { ptr, .. }, Some(buf)) = (call_plan.ret(), ret_buf) {
                    buf.lea(ptr, self.frame.realigned_base(), code);
                }
                // psABI: a variadic callee gets the vector-register count in
                // %al, loaded last (the indirect target then goes to r11).
                if sig.variadic {
                    let used = call_plan.regs_used().1 as i64;
                    code.push(MInst::MovImm { dst: Reg::Rax, imm: used });
                }
                match callee {
                    VCalflee::Direct(id, _) => {
                        let name = &self.decls[*id].name;
                        if let Some(op) = AtomicFenv::ALL.into_iter().find(|op| op.name() == name) {
                            self.atomic_fenv(op, code);
                        } else {
                            code.push(MInst::Call { callee: name.clone() });
                        }
                    }
                    VCalflee::Indirect { ptr, .. } => {
                        let target = match indirect_target {
                            Some(t) => t,
                            None => {
                                let t = if sig.variadic { Reg::R11 } else { Reg::Rax };
                                self.load_operand(ptr, t, code)?;
                                t
                            }
                        };
                        code.push(MInst::CallIndirect { target });
                    }
                }
                match (*dst, call_plan.ret()) {
                    (Some(dst), RetLoc::Reg { reg, pass }) => {
                        emit_pass_norm(reg, pass, code);
                        self.store_result(dst, reg, code)
                    }
                    (Some(dst), RetLoc::RegPair { lo, hi }) => {
                        self.store_i128_pair(dst, lo, hi, code)
                    }
                    (Some(dst), RetLoc::Xmm { reg, width }) => {
                        self.store_xmm_result(dst, width, reg, code)
                    }
                    (Some(dst), RetLoc::X87) => self.fstp_result(dst, code),
                    (Some(dst), RetLoc::Float128Agg { reg }) if ret_buf.is_some() => {
                        let buf = ret_buf.unwrap();
                        let addr = buf.mem_at(0, self.frame.realigned_base(), code);
                        code.push(MInst::FStore { addr, src: reg, width: FloatWidth::F128 });
                        buf.lea(Reg::Rax, self.frame.realigned_base(), code);
                        self.store_result(dst, Reg::Rax, code)
                    }
                    (Some(dst), RetLoc::AggReg { lo, hi, .. }) if ret_buf.is_some() => {
                        let buf = ret_buf.unwrap();
                        for (j, part) in [Some(lo), hi].into_iter().flatten().enumerate() {
                            let addr = buf.mem_at(8 * j as i32, self.frame.realigned_base(), code);
                            store_eightbyte(part, addr, code);
                        }
                        buf.lea(Reg::Rax, self.frame.realigned_base(), code);
                        self.store_result(dst, Reg::Rax, code)
                    }
                    (Some(dst), RetLoc::AggVec { reg, .. }) if ret_buf.is_some() => {
                        let buf = ret_buf.unwrap();
                        let addr = buf.mem_at(0, self.frame.realigned_base(), code);
                        code.push(MInst::FStore { addr, src: reg, width: FloatWidth::F128 });
                        buf.lea(Reg::Rax, self.frame.realigned_base(), code);
                        self.store_result(dst, Reg::Rax, code)
                    }
                    (Some(dst), RetLoc::AggMemory { .. } | RetLoc::AggEmpty)
                        if ret_buf.is_some() =>
                    {
                        ret_buf
                            .unwrap()
                            .lea(Reg::Rax, self.frame.realigned_base(), code);
                        self.store_result(dst, Reg::Rax, code)
                    }
                    (Some(dst), RetLoc::AggX87 { .. }) if ret_buf.is_some() => {
                        let buf = ret_buf.unwrap();
                        let addr = buf.mem_at(0, self.frame.realigned_base(), code);
                        code.push(MInst::Fstp { addr, fmt: X87Mem::F80 });
                        buf.lea(Reg::Rax, self.frame.realigned_base(), code);
                        self.store_result(dst, Reg::Rax, code)
                    }
                    // pop the real part from `st(0)`, then the imaginary one
                    (Some(dst), RetLoc::ComplexX87) if ret_buf.is_some() => {
                        let buf = ret_buf.unwrap();
                        let addr = buf.mem_at(0, self.frame.realigned_base(), code);
                        code.push(MInst::Fstp { addr, fmt: X87Mem::F80 });
                        let addr = buf.mem_at(16, self.frame.realigned_base(), code);
                        code.push(MInst::Fstp { addr, fmt: X87Mem::F80 });
                        buf.lea(Reg::Rax, self.frame.realigned_base(), code);
                        self.store_result(dst, Reg::Rax, code)
                    }
                    (None, RetLoc::Void) => Ok(()),
                    _ => Err(diag(
                        span,
                        "internal: call result does not match ABI return plan",
                    )),
                }
            }
            VInstKind::VaStart { ap } => self.vva_start(ap, span, code),
            VInstKind::VaArg { dst, ap, param } => self.vva_arg(*dst, ap, *param, span, code),
            VInstKind::Trap => {
                code.push(MInst::Ud2);
                Ok(())
            }
            VInstKind::InlineAsm { asm, args } => {
                let (writebacks, reserved_gprs) =
                    self.prepare_inline_asm(asm, args, &[], span, code)?;
                self.emit_asm_writebacks(&writebacks, reserved_gprs, code)
            }
            VInstKind::AtomicLoad { dst, addr, ty, signed, .. } => {
                use super::regalloc::AllocLoc;
                let width = atomic_width(*ty, span)?;
                let ext = if *signed { Extend::Sign } else { Extend::Zero };
                let base = self.operand_reg(addr, Reg::Rcx, code)?;
                let rt = match self.loc_of(*dst) {
                    AllocLoc::Gpr(r) => r,
                    _ => Reg::Rax,
                };
                code.push(MInst::Load {
                    dst: rt,
                    addr: Mem::Indirect(base),
                    mode: LoadMode::from_width(width, ext),
                });
                self.store_result(*dst, rt, code)
            }
            VInstKind::AtomicStore { addr, val, ty, order } => {
                let width = atomic_width(*ty, span)?;
                let base = self.operand_reg(addr, Reg::Rcx, code)?;
                self.load_operand(val, Reg::Rax, code)?;
                if *order == AtomicOrder::SeqCst {
                    code.push(MInst::XchgMem { addr: Mem::Indirect(base), reg: Reg::Rax, width });
                } else {
                    code.push(MInst::Store { addr: Mem::Indirect(base), src: Reg::Rax, width });
                }
                Ok(())
            }
            VInstKind::AtomicXchg { dst, addr, val, ty, signed, .. } => {
                let width = atomic_width(*ty, span)?;
                let base = self.operand_reg(addr, Reg::Rcx, code)?;
                self.load_operand(val, Reg::Rax, code)?;
                code.push(MInst::XchgMem { addr: Mem::Indirect(base), reg: Reg::Rax, width });
                emit_atomic_ext(Reg::Rax, width, *signed, false, code);
                self.store_result(*dst, Reg::Rax, code)
            }
            VInstKind::AtomicCmpXchg { dst, addr, expected, desired, ty, signed, .. } => {
                let width = atomic_width(*ty, span)?;
                self.load_operand(addr, Reg::Rdx, code)?;
                self.load_operand(desired, Reg::Rcx, code)?;
                self.load_operand(expected, Reg::Rax, code)?;
                code.push(MInst::LockCmpXchg {
                    addr: Mem::Indirect(Reg::Rdx),
                    src: Reg::Rcx,
                    width,
                });
                // On 32-bit match `cmpxchg` does not write eax, so upper 32 bits
                // of rax keep `expected`'s; always canonicalize narrow/32-bit forms.
                emit_atomic_ext(Reg::Rax, width, *signed, true, code);
                self.store_result(*dst, Reg::Rax, code)
            }
            VInstKind::AtomicRmw { dst, op, addr, val, ty, signed, .. } => {
                let width = atomic_width(*ty, span)?;
                match (*dst, *op) {
                    (None, op) => {
                        let base = self.operand_reg(addr, Reg::Rcx, code)?;
                        self.load_operand(val, Reg::Rax, code)?;
                        code.push(MInst::LockAlu {
                            op,
                            addr: Mem::Indirect(base),
                            src: Reg::Rax,
                            width,
                        });
                        Ok(())
                    }
                    (Some(dst), AtomicRmwOp::Add | AtomicRmwOp::Sub) => {
                        let base = self.operand_reg(addr, Reg::Rcx, code)?;
                        self.load_operand(val, Reg::Rax, code)?;
                        if *op == AtomicRmwOp::Sub {
                            code.push(MInst::Neg { dst: Reg::Rax });
                        }
                        code.push(MInst::LockXadd {
                            addr: Mem::Indirect(base),
                            reg: Reg::Rax,
                            width,
                        });
                        emit_atomic_ext(Reg::Rax, width, *signed, false, code);
                        self.store_result(dst, Reg::Rax, code)
                    }
                    (Some(dst), AtomicRmwOp::And | AtomicRmwOp::Or | AtomicRmwOp::Xor) => {
                        let alu = match op {
                            AtomicRmwOp::And => AluOp::And,
                            AtomicRmwOp::Or => AluOp::Or,
                            AtomicRmwOp::Xor => AluOp::Xor,
                            _ => unreachable!(),
                        };
                        let retry = self.new_label();
                        self.load_operand(addr, Reg::Rdx, code)?;
                        code.push(MInst::Load {
                            dst: Reg::Rax,
                            addr: Mem::Indirect(Reg::Rdx),
                            mode: LoadMode::from_width(width, Extend::Zero),
                        });
                        code.push(MInst::Label(retry));
                        self.load_operand(val, Reg::Rcx, code)?;
                        code.push(MInst::Alu { op: alu, dst: Reg::Rcx, src: Reg::Rax });
                        code.push(MInst::LockCmpXchg {
                            addr: Mem::Indirect(Reg::Rdx),
                            src: Reg::Rcx,
                            width,
                        });
                        code.push(MInst::JmpCc { cc: Cc::Ne, target: retry });
                        emit_atomic_ext(Reg::Rax, width, *signed, true, code);
                        self.store_result(dst, Reg::Rax, code)
                    }
                }
            }
            VInstKind::SpeculationBarrier => {
                code.push(MInst::Lfence);
                Ok(())
            }
            VInstKind::AtomicFence { order, signal } => {
                if !*signal && *order == AtomicOrder::SeqCst {
                    code.push(MInst::Mfence);
                }
                Ok(())
            }
            // The outgoing-argument area stays at the bottom of the stack:
            // the block starts `bottom` bytes above the new rsp, which stays
            // 16-aligned, so calls made while it lives see the frame shape
            // they always do. `rax = (rsp + bottom - size) & -align`,
            // `rsp = rax - bottom`.
            VInstKind::Alloca { dst, size, align } => {
                if (*align as usize) > MAX_LOCAL_ALIGN {
                    return Err(diag(
                        span,
                        &format!(
                            "requested alignment {align} of a local object exceeds maximum \
                             {MAX_LOCAL_ALIGN}"
                        ),
                    ));
                }
                let bottom = self.frame.dynamic_bottom();
                let align = (*align).max(self.frame.dynamic_align());
                self.load_operand(size, Reg::Rcx, code)?;
                code.push(MInst::ReadRsp(Reg::Rax));
                if bottom != 0 {
                    code.push(MInst::AluImm { op: AluOp::Add, dst: Reg::Rax, imm: bottom });
                }
                code.push(MInst::Alu { op: AluOp::Sub, dst: Reg::Rax, src: Reg::Rcx });
                code.push(MInst::AluImm { op: AluOp::And, dst: Reg::Rax, imm: -(align as i32) });
                code.push(MInst::MovRR { dst: Reg::Rcx, src: Reg::Rax });
                if bottom != 0 {
                    code.push(MInst::AluImm { op: AluOp::Sub, dst: Reg::Rcx, imm: bottom });
                }
                code.push(MInst::WriteRsp(Reg::Rcx));
                self.store_result(*dst, Reg::Rax, code)
            }
            VInstKind::StackSave { dst } => {
                code.push(MInst::ReadRsp(Reg::Rax));
                self.store_result(*dst, Reg::Rax, code)
            }
            VInstKind::StackRestore { val } => {
                self.load_operand(val, Reg::Rax, code)?;
                code.push(MInst::WriteRsp(Reg::Rax));
                Ok(())
            }
        }
    }

    // Set the flags for `lhs <pred> rhs`, reading register-resident operands
    // in place (lhs staged in rax, rhs in rcx otherwise). Against zero,
    // `test` sets the flags every integer predicate reads exactly as `cmp`.
    fn int_compare(&self, lhs: &VOperand, rhs: &VOperand, code: &mut Vec<MInst>) -> Result<()> {
        let a = self.operand_reg(lhs, Reg::Rax, code)?;
        match rhs {
            VOperand::Const(0) => code.push(MInst::Test { a, b: a }),
            VOperand::Const(imm) if i32::try_from(*imm).is_ok() => {
                code.push(MInst::AluImm { op: AluOp::Cmp, dst: a, imm: *imm as i32 });
            }
            _ => {
                let src = self.operand_reg(rhs, Reg::Rcx, code)?;
                code.push(MInst::Alu { op: AluOp::Cmp, dst: a, src });
            }
        }
        Ok(())
    }

    // Compare `lhs <pred> rhs` over register-resident operands in
    // place (lhs staged in xmm0, rhs in xmm1 otherwise); returns the
    // condition the (possibly swapped) flags test.
    fn float_compare(
        &self,
        pred: FPred,
        lhs: &VOperand,
        rhs: &VOperand,
        width: FloatWidth,
        code: &mut Vec<MInst>,
    ) -> Result<Cc> {
        let rhs_x = self.load_rhs_xmm(rhs, Xmm::X0, width, code)?;
        let lhs_x = self.operand_xmm(lhs, width, Xmm::X0, code)?;
        let (swap, cc) = fcmp_flags(pred);
        let (a, b) = if swap { (rhs_x, lhs_x) } else { (lhs_x, rhs_x) };
        code.push(MInst::Comi { width, a, b, signaling: pred.signaling() });
        Ok(cc)
    }

    // Fused integer compare-branch: cmp then one conditional jump to the
    // then-edge (or its inverse to the else-edge when then falls through).
    fn fused_int_branch(
        &self,
        pred: IPred,
        lhs: &VOperand,
        rhs: &VOperand,
        then_bb: &VEdge,
        else_bb: &VEdge,
        then_next: bool,
        else_next: bool,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        self.int_compare(lhs, rhs, code)?;
        let cc = cc_of(pred);
        if then_next {
            code.push(MInst::JmpCc { cc: inv_cc(cc), target: self.edge_label_v(else_bb) });
        } else {
            code.push(MInst::JmpCc { cc, target: self.edge_label_v(then_bb) });
            self.edge_moves_v(else_bb, code)?;
            if !else_next {
                code.push(MInst::Jmp(LabelId::from(else_bb.block)));
            }
        }
        Ok(())
    }

    // Fused float compare-branch, preserving the setcc path's semantics
    // exactly: ordered predicates are one cc on the (possibly swapped)
    // compare flags; OEq also requires ordered (not PF), UNe is its dual.
    fn fused_float_branch(
        &self,
        pred: FPred,
        lhs: &VOperand,
        rhs: &VOperand,
        ty: Type,
        then_bb: &VEdge,
        else_bb: &VEdge,
        then_next: bool,
        else_next: bool,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        let cc = self.float_compare(pred, lhs, rhs, fwidth(ty, &self.func.span)?, code)?;
        match pred {
            FPred::OEq => {
                // true iff ordered-equal (ZF set, PF clear)
                if then_next {
                    code.push(MInst::JmpCc { cc: Cc::Ne, target: self.edge_label_v(else_bb) });
                    code.push(MInst::JmpCc { cc: Cc::P, target: self.edge_label_v(else_bb) });
                } else {
                    code.push(MInst::JmpCc { cc: Cc::P, target: self.edge_label_v(else_bb) });
                    code.push(MInst::JmpCc { cc: Cc::E, target: self.edge_label_v(then_bb) });
                    self.edge_moves_v(else_bb, code)?;
                    if !else_next {
                        code.push(MInst::Jmp(LabelId::from(else_bb.block)));
                    }
                }
            }
            FPred::ONe => {
                // true iff ordered and not-equal (ZF clear, PF clear)
                if then_next {
                    code.push(MInst::JmpCc { cc: Cc::E, target: self.edge_label_v(else_bb) });
                    code.push(MInst::JmpCc { cc: Cc::P, target: self.edge_label_v(else_bb) });
                } else {
                    code.push(MInst::JmpCc { cc: Cc::P, target: self.edge_label_v(else_bb) });
                    code.push(MInst::JmpCc { cc: Cc::Ne, target: self.edge_label_v(then_bb) });
                    self.edge_moves_v(else_bb, code)?;
                    if !else_next {
                        code.push(MInst::Jmp(LabelId::from(else_bb.block)));
                    }
                }
            }
            FPred::UNe => {
                // true iff unordered or not-equal (the dual of OEq)
                if then_next {
                    code.push(MInst::JmpCc { cc: Cc::P, target: self.edge_label_v(then_bb) });
                    code.push(MInst::JmpCc { cc: Cc::E, target: self.edge_label_v(else_bb) });
                } else {
                    code.push(MInst::JmpCc { cc: Cc::P, target: self.edge_label_v(then_bb) });
                    code.push(MInst::JmpCc { cc: Cc::Ne, target: self.edge_label_v(then_bb) });
                    self.edge_moves_v(else_bb, code)?;
                    if !else_next {
                        code.push(MInst::Jmp(LabelId::from(else_bb.block)));
                    }
                }
            }
            _ => {
                if then_next {
                    code.push(MInst::JmpCc { cc: inv_cc(cc), target: self.edge_label_v(else_bb) });
                } else {
                    code.push(MInst::JmpCc { cc, target: self.edge_label_v(then_bb) });
                    self.edge_moves_v(else_bb, code)?;
                    if !else_next {
                        code.push(MInst::Jmp(LabelId::from(else_bb.block)));
                    }
                }
            }
        }
        Ok(())
    }

    fn term(
        &self,
        term: &VTerm,
        next: Option<BlockId>,
        fused: Option<&FusedCmp>,
        code: &mut Vec<MInst>,
    ) -> Result<()> {
        match term {
            VTerm::Unreachable => code.push(MInst::Ud2),
            VTerm::Ret(v) => {
                if let Some(v) = v {
                    match self.plan.ret() {
                        RetLoc::Xmm { width, .. } => {
                            self.load_xmm_operand(v, width, Xmm::X0, code)?;
                        }
                        RetLoc::X87 => {
                            self.fld_operand(v, Type::F80, code)?;
                        }
                        RetLoc::RegPair { lo, hi } => {
                            self.load_i128_pair(v, lo, hi, code)?;
                        }
                        RetLoc::AggX87 { .. } => {
                            self.load_operand(v, Reg::Rcx, code)?;
                            code.push(MInst::Fld {
                                addr: Mem::Indirect(Reg::Rcx),
                                fmt: X87Mem::F80,
                            });
                        }
                        // the imaginary part first, so the real one ends
                        // up in `st(0)` above it
                        RetLoc::ComplexX87 => {
                            self.load_operand(v, Reg::Rcx, code)?;
                            code.push(MInst::Fld {
                                addr: Mem::BaseDisp { base: Reg::Rcx, disp: 16 },
                                fmt: X87Mem::F80,
                            });
                            code.push(MInst::Fld {
                                addr: Mem::Indirect(Reg::Rcx),
                                fmt: X87Mem::F80,
                            });
                        }
                        RetLoc::Float128Agg { reg } => {
                            self.load_operand(v, Reg::Rcx, code)?;
                            code.push(MInst::FLoad {
                                dst: reg,
                                addr: Mem::Indirect(Reg::Rcx),
                                width: FloatWidth::F128,
                            });
                        }
                        RetLoc::AggReg { lo, hi, size } => {
                            self.load_operand(v, Reg::Rsi, code)?;
                            code.push(MInst::LeaFrame {
                                dst: Reg::Rdi,
                                offset: self.frame.stage(0),
                            });
                            emit_block_copy(size as usize, code);
                            for (j, part) in [Some(lo), hi].into_iter().flatten().enumerate() {
                                load_eightbyte(part, Mem::Frame(self.frame.stage(j)), code);
                            }
                        }
                        RetLoc::AggVec { reg, size } => {
                            self.load_operand(v, Reg::Rsi, code)?;
                            code.push(MInst::LeaFrame {
                                dst: Reg::Rdi,
                                offset: self.frame.stage(0),
                            });
                            emit_block_copy(size as usize, code);
                            code.push(MInst::FLoad {
                                dst: reg,
                                addr: Mem::Frame(self.frame.stage(0)),
                                width: FloatWidth::F128,
                            });
                        }
                        RetLoc::AggMemory { ret, size, .. } => {
                            let save =
                                Mem::Frame(self.frame.sret_save.expect("sret pointer saved"));
                            self.load_operand(v, Reg::Rsi, code)?;
                            code.push(MInst::Load {
                                dst: Reg::Rdi,
                                addr: save,
                                mode: LoadMode::Qword,
                            });
                            emit_block_copy(size as usize, code);
                            code.push(MInst::Load { dst: ret, addr: save, mode: LoadMode::Qword });
                        }
                        RetLoc::Void => {
                            return Err(diag(
                                &self.func.span,
                                "internal: value returned from a void function",
                            ));
                        }
                        _ => self.load_operand(v, Reg::Rax, code)?,
                    }
                }
                self.frame.emit_epilogue(code);
            }
            VTerm::Br(edge) => {
                self.edge_moves_v(edge, code)?;
                if Some(edge.block) != next {
                    code.push(MInst::Jmp(LabelId::from(edge.block)));
                }
            }
            VTerm::CondBr { cond, then_bb, else_bb } => {
                let distinct = then_bb.block != else_bb.block;
                // Fallthrough is only sound when no stub will be emitted
                // between this terminator and the next block: a stubbed
                // edge (one carrying arguments) sits in between, so the
                // fallthrough path must not be taken across it. The else
                // edge's transfers run inline after the jump, so falling
                // through to it is fine with arguments; the then edge
                // transfers would be skipped entirely, so then-fallthrough
                // requires empty then-args.
                let then_next = distinct
                    && Some(then_bb.block) == next
                    && then_bb.args.is_empty()
                    && else_bb.args.is_empty();
                let else_next = distinct && Some(else_bb.block) == next && then_bb.args.is_empty();
                match fused {
                    Some(FusedCmp::Int { pred, lhs, rhs }) => {
                        self.fused_int_branch(
                            *pred, lhs, rhs, then_bb, else_bb, then_next, else_next, code,
                        )?;
                    }
                    Some(FusedCmp::Float { pred, lhs, rhs, ty }) => {
                        self.fused_float_branch(
                            *pred, lhs, rhs, *ty, then_bb, else_bb, then_next, else_next, code,
                        )?;
                    }
                    None => {
                        let c = self.operand_reg(cond, Reg::Rax, code)?;
                        code.push(MInst::Test { a: c, b: c });
                        if then_next {
                            code.push(MInst::JmpCc {
                                cc: Cc::E,
                                target: self.edge_label_v(else_bb),
                            });
                        } else {
                            code.push(MInst::JmpCc {
                                cc: Cc::Ne,
                                target: self.edge_label_v(then_bb),
                            });
                            self.edge_moves_v(else_bb, code)?;
                            if !else_next {
                                code.push(MInst::Jmp(LabelId::from(else_bb.block)));
                            }
                        }
                    }
                }
            }
            VTerm::Switch { scrut, ty, signed, cases, default } => {
                if *ty == Type::I128 {
                    self.vswitch_i128(scrut, *signed, cases, default, code)?;
                } else {
                    let narrow: Vec<(i64, i64, VEdge)> = cases
                        .iter()
                        .map(|(lo, hi, edge)| (*lo as i64, *hi as i64, edge.clone()))
                        .collect();
                    emit_switch(
                        &narrow,
                        default,
                        *signed,
                        |code| self.operand_reg(scrut, Reg::Rax, code),
                        || self.new_label(),
                        |edge| self.edge_label_v(edge),
                        code,
                    )?;
                }
            }
            VTerm::IndirectBr { target, .. } => {
                let reg = self.operand_reg(target, Reg::Rax, code)?;
                code.push(MInst::JmpIndirect { target: reg });
            }
            VTerm::AsmGoto { asm, args, fallthrough, targets, span } => {
                let mut tramps = Vec::with_capacity(targets.len());
                let mut goto_targets = Vec::with_capacity(targets.len());
                for i in 0..targets.len() {
                    let lbl_id = self.new_label();
                    let internal = format!(".L__asm_goto_{i}");
                    let name = asm.goto_labels.get(i).cloned();
                    tramps.push(lbl_id);
                    goto_targets.push((name, internal, lbl_id));
                }
                let (writebacks, reserved_gprs) =
                    self.prepare_inline_asm(asm, args, &goto_targets, span, code)?;
                self.emit_asm_writebacks(&writebacks, reserved_gprs, code)?;
                self.edge_moves_v(fallthrough, code)?;
                code.push(MInst::Jmp(LabelId::from(fallthrough.block)));
                for (tramp_id, edge) in tramps.into_iter().zip(targets) {
                    code.push(MInst::Label(tramp_id));
                    self.emit_asm_writebacks(&writebacks, reserved_gprs, code)?;
                    self.edge_moves_v(edge, code)?;
                    code.push(MInst::Jmp(LabelId::from(edge.block)));
                }
            }
        }
        // the copies of edges branched to through stubs, each on its own
        // path after the terminator (legacy shape)
        let stubs = self.edge_stubs.take();
        for (stub, edge) in stubs {
            code.push(MInst::Label(stub));
            self.edge_moves_v(&edge, code)?;
            code.push(MInst::Jmp(LabelId::from(edge.block)));
        }
        Ok(())
    }

    // Where a branch along `edge` lands: its block, or a stub (emitted
    // after the terminator) that first performs the edge's copies.
    fn edge_label_v(&self, edge: &VEdge) -> LabelId {
        if edge.args.is_empty() {
            return LabelId::from(edge.block);
        }
        let stub = self.new_label();
        self.edge_stubs.borrow_mut().push((stub, edge.clone()));
        stub
    }

    // The parallel copy an edge performs: each argument into its
    // parameter's home, resolved read-safely over spill offsets with the
    // reserved scratch eightbyte breaking cycles; constants go last.
    fn edge_moves_v(&self, edge: &VEdge, code: &mut Vec<MInst>) -> Result<()> {
        if edge.args.is_empty() {
            return Ok(());
        }
        let params = &self.vfunc.blocks[edge.block.0 as usize].params;
        if params.len() != edge.args.len() {
            return Err(diag(
                &self.func.span,
                "internal: edge argument count does not match block parameters",
            ));
        }
        let mut pending: Vec<(MoveLoc, MoveLoc)> = Vec::new();
        let mut consts: Vec<(&crate::ir::BlockParam, &VOperand)> = Vec::new();
        for (arg, param) in edge.args.iter().zip(params) {
            match arg {
                VOperand::Reg(src) => {
                    let width = FloatWidth::from_type(param.ty).unwrap_or(FloatWidth::F64);
                    let dst = self
                        .move_loc_of(VReg { idx: param.reg.0, class: class_of(param.ty) }, width);
                    let src = self.move_loc_of(*src, width);
                    if dst != src {
                        pending.push((dst, src));
                    }
                }
                constant => consts.push((param, constant)),
            }
        }
        // The scratch location must survive every other move: spill-to-
        // spill copies bounce through rax, so rax cannot be the scratch
        // (it would lose a saved cycle value) -- the reserved slot can.
        let scratch = MoveLoc::Spill(
            self.frame
                .spill(
                    self.edge_scratch
                        .expect("a function passing edge values has a scratch"),
                )
                .disp(),
        );
        for (dst, src) in resolve_parallel_moves(&pending, scratch) {
            self.exec_move_v(dst, src, code);
        }
        for (param, value) in consts {
            use super::regalloc::AllocLoc;
            let preg = VReg { idx: param.reg.0, class: class_of(param.ty) };
            match (self.loc_of(preg), value) {
                (AllocLoc::Gpr(r), VOperand::Const(imm)) => {
                    code.push(MInst::MovImm { dst: r, imm: *imm });
                }
                (AllocLoc::Xmm(x), VOperand::FConst(_)) => {
                    let width = FloatWidth::from_type(param.ty).ok_or_else(|| {
                        diag(
                            &self.func.span,
                            "internal: float constant for non-float parameter",
                        )
                    })?;
                    self.load_xmm_operand(value, width, x, code)?;
                }
                (AllocLoc::Spill(_), VOperand::Const(imm)) => {
                    let dst = self.home(preg)?;
                    if let Ok(imm) = i32::try_from(*imm) {
                        code.push(MInst::StoreImm { addr: dst, imm, width: SPILL_WIDTH });
                    } else {
                        code.push(MInst::MovImm { dst: Reg::Rax, imm: *imm });
                        code.push(MInst::Store { addr: dst, src: Reg::Rax, width: SPILL_WIDTH });
                    }
                }
                (AllocLoc::Spill(_), VOperand::FConst(_)) => {
                    let width = FloatWidth::from_type(param.ty).ok_or_else(|| {
                        diag(
                            &self.func.span,
                            "internal: float constant for non-float parameter",
                        )
                    })?;
                    let dst = self.home(preg)?;
                    self.load_xmm_operand(value, width, Xmm::X0, code)?;
                    code.push(MInst::FStore { addr: dst, src: Xmm::X0, width });
                }
                (AllocLoc::Xmm(x), VOperand::F128Const(_)) => {
                    self.load_xmm_operand(value, FloatWidth::F128, x, code)?;
                }
                (AllocLoc::Spill(_), VOperand::F128Const(_)) => {
                    let dst = self.home(preg)?;
                    self.load_xmm_operand(value, FloatWidth::F128, Xmm::X0, code)?;
                    code.push(MInst::FStore { addr: dst, src: Xmm::X0, width: FloatWidth::F128 });
                }
                (_, VOperand::F80Const(x)) => {
                    let dst = self.home(preg)?;
                    let at = self.materialize_f80(*x, code)?;
                    code.push(MInst::Fld { addr: at, fmt: X87Mem::F80 });
                    code.push(MInst::Fstp { addr: dst, fmt: X87Mem::F80 });
                }
                _ => {
                    return Err(diag(
                        &self.func.span,
                        "internal: constant kind does not match parameter class",
                    ));
                }
            }
        }
        Ok(())
    }

    fn move_loc_of(&self, reg: VReg, width: FloatWidth) -> MoveLoc {
        use super::regalloc::AllocLoc;
        match self.loc_of(reg) {
            AllocLoc::Gpr(r) => MoveLoc::Gpr(r),
            AllocLoc::Xmm(x) => MoveLoc::Xmm(x, width),
            AllocLoc::Spill(slot) => MoveLoc::Spill(self.frame.spill(slot).disp()),
        }
    }

    // Execute one resolved parallel move between any two locations.
    fn exec_move_v(&self, dst: MoveLoc, src: MoveLoc, code: &mut Vec<MInst>) {
        match (dst, src) {
            (MoveLoc::Gpr(d), MoveLoc::Gpr(s)) => {
                if d != s {
                    code.push(MInst::MovRR { dst: d, src: s });
                }
            }
            (MoveLoc::Xmm(d, w), MoveLoc::Xmm(s, _)) => {
                if d != s {
                    code.push(MInst::FMov { dst: d, src: s, width: w });
                }
            }
            (MoveLoc::Gpr(d), MoveLoc::Xmm(s, _)) => {
                code.push(MInst::MovqFromXmm { dst: d, src: s })
            }
            (MoveLoc::Xmm(d, _), MoveLoc::Gpr(s)) => code.push(MInst::MovqToXmm { dst: d, src: s }),
            (MoveLoc::Gpr(d), MoveLoc::Spill(off)) => code.push(MInst::Load {
                dst: d,
                addr: Mem::Frame(FrameOffset::new(off)),
                mode: LoadMode::from_width(SPILL_WIDTH, Extend::Zero),
            }),
            (MoveLoc::Spill(off), MoveLoc::Gpr(s)) => code.push(MInst::Store {
                addr: Mem::Frame(FrameOffset::new(off)),
                src: s,
                width: SPILL_WIDTH,
            }),
            (MoveLoc::Xmm(d, w), MoveLoc::Spill(off)) => code.push(MInst::FLoad {
                dst: d,
                addr: Mem::Frame(FrameOffset::new(off)),
                width: w,
            }),
            (MoveLoc::Spill(off), MoveLoc::Xmm(s, w)) => code.push(MInst::FStore {
                addr: Mem::Frame(FrameOffset::new(off)),
                src: s,
                width: w,
            }),
            (MoveLoc::Spill(d), MoveLoc::Spill(s)) => {
                code.push(MInst::Load {
                    dst: Reg::Rax,
                    addr: Mem::Frame(FrameOffset::new(s)),
                    mode: LoadMode::from_width(SPILL_WIDTH, Extend::Zero),
                });
                code.push(MInst::Store {
                    addr: Mem::Frame(FrameOffset::new(d)),
                    src: Reg::Rax,
                    width: SPILL_WIDTH,
                });
            }
        }
    }
}

// Analyze which `VReg`s are guaranteed 32-bit sign-extended (`sext32`) or
// zero-extended (`zext32`) after 32-bit instruction selection, plus which
// `Type::I32` `IBin`s stay 64-bit so a known-`sext32` result needs no
// trailing `movsxd`.
fn i32_ext_facts(
    vfunc: &VFunc,
    lea_folds: &HashMap<(usize, usize), FoldedAddr>,
) -> (
    std::collections::HashSet<VReg>,
    std::collections::HashSet<VReg>,
    std::collections::HashSet<(usize, usize)>,
) {
    use std::collections::HashSet;
    let mut sext32: HashSet<VReg> = HashSet::new();
    let mut keep64: HashSet<(usize, usize)> = HashSet::new();
    let op_sext32 = |op: &VOperand, s: &HashSet<VReg>| match op {
        VOperand::Const(c) => i32::try_from(*c).is_ok(),
        VOperand::Reg(r) => s.contains(r),
        _ => false,
    };
    let is_nonneg_i32 =
        |op: &VOperand| matches!(op, VOperand::Const(c) if (0..=i32::MAX as i64).contains(c));
    loop {
        let mut changed = false;
        for (bi, block) in vfunc.blocks.iter().enumerate() {
            for (ii, inst) in block.insts.iter().enumerate() {
                match &inst.kind {
                    VInstKind::Load { dst, ty, signed, .. }
                    | VInstKind::LoadPtr { dst, ty, signed, .. }
                        if matches!(ty, Type::I8 | Type::I16) || (*ty == Type::I32 && *signed) =>
                    {
                        changed |= sext32.insert(*dst);
                    }
                    VInstKind::ICmp { dst, .. } | VInstKind::FCmp { dst, .. } => {
                        changed |= sext32.insert(*dst);
                    }
                    VInstKind::Convert {
                        dst,
                        kind:
                            CastKind::Sext8
                            | CastKind::Sext16
                            | CastKind::Sext32
                            | CastKind::Zext8
                            | CastKind::Zext16,
                        ..
                    } => {
                        changed |= sext32.insert(*dst);
                    }
                    VInstKind::IBin { dst, op, lhs, rhs, ty: Type::I32, .. }
                        if !lea_folds.contains_key(&(bi, ii)) =>
                    {
                        if *op == IBinOp::And && (is_nonneg_i32(lhs) || is_nonneg_i32(rhs)) {
                            changed |= sext32.insert(*dst);
                        } else if matches!(op, IBinOp::And | IBinOp::Or | IBinOp::Xor)
                            && op_sext32(lhs, &sext32)
                            && op_sext32(rhs, &sext32)
                        {
                            keep64.insert((bi, ii));
                            changed |= sext32.insert(*dst);
                        } else if *op == IBinOp::AShr
                            && op_sext32(lhs, &sext32)
                            && matches!(rhs, VOperand::Const(c) if (0..32).contains(c))
                        {
                            keep64.insert((bi, ii));
                            changed |= sext32.insert(*dst);
                        }
                    }
                    _ => {}
                }
            }
        }
        if !changed {
            break;
        }
    }
    let mut zext32: HashSet<VReg> = HashSet::new();
    for (bi, block) in vfunc.blocks.iter().enumerate() {
        for (ii, inst) in block.insts.iter().enumerate() {
            match &inst.kind {
                VInstKind::Load { dst, ty, signed: false, .. }
                | VInstKind::LoadPtr { dst, ty, signed: false, .. }
                    if matches!(ty, Type::I8 | Type::I16 | Type::I32) =>
                {
                    zext32.insert(*dst);
                }
                VInstKind::ICmp { dst, .. } | VInstKind::FCmp { dst, .. } => {
                    zext32.insert(*dst);
                }
                VInstKind::Convert {
                    dst,
                    kind: CastKind::Zext8 | CastKind::Zext16 | CastKind::Zext32,
                    ..
                } => {
                    zext32.insert(*dst);
                }
                VInstKind::IBin { dst, ty: Type::I32, .. }
                    if lea_folds.contains_key(&(bi, ii)) || !keep64.contains(&(bi, ii)) =>
                {
                    zext32.insert(*dst);
                }
                _ => {}
            }
        }
    }
    (sext32, zext32, keep64)
}

// Invert `jcc L1; jmp L2; L1:` into `jncc L2; L1:` (leaving parity-guarded
// two-jump float branches untouched for NaN correctness) and drop jumps to
// an immediately following label.
fn peephole_jumps(code: &mut Vec<MInst>) {
    let label_follows = |slice: &[MInst], target: LabelId| {
        slice
            .iter()
            .take_while(|inst| matches!(inst, MInst::Label(_)))
            .any(|inst| matches!(inst, MInst::Label(l) if *l == target))
    };
    let mut out = Vec::with_capacity(code.len());
    let mut i = 0;
    while i < code.len() {
        if let MInst::JmpCc { cc, target: l1 } = code[i]
            && !matches!(cc, Cc::P | Cc::Np)
            && !matches!(out.last(), Some(MInst::JmpCc { cc: Cc::P | Cc::Np, .. }))
            && let Some(&MInst::Jmp(l2)) = code.get(i + 1)
            && label_follows(&code[i + 2..], l1)
        {
            if !label_follows(&code[i + 2..], l2) {
                out.push(MInst::JmpCc { cc: inv_cc(cc), target: l2 });
            }
            i += 2;
            continue;
        }
        if let MInst::Jmp(target) | MInst::JmpCc { target, .. } = code[i]
            && label_follows(&code[i + 1..], target)
        {
            i += 1;
            continue;
        }
        out.push(code[i].clone());
        i += 1;
    }
    *code = out;
}

fn atomic_width(ty: Type, span: &Span) -> Result<ScalarWidth> {
    ScalarWidth::from_int_ptr_type(ty)
        .ok_or_else(|| diag(span, &format!("unsupported atomic width {ty}")))
}

// Re-canonicalize an atomic result left in `reg` (`B1`/`B2` leave upper bits
// stale; `B4` needs `movsxd` for signed, and `mov r32, r32` after `cmpxchg`
// because a matching 32-bit `cmpxchg` does not clear the upper 32 bits).
fn emit_atomic_ext(
    reg: Reg,
    width: ScalarWidth,
    signed: bool,
    always_32: bool,
    code: &mut Vec<MInst>,
) {
    let ext = if signed { Extend::Sign } else { Extend::Zero };
    match width {
        ScalarWidth::B1 => {
            code.push(MInst::Extend { dst: reg, src: reg, width: NarrowWidth::B1, ext })
        }
        ScalarWidth::B2 => {
            code.push(MInst::Extend { dst: reg, src: reg, width: NarrowWidth::B2, ext })
        }
        ScalarWidth::B4 if signed || always_32 => {
            code.push(MInst::Extend { dst: reg, src: reg, width: NarrowWidth::B4, ext });
        }
        ScalarWidth::B4 | ScalarWidth::B8 => {}
    }
}

const SMALL_COPY_LIMIT: usize = 64;

// Copy `size` bytes from `[rsi]` to `[rdi]`, clobbering `rcx` (and `rsi`/`rdi`
// when falling back to `rep movsb`). Small copies use forward 8/4/2/1-byte
// loads and stores through `rcx` to avoid `rep movsb`'s startup penalty.
fn emit_block_copy(size: usize, code: &mut Vec<MInst>) {
    if size <= SMALL_COPY_LIMIT {
        let mut offset = 0usize;
        let mut rem = size;
        for (chunk, width) in [
            (8, ScalarWidth::B8),
            (4, ScalarWidth::B4),
            (2, ScalarWidth::B2),
            (1, ScalarWidth::B1),
        ] {
            while rem >= chunk {
                let addr = |base| {
                    if offset == 0 {
                        Mem::Indirect(base)
                    } else {
                        Mem::BaseDisp { base, disp: offset as i32 }
                    }
                };
                code.push(MInst::Load {
                    dst: Reg::Rcx,
                    addr: addr(Reg::Rsi),
                    mode: LoadMode::from_width(width, Extend::Zero),
                });
                code.push(MInst::Store { addr: addr(Reg::Rdi), src: Reg::Rcx, width });
                offset += chunk;
                rem -= chunk;
            }
        }
    } else {
        code.push(MInst::MovImm { dst: Reg::Rcx, imm: size as i64 });
        code.push(MInst::RepMovsb);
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

// Whether an `fcmp` compares its operands swapped, and the condition that
// reads the result from either a quiet or a signaling comparison.
fn fcmp_flags(pred: FPred) -> (bool, Cc) {
    match pred {
        FPred::OGt | FPred::QGt => (false, Cc::A),
        FPred::OGe | FPred::QGe => (false, Cc::Ae),
        FPred::OLt | FPred::QLt => (true, Cc::A),
        FPred::OLe | FPred::QLe => (true, Cc::Ae),
        FPred::OEq => (false, Cc::E),
        FPred::UNe => (false, Cc::Ne),
        FPred::ONe => (false, Cc::Ne),
        FPred::Uno => (false, Cc::P),
    }
}

fn sig_mentions_f80(sig: &Signature) -> bool {
    sig.params
        .iter()
        .chain(&sig.ret)
        .any(|p| matches!(p.ty(), Type::F80 | Type::F128))
}

// Whether selecting `kind` may use the x87 scratch slot.
fn mentions_f80(kind: &InstKind, decls: &IdTable<FuncId, FuncDecl>) -> bool {
    match kind {
        InstKind::FBin { ty, .. }
        | InstKind::FCmp { ty, .. }
        | InstKind::FNeg { ty, .. }
        | InstKind::Load { ty, .. }
        | InstKind::Store { ty, .. }
        | InstKind::LoadPtr { ty, .. }
        | InstKind::StorePtr { ty, .. } => matches!(*ty, Type::F80 | Type::F128),
        InstKind::Convert { kind, .. } => {
            let (from, to) = kind.float_sides();
            matches!(
                (from, to),
                (Some(Type::F80 | Type::F128), _) | (_, Some(Type::F80 | Type::F128))
            )
        }
        InstKind::Call { callee, varargs, .. } => {
            callee.sig(decls).is_some_and(sig_mentions_f80)
                || varargs
                    .iter()
                    .any(|p| matches!(p.ty(), Type::F80 | Type::F128))
        }
        _ => kind.uses().any(|v| matches!(v, Value::F128Const(_))),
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
        AbiParam, Block, BlockId, FuncId, Function, Inst, InstKind, Linkage, NarrowInt, Program,
        RegId, Signature, SlotId, Type, UbFlags, Value,
    };

    fn switch_tables(cases: &[(i64, i64)], signed: bool) -> Vec<(i64, usize)> {
        fn entries(plan: &SwitchPlan<'_, ()>, tables: &mut Vec<(i64, usize)>) {
            match plan {
                SwitchPlan::Linear(_) => {}
                SwitchPlan::Pivot { left, right, .. } | SwitchPlan::Split { left, right, .. } => {
                    entries(left, tables);
                    entries(right, tables);
                }
                SwitchPlan::Table { cases, len } => tables.push((cases[0].0, *len)),
            }
        }
        let cases: Vec<_> = cases.iter().map(|&(lo, hi)| (lo, hi, ())).collect();
        let mut sorted: Vec<_> = cases.iter().collect();
        sorted.sort_by_key(|c| switch_key(c.0, signed));
        let mut tables = Vec::new();
        entries(&plan_switch(&sorted, signed), &mut tables);
        tables
    }

    #[test]
    fn switch_clusters_use_arm_count_and_covered_density() {
        assert!(switch_tables(&[(0, 4), (5, 5), (6, 6), (7, 11)], true).is_empty());
        assert!(switch_tables(&[(0, 0), (3, 3), (6, 6), (9, 9), (12, 12)], true).is_empty());
        assert_eq!(
            switch_tables(&[(0, 0), (2, 3), (6, 6), (9, 9), (12, 14)], true),
            [(0, 15)]
        );
        let exact_density = [(0, 1), (5, 6), (10, 11), (15, 16), (23, 24)];
        assert_eq!(switch_tables(&exact_density, true), [(0, 25)]);
    }

    #[test]
    fn switch_clusters_split_sparse_outliers() {
        let cases = [
            (800, 800),
            (-1000, -930),
            (-3, -3),
            (-2, -2),
            (-1, 0),
            (2, 2),
            (4, 4),
            (100, 100),
            (101, 101),
            (103, 103),
            (105, 107),
            (108, 108),
        ];
        assert_eq!(switch_tables(&cases, true), [(-3, 8), (100, 9)]);
    }

    #[test]
    fn switch_clusters_respect_signedness_and_widen_span() {
        let cases = [(-3, -3), (-2, -2), (-1, -1), (0, 0), (1, 1)];
        assert_eq!(switch_tables(&cases, true), [(-3, 5)]);
        assert!(switch_tables(&cases, false).is_empty());
        let cases = [
            (i64::MAX - 2, i64::MAX - 2),
            (i64::MAX - 1, i64::MAX - 1),
            (i64::MAX, i64::MAX),
            (i64::MIN, i64::MIN),
            (i64::MIN + 1, i64::MIN + 1),
        ];
        assert!(switch_tables(&cases, true).is_empty());
        assert_eq!(switch_tables(&cases, false), [(i64::MAX - 2, 5)]);
        assert!(switch_tables(&[(i64::MIN, i64::MAX)], true).is_empty());
        let cases = [
            (i64::MIN, i64::MAX - 4),
            (i64::MAX - 3, i64::MAX - 3),
            (i64::MAX - 2, i64::MAX - 2),
            (i64::MAX - 1, i64::MAX - 1),
            (i64::MAX, i64::MAX),
        ];
        assert!(switch_tables(&cases, true).is_empty());
    }

    fn span() -> Span {
        Span { start: 0, end: 0, src: 0 }
    }

    fn vcfg_test_func(sig: Signature, blocks: Vec<Block>) -> (Function, FuncDecl) {
        let decl = FuncDecl {
            name: "f".into(),
            sig,
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        };
        let func = Function {
            id: <FuncId as crate::types::Id>::from_index(0),
            slots: vec![Type::I64.into()],
            blocks,
            span: span(),
            label_blocks: vec![],
        };
        (func, decl)
    }

    fn vinst(kind: InstKind) -> Inst {
        Inst { fenv_access: false, kind, span: span() }
    }

    fn int_blocks() -> Vec<Block> {
        vec![
            Block {
                id: BlockId(0),
                params: vec![],
                insts: vec![
                    vinst(InstKind::Load {
                        dst: RegId(0),
                        slot: SlotId(0),
                        ty: Type::I64,
                        signed: true,
                    }),
                    vinst(InstKind::IBin {
                        dst: RegId(1),
                        op: crate::ir::IBinOp::Add,
                        lhs: Value::Reg(RegId(0)),
                        rhs: Value::Const(1),
                        ty: Type::I64,
                        flags: UbFlags::default(),
                    }),
                ],
                term: Terminator::cond_br(Value::Reg(RegId(1)), BlockId(1), BlockId(2)),
            },
            Block {
                id: BlockId(1),
                params: vec![],
                insts: vec![],
                term: Terminator::Ret(Some(Value::Reg(RegId(1)))),
            },
            Block {
                id: BlockId(2),
                params: vec![],
                insts: vec![],
                term: Terminator::Ret(Some(Value::Const(0))),
            },
        ]
    }

    #[test]
    fn vcfg_eligible_integer_slice_selects() {
        let sig = Signature {
            params: vec![AbiParam::i64()],
            ret: Some(AbiParam::i64()),
            variadic: false,
        };
        let (func, decl) = vcfg_test_func(sig, int_blocks());
        assert!(vcfg_eligible(&func, &decl));
        let vfunc = select_vcfg(&func).expect("eligible function selects");
        assert_eq!(vfunc.blocks.len(), 3);
        assert_eq!(vfunc.blocks[0].insts[1].dst(), Some(VReg::gpr(RegId(1))));
        assert!(matches!(&vfunc.blocks[0].term, VTerm::CondBr { .. }));
        assert!(vfunc.to_string().contains("%1 = add i64 %0, 1"));
    }

    #[test]
    fn vcfg_block_parameters_select() {
        // bb1 takes %1 as a parameter; bb0 passes %0 on the edge
        let sig = Signature {
            params: vec![AbiParam::i64()],
            ret: Some(AbiParam::i64()),
            variadic: false,
        };
        let mut blocks = int_blocks();
        blocks[1].params = vec![crate::ir::BlockParam { reg: RegId(9), ty: Type::I64 }];
        let (func, decl) = vcfg_test_func(sig, blocks);
        assert!(vcfg_eligible(&func, &decl));
        let vfunc = select_vcfg(&func).expect("params select");
        assert_eq!(vfunc.blocks[1].params.len(), 1);
        assert_eq!(vfunc.blocks[1].params[0].reg, RegId(9));
    }

    #[test]
    fn vcfg_ineligible_outside_slice_falls_back() {
        let int_sig = || Signature {
            params: vec![AbiParam::i64()],
            ret: Some(AbiParam::i64()),
            variadic: false,
        };
        // an f64 instruction is in the slice, and so is an f80 one (x87 class)
        let mut blocks = int_blocks();
        blocks[0].insts[1] = vinst(InstKind::FBin {
            dst: RegId(1),
            op: crate::ir::FBinOp::Add,
            lhs: Value::Reg(RegId(0)),
            rhs: Value::FConst(1.0),
            ty: Type::F64,
            mode: crate::ir::FpMode::Strict,
        });
        let (func, decl) = vcfg_test_func(int_sig(), blocks);
        assert!(vcfg_eligible(&func, &decl));
        let vfunc = select_vcfg(&func).expect("f64 selects");
        assert_eq!(
            vfunc.blocks[0].insts[1].dst().map(|d| d.class),
            Some(VClass::Xmm)
        );
        let mut blocks = int_blocks();
        blocks[0].insts[1] = vinst(InstKind::FBin {
            dst: RegId(1),
            op: crate::ir::FBinOp::Add,
            lhs: Value::Reg(RegId(0)),
            rhs: Value::FConst(1.0),
            ty: Type::F80,
            mode: crate::ir::FpMode::Strict,
        });
        let (func, decl) = vcfg_test_func(int_sig(), blocks);
        assert!(vcfg_eligible(&func, &decl));
        let vfunc = select_vcfg(&func).expect("f80 selects");
        assert_eq!(
            vfunc.blocks[0].insts[1].dst().map(|d| d.class),
            Some(VClass::X87)
        );
        // a scalar direct call is in the slice, variadic callee included
        let mut blocks = int_blocks();
        blocks[0].insts[1] = vinst(InstKind::Call {
            dst: None,
            callee: crate::ir::Callee::Direct(
                <FuncId as crate::types::Id>::from_index(0),
                int_sig(),
            ),
            args: vec![Value::Reg(RegId(0))],
            varargs: vec![],
            forward_varargs: false,
        });
        let (func, decl) = vcfg_test_func(int_sig(), blocks);
        assert!(vcfg_eligible(&func, &decl));
        assert!(select_vcfg(&func).is_some());
        let mut blocks = int_blocks();
        blocks[0].insts[1] = vinst(InstKind::Call {
            dst: None,
            callee: crate::ir::Callee::Direct(
                <FuncId as crate::types::Id>::from_index(0),
                Signature { variadic: true, ..int_sig() },
            ),
            args: vec![Value::Reg(RegId(0))],
            varargs: vec![],
            forward_varargs: false,
        });
        let (func, decl) = vcfg_test_func(int_sig(), blocks);
        assert!(vcfg_eligible(&func, &decl));
        assert!(select_vcfg(&func).is_some());
        // a switch terminator stays abstract in the virtual CFG (R3c)
        let mut blocks = int_blocks();
        blocks[0].term = Terminator::Switch {
            scrut: Value::Reg(RegId(0)),
            ty: Type::I64,
            signed: true,
            cases: vec![(0, 0, crate::ir::BlockCall::new(BlockId(1)))],
            default: crate::ir::BlockCall::new(BlockId(2)),
        };
        let (func, decl) = vcfg_test_func(int_sig(), blocks);
        assert!(vcfg_eligible(&func, &decl));
        let vfunc = select_vcfg(&func).expect("switch selects");
        assert!(matches!(
            &vfunc.blocks[0].term,
            VTerm::Switch { signed: true, .. }
        ));
        assert_eq!(
            vfunc.blocks[0].term.edges().collect::<Vec<_>>(),
            vec![BlockId(1), BlockId(2)]
        );
        // a variadic signature is in the slice too
        let sig = Signature { variadic: true, ..int_sig() };
        let (func, decl) = vcfg_test_func(sig, int_blocks());
        assert!(vcfg_eligible(&func, &decl));
        // f64, f80 and aggregate parameters are all in the slice
        let sig = Signature {
            params: vec![AbiParam::wide(Type::F64).unwrap()],
            ret: Some(AbiParam::i64()),
            variadic: false,
        };
        let (func, decl) = vcfg_test_func(sig, int_blocks());
        assert!(vcfg_eligible(&func, &decl));
        let sig = Signature {
            params: vec![AbiParam::wide(Type::F80).unwrap()],
            ret: Some(AbiParam::i64()),
            variadic: false,
        };
        let (func, decl) = vcfg_test_func(sig, int_blocks());
        assert!(vcfg_eligible(&func, &decl));
        let sig = Signature {
            params: vec![AbiParam::agg(8, 8, crate::types::AggBytes::NONE)],
            ret: Some(AbiParam::i64()),
            variadic: false,
        };
        let (func, decl) = vcfg_test_func(sig, int_blocks());
        assert!(vcfg_eligible(&func, &decl));
    }

    #[test]
    fn vcfg_stack_only_emission_shapes_function() {
        let sig = Signature {
            params: vec![AbiParam::i64()],
            ret: Some(AbiParam::i64()),
            variadic: false,
        };
        let (func, decl) = vcfg_test_func(sig, int_blocks());
        let vfunc = select_vcfg(&func).expect("eligible function selects");
        let mut decls = IdTable::new();
        let id = decls.push(decl.clone());
        assert_eq!(id, func.id);
        let globals = IdTable::new();
        let mfunc = select_function_vcfg(
            &func,
            &vfunc,
            &decl,
            &decls,
            &globals,
            &SysV64,
            None,
            FoldPlan::empty(),
            false,
        )
        .unwrap();
        assert_eq!(mfunc.name, "f");
        assert!(matches!(mfunc.insts[0], MInst::PushRbp));
        assert!(
            mfunc
                .insts
                .iter()
                .any(|i| matches!(i, MInst::Label(LabelId(1))))
        );
        assert!(mfunc.insts.iter().any(|i| matches!(i, MInst::Ret)));
        assert!(
            mfunc
                .insts
                .iter()
                .any(|i| matches!(i, MInst::FrameEvent(FrameEvent::EstablishRbp)))
        );
        // the addition expands through rax with an immediate and stores
        // to a spill home
        assert!(
            mfunc
                .insts
                .iter()
                .any(|i| matches!(i, MInst::AluImm { op: AluOp::Add, dst: Reg::Rax, imm: 1 }))
        );
    }

    // Hand-built IR with block parameters (mem2reg is not on main yet):
    // a loop swapping two parameters three times, selected through the
    // virtual CFG, linked and run. 75 = 7*10+5 after three swaps.
    #[test]
    fn vcfg_parameter_loop_executes() {
        let mut decls = IdTable::new();
        let sig = Signature { params: vec![], ret: Some(AbiParam::i64()), variadic: false };
        let id = decls.push(FuncDecl {
            name: "f".into(),
            sig,
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let const_inst = |dst: u32, v: i64| {
            vinst(InstKind::IBin {
                dst: RegId(dst),
                op: crate::ir::IBinOp::Add,
                lhs: Value::Const(v),
                rhs: Value::Const(0),
                ty: Type::I64,
                flags: UbFlags::default(),
            })
        };
        let bin = |dst: u32, op, lhs: RegId, rhs: Value| {
            vinst(InstKind::IBin {
                dst: RegId(dst),
                op,
                lhs: Value::Reg(lhs),
                rhs,
                ty: Type::I64,
                flags: UbFlags::default(),
            })
        };
        let call =
            |block: u32, args: Vec<Value>| crate::ir::BlockCall { block: BlockId(block), args };
        let bb1 = Block {
            id: BlockId(1),
            params: vec![
                crate::ir::BlockParam { reg: RegId(3), ty: Type::I64 },
                crate::ir::BlockParam { reg: RegId(4), ty: Type::I64 },
                crate::ir::BlockParam { reg: RegId(5), ty: Type::I64 },
            ],
            insts: vec![
                vinst(InstKind::ICmp {
                    dst: RegId(6),
                    pred: crate::ir::IPred::SLt,
                    lhs: Value::Reg(RegId(5)),
                    rhs: Value::Const(3),
                    ty: Type::I64,
                }),
                bin(7, crate::ir::IBinOp::Add, RegId(5), Value::Const(1)),
            ],
            term: Terminator::CondBr {
                cond: Value::Reg(RegId(6)),
                then_bb: call(
                    1,
                    vec![
                        Value::Reg(RegId(4)),
                        Value::Reg(RegId(3)),
                        Value::Reg(RegId(7)),
                    ],
                ),
                else_bb: call(2, vec![]),
            },
        };
        let func = Function {
            id,
            slots: vec![],
            blocks: vec![
                Block {
                    id: BlockId(0),
                    params: vec![],
                    insts: vec![const_inst(0, 5), const_inst(1, 7), const_inst(2, 0)],
                    term: Terminator::Br(call(
                        1,
                        vec![
                            Value::Reg(RegId(0)),
                            Value::Reg(RegId(1)),
                            Value::Reg(RegId(2)),
                        ],
                    )),
                },
                bb1,
                Block {
                    id: BlockId(2),
                    params: vec![],
                    insts: vec![
                        bin(8, crate::ir::IBinOp::Mul, RegId(3), Value::Const(10)),
                        bin(9, crate::ir::IBinOp::Add, RegId(8), Value::Reg(RegId(4))),
                    ],
                    term: Terminator::Ret(Some(Value::Reg(RegId(9)))),
                },
            ],
            span: span(),
            label_blocks: vec![],
        };
        let prog = Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![func],
        };
        let machine = select_program_cfg(&prog, &SysV64, &CodegenMode::virtual_cfg())
            .expect("vcfg selection");
        let encoded = crate::backend::encode(machine);
        let obj = crate::backend::emit_object(&encoded).expect("object emission");
        let dir = std::env::temp_dir().join(format!("chellsey_vcfg_params_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let obj_path = dir.join("f.o");
        std::fs::write(&obj_path, &obj).unwrap();
        let driver = dir.join("driver.c");
        std::fs::write(
            &driver,
            "extern long f(void);\nint main(void){ return f() != 75; }\n",
        )
        .unwrap();
        let exe = dir.join("prog");
        let linked = std::process::Command::new("gcc")
            .arg(&driver)
            .arg(&obj_path)
            .arg("-o")
            .arg(&exe)
            .status();
        let Ok(link_status) = linked else {
            eprintln!("skipping execution test: gcc unavailable");
            return;
        };
        assert!(link_status.success(), "linking the vcfg object failed");
        let ran = std::process::Command::new(&exe).status().expect("run exec");
        assert!(ran.success(), "parameter loop returned the wrong value");
    }

    #[test]
    fn frame_resolves_spills_and_saves_registers_across_an_aligned_call() {
        let mut decls = IdTable::new();
        let sig = Signature { params: vec![], ret: None, variadic: false };
        let callee = SysV64.classify(&sig).unwrap();
        let call = SysV64
            .classify(&Signature { params: vec![AbiParam::i64(); 7], ret: None, variadic: false })
            .unwrap();
        let id = decls.push(FuncDecl {
            name: "framed".into(),
            sig,
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let func = Function {
            id,
            slots: vec![Type::I64.into(), Type::Agg { size: 32, align: 32 }.into()],
            blocks: vec![],
            span: span(),
            label_blocks: vec![],
        };
        // Supply a duplicated and unsorted set to check unique saves in
        // stable register order and restores in reverse order.
        let frame = FrameLayout::compute(
            &func,
            &decls,
            &callee,
            [&call],
            &[],
            SpillSlots { scalar: 3, wide: 1 },
            RegSet::from_regs(&[Reg::R15, Reg::Rbx, Reg::R12, Reg::Rbx]),
        )
        .unwrap();
        let off = FrameOffset::new;
        assert_eq!(frame.spill(SpillSlot::Scalar(2)), off(-24));
        assert_eq!(frame.spill(SpillSlot::Wide(0)), off(-48));
        assert_eq!(frame.x87_scratch(0), Some(off(-64)));
        assert!(matches!(frame.try_local(SlotId(0)), Some(LocalLoc::Rbp(p)) if p == off(-72)));
        assert!(matches!(frame.try_local(SlotId(1)), Some(LocalLoc::Rsp(p)) if p.disp() == 32));
        assert_eq!(frame.outgoing, 8);
        assert_eq!(
            frame.saved,
            [
                (Reg::Rbx, off(-80)),
                (Reg::R12, off(-88)),
                (Reg::R15, off(-96))
            ]
        );

        let mut code = Vec::new();
        frame.emit_prologue(&mut code);
        code.push(MInst::Call { callee: "callee".into() });
        frame.emit_epilogue(&mut code);
        frame.emit_epilogue(&mut code);
        let save = |reg, disp| [FrameEvent::Save(reg, off(disp))];
        let events: Vec<_> = code
            .iter()
            .filter_map(|inst| match inst {
                MInst::FrameEvent(event) => Some(*event),
                _ => None,
            })
            .collect();
        let epilogue = [
            FrameEvent::BeginEpilogue,
            FrameEvent::Restore(Reg::R15),
            FrameEvent::Restore(Reg::R12),
            FrameEvent::Restore(Reg::Rbx),
            FrameEvent::Leave,
            FrameEvent::EndEpilogue,
        ];
        assert_eq!(
            events,
            [
                &[FrameEvent::PushRbp, FrameEvent::EstablishRbp][..],
                &save(Reg::Rbx, -80),
                &save(Reg::R12, -88),
                &save(Reg::R15, -96),
                &epilogue,
                &epilogue,
            ]
            .concat()
        );
        let mut rsp = 0x1018;
        for inst in code.iter().take_while(|i| !matches!(i, MInst::Call { .. })) {
            match inst {
                MInst::PushRbp => rsp -= 8,
                MInst::SubRsp(size) => rsp -= size.bytes(),
                MInst::AndRsp(mask) => rsp &= mask,
                _ => {}
            }
        }
        assert_eq!(rsp % 32, 0);
        let saves: Vec<_> = code
            .iter()
            .filter_map(|inst| match inst {
                MInst::Store { addr: Mem::Frame(off), src, width: ScalarWidth::B8 } => {
                    Some((*src, *off))
                }
                _ => None,
            })
            .collect();
        assert_eq!(saves, frame.saved);
        let restores: Vec<_> = code
            .iter()
            .filter_map(|inst| match inst {
                MInst::Load { dst, addr: Mem::Frame(off), mode: LoadMode::Qword } => {
                    Some((*dst, *off))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            restores,
            saves
                .iter()
                .rev()
                .copied()
                .cycle()
                .take(6)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn short_lived_values_share_a_small_frame_except_at_returns_twice() {
        let mut decls = IdTable::new();
        let checkpoint_sig = Signature { params: vec![], ret: None, variadic: false };
        let checkpoint = decls.push(FuncDecl {
            name: "checkpoint".into(),
            sig: checkpoint_sig.clone(),
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let id = decls.push(FuncDecl {
            name: "chain".into(),
            sig: Signature { params: vec![], ret: Some(AbiParam::i64()), variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let count = 4096;
        let mut value = Value::Const(0);
        let mut insts: Vec<_> = (0..count)
            .map(|i| {
                let dst = RegId(i);
                let lhs = std::mem::replace(&mut value, Value::Reg(dst));
                Inst {
                    fenv_access: false,
                    kind: InstKind::IBin {
                        dst,
                        op: IBinOp::Add,
                        lhs,
                        rhs: Value::Const(1),
                        ty: Type::I64,
                        flags: UbFlags::default(),
                    },
                    span: span(),
                }
            })
            .collect();
        insts.push(Inst {
            fenv_access: false,
            kind: InstKind::Call {
                dst: None,
                callee: Callee::Direct(checkpoint, checkpoint_sig),
                args: vec![],
                varargs: vec![],
                forward_varargs: false,
            },
            span: span(),
        });
        let block = Block {
            params: vec![],
            id: BlockId(0),
            insts,
            term: Terminator::Ret(Some(value)),
        };
        let func = Function {
            id,
            slots: vec![],
            blocks: vec![block],
            label_blocks: vec![],
            span: span(),
        };
        let mut prog = Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![func],
        };
        let frame_size = |prog: &Program| {
            select_program_with(prog, &SysV64).unwrap().funcs[0]
                .frame_size()
                .unwrap()
                .bytes()
        };
        assert_eq!(frame_size(&prog), 16);
        prog.decls[checkpoint].returns_twice = true;
        assert_eq!(frame_size(&prog), count as i32 * 8);
    }

    #[test]
    fn selects_seven_param_callee_and_nine_arg_caller() {
        let mut decls = IdTable::new();
        let seven_id = decls.push(FuncDecl {
            name: "seven".into(),
            sig: Signature {
                params: vec![AbiParam::signed(NarrowInt::I32); 7],
                ret: Some(AbiParam::signed(NarrowInt::I32)),
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let ext7_id = decls.push(FuncDecl {
            name: "ext7".into(),
            sig: Signature {
                params: vec![AbiParam::signed(NarrowInt::I32); 7],
                ret: None,
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let ext9_id = decls.push(FuncDecl {
            name: "ext9".into(),
            sig: Signature {
                params: vec![AbiParam::signed(NarrowInt::I32); 9],
                ret: None,
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let caller_id = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let callee = Function {
            id: seven_id,
            slots: vec![Type::I32.into(); 7],
            blocks: vec![Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(Some(Value::Const(0))),
            }],
            span: span(),
            label_blocks: vec![],
        };
        let calls = vec![
            Inst {
                fenv_access: false,
                kind: InstKind::Call {
                    dst: None,
                    callee: Callee::Direct(ext7_id, decls[ext7_id].sig.clone()),
                    args: vec![Value::Const(1); 7],
                    varargs: vec![],
                    forward_varargs: false,
                },
                span: span(),
            },
            Inst {
                fenv_access: false,
                kind: InstKind::Call {
                    dst: None,
                    callee: Callee::Direct(ext9_id, decls[ext9_id].sig.clone()),
                    args: vec![Value::Const(2); 9],
                    varargs: vec![],
                    forward_varargs: false,
                },
                span: span(),
            },
        ];
        let caller = Function {
            id: caller_id,
            slots: vec![],
            blocks: vec![Block {
                params: vec![],
                id: BlockId(0),
                insts: calls,
                term: Terminator::Ret(None),
            }],
            span: span(),
            label_blocks: vec![],
        };
        let prog = select_program(&Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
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
            sig: Signature {
                params: vec![AbiParam::signed(NarrowInt::I32); 7],
                ret: None,
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let caller_id = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let call = Inst {
            fenv_access: false,
            kind: InstKind::Call {
                dst: None,
                callee: Callee::Direct(ext7_id, decls[ext7_id].sig.clone()),
                args: vec![Value::Const(7); 7],
                varargs: vec![],
                forward_varargs: false,
            },
            span: span(),
        };
        let func = Function {
            id: caller_id,
            slots: vec![],
            blocks: vec![Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![call],
                term: Terminator::Ret(None),
            }],
            span: span(),
            label_blocks: vec![],
        };
        let prog = select_program(&Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![func],
        })
        .unwrap();
        assert_eq!(prog.funcs[0].frame_size().map(FrameSize::bytes), Some(16));
    }

    #[test]
    fn external_narrow_stack_arg_normalizes_in_caller_not_callee_prologue() {
        let mut decls = IdTable::new();
        let mut params = vec![AbiParam::i64(); 6];
        params.push(AbiParam::signed(NarrowInt::I8));
        let narrow_id = decls.push(FuncDecl {
            name: "narrow_stack".into(),
            sig: Signature { params, ret: None, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let caller_id = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let mut slots = vec![Type::I64.into(); 6];
        slots.push(Type::I8.into());
        let callee = Function {
            id: narrow_id,
            slots,
            blocks: vec![Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(None),
            }],
            span: span(),
            label_blocks: vec![],
        };
        let caller = Function {
            id: caller_id,
            slots: vec![],
            blocks: vec![Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![Inst {
                    fenv_access: false,
                    kind: InstKind::Call {
                        dst: None,
                        callee: Callee::Direct(narrow_id, decls[narrow_id].sig.clone()),
                        args: vec![Value::Const(-5); 7],
                        varargs: vec![],
                        forward_varargs: false,
                    },
                    span: span(),
                }],
                term: Terminator::Ret(None),
            }],
            span: span(),
            label_blocks: vec![],
        };
        let prog = select_program(&Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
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
            sig: Signature {
                params: vec![],
                ret: Some(AbiParam::signed(NarrowInt::I8)),
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature {
                params: vec![],
                ret: Some(AbiParam::signed(NarrowInt::I8)),
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let call = Inst {
            fenv_access: false,
            kind: InstKind::Call {
                dst: Some(RegId(0)),
                callee: Callee::Direct(narrow_id, decls[narrow_id].sig.clone()),
                args: vec![],
                varargs: vec![],
                forward_varargs: false,
            },
            span: span(),
        };
        let func = Function {
            id: f_id,
            slots: vec![],
            blocks: vec![Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![call],
                term: Terminator::Ret(Some(Value::Reg(RegId(0)))),
            }],
            span: span(),
            label_blocks: vec![],
        };
        let prog = select_program(&Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![func],
        })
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
        assert_eq!(ext_count, 1);
    }

    #[test]
    fn unused_unsupported_decl_is_not_classified_and_repeated_calls_share_plan() {
        let mut decls = IdTable::new();
        let _unused_fp = decls.push(FuncDecl {
            name: "unused_fp".into(),
            sig: Signature {
                params: vec![AbiParam::wide(Type::F64).unwrap()],
                ret: None,
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let ext_a = decls.push(FuncDecl {
            name: "ext_a".into(),
            sig: Signature {
                params: vec![AbiParam::signed(NarrowInt::I8)],
                ret: Some(AbiParam::unsigned(NarrowInt::I16)),
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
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
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let caller = decls.push(FuncDecl {
            name: "caller".into(),
            sig: Signature { params: vec![], ret: None, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let func = Function {
            id: caller,
            slots: vec![],
            blocks: vec![Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![
                    Inst {
                        fenv_access: false,
                        kind: InstKind::Call {
                            dst: Some(RegId(0)),
                            callee: Callee::Direct(ext_a, decls[ext_a].sig.clone()),
                            args: vec![Value::Const(-1)],
                            varargs: vec![],
                            forward_varargs: false,
                        },
                        span: span(),
                    },
                    Inst {
                        fenv_access: false,
                        kind: InstKind::Call {
                            dst: None,
                            callee: Callee::Direct(ext_b, decls[ext_b].sig.clone()),
                            args: vec![Value::Const(1); 7],
                            varargs: vec![],
                            forward_varargs: false,
                        },
                        span: span(),
                    },
                    Inst {
                        fenv_access: false,
                        kind: InstKind::Call {
                            dst: Some(RegId(1)),
                            callee: Callee::Direct(ext_a, decls[ext_a].sig.clone()),
                            args: vec![Value::Const(-2)],
                            varargs: vec![],
                            forward_varargs: false,
                        },
                        span: span(),
                    },
                ],
                term: Terminator::Ret(None),
            }],
            span: span(),
            label_blocks: vec![],
        };
        let prog = select_program(&Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![func],
        })
        .unwrap();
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
            sig: Signature { params: vec![], ret: None, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });

        // A sparse ID is harmless when packing, but the dedicated frame
        // still diagnoses overflow rather than panicking on `d + 1`.
        let huge_reg = Function {
            id: f_id,
            slots: vec![],
            blocks: vec![Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![Inst {
                    fenv_access: false,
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
            label_blocks: vec![],
        };
        let sparse = Program {
            decls: decls.clone(),
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![huge_reg],
        };
        assert_eq!(
            select_program(&sparse).unwrap().funcs[0]
                .frame_size()
                .map(FrameSize::bytes),
            Some(16)
        );

        // Aggregate size overflowing usize must diagnose, never panic in `used + size`.
        let huge_agg = Function {
            id: f_id,
            slots: vec![
                Type::I64.into(),
                Type::Agg { size: usize::MAX, align: 16 }.into(),
            ],
            blocks: vec![Block {
                params: vec![],
                id: BlockId(0),
                insts: vec![],
                term: Terminator::Ret(None),
            }],
            span: span(),
            label_blocks: vec![],
        };
        assert!(
            select_program(&Program {
                decls: decls.clone(),
                globals: IdTable::new(),
                file_asm: vec![],
                funcs: vec![huge_agg],
            })
            .is_err()
        );

        // Defined globals select into `.data`/`.rodata`/`.bss` and emit valid ELF.
        let mut globals = IdTable::new();
        let g_data = globals.push(GlobalDecl {
            name: "g".into(),
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            size: 4,
            align: 4,
            readonly: false,
            thread_local: false,
            init: Some(GlobalInit::bytes(vec![1, 2, 3, 4], vec![])),
        });
        let g_bss = globals.push(GlobalDecl {
            name: "z".into(),
            linkage: Linkage::Internal,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            size: 8,
            align: 8,
            readonly: false,
            thread_local: false,
            init: Some(GlobalInit::Zero),
        });
        let g_ext = globals.push(GlobalDecl {
            name: "ext_g".into(),
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            size: 4,
            align: 4,
            readonly: false,
            thread_local: false,
            init: None,
        });
        let with_data = Program {
            decls: decls.clone(),
            globals,
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    params: vec![],
                    id: BlockId(0),
                    insts: vec![
                        Inst {
                            fenv_access: false,
                            kind: InstKind::GlobalAddr { dst: RegId(0), global: g_data },
                            span: span(),
                        },
                        Inst {
                            fenv_access: false,
                            kind: InstKind::GlobalAddr { dst: RegId(1), global: g_bss },
                            span: span(),
                        },
                        Inst {
                            fenv_access: false,
                            kind: InstKind::GlobalAddr { dst: RegId(2), global: g_ext },
                            span: span(),
                        },
                    ],
                    term: Terminator::Ret(None),
                }],
                span: span(),
                label_blocks: vec![],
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
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    params: vec![],
                    id: BlockId(0),
                    insts: vec![Inst {
                        fenv_access: false,
                        kind: InstKind::SlotAddr { dst: RegId(0), slot: SlotId(5) },
                        span: span(),
                    }],
                    term: Terminator::Ret(None),
                }],
                span: span(),
                label_blocks: vec![],
            }],
        };
        assert!(select_program(&bad_slot).is_err());

        let bad_arity = Program {
            decls,
            globals: IdTable::new(),
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    params: vec![],
                    id: BlockId(0),
                    insts: vec![Inst {
                        fenv_access: false,
                        kind: InstKind::Call {
                            dst: None,
                            callee: Callee::Direct(
                                f_id,
                                Signature { params: vec![], ret: None, variadic: false },
                            ),
                            args: vec![Value::Const(1)],
                            varargs: vec![],
                            forward_varargs: false,
                        },
                        span: span(),
                    }],
                    term: Terminator::Ret(None),
                }],
                span: span(),
                label_blocks: vec![],
            }],
        };
        assert!(select_program(&bad_arity).is_err());
    }

    #[test]
    fn selects_tls_sections_and_local_exec_vs_initial_exec() {
        let mut decls = IdTable::new();
        let f_id = decls.push(FuncDecl {
            name: "f".into(),
            sig: Signature { params: vec![], ret: None, variadic: false },
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        });
        let mut globals = IdTable::new();
        let t_init = globals.push(GlobalDecl {
            name: "t_init".into(),
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            size: 4,
            align: 4,
            readonly: true,
            thread_local: true,
            init: Some(GlobalInit::bytes(vec![7, 0, 0, 0], vec![])),
        });
        let t_zero = globals.push(GlobalDecl {
            name: "t_zero".into(),
            linkage: Linkage::Internal,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            size: 8,
            align: 8,
            readonly: true,
            thread_local: true,
            init: Some(GlobalInit::Zero),
        });
        let t_ext = globals.push(GlobalDecl {
            name: "t_ext".into(),
            linkage: Linkage::External,
            weak: false,
            visibility: crate::types::Visibility::Default,
            emission: Default::default(),
            size: 4,
            align: 4,
            readonly: false,
            thread_local: true,
            init: None,
        });
        let prog = Program {
            decls,
            globals,
            file_asm: vec![],
            funcs: vec![Function {
                id: f_id,
                slots: vec![],
                blocks: vec![Block {
                    params: vec![],
                    id: BlockId(0),
                    insts: vec![
                        Inst {
                            fenv_access: false,
                            kind: InstKind::GlobalAddr { dst: RegId(0), global: t_init },
                            span: span(),
                        },
                        Inst {
                            fenv_access: false,
                            kind: InstKind::GlobalAddr { dst: RegId(1), global: t_zero },
                            span: span(),
                        },
                        Inst {
                            fenv_access: false,
                            kind: InstKind::GlobalAddr { dst: RegId(2), global: t_ext },
                            span: span(),
                        },
                    ],
                    term: Terminator::Ret(None),
                }],
                span: span(),
                label_blocks: vec![],
            }],
        };
        let mprog = select_program(&prog).unwrap();
        assert_eq!(mprog.data.len(), 2);
        assert_eq!(mprog.data[0].section, DataSection::Tdata);
        assert_eq!(mprog.data[1].section, DataSection::Tbss);
        assert!(
            mprog.funcs[0]
                .insts
                .iter()
                .any(|i| matches!(i, MInst::AddTlsOffset { sym, .. } if sym == "t_init"))
        );
        assert!(
            mprog.funcs[0]
                .insts
                .iter()
                .any(|i| matches!(i, MInst::AddTlsOffset { sym, .. } if sym == "t_zero"))
        );
        assert!(
            mprog.funcs[0]
                .insts
                .iter()
                .any(|i| matches!(i, MInst::LoadGotTls { sym, .. } if sym == "t_ext"))
        );
    }

    // One program from single-function test programs, each renamed.
    fn module(funcs: Vec<(&str, Program)>) -> Program {
        let mut decls = IdTable::new();
        let mut out = Vec::new();
        for (name, mut prog) in funcs {
            let mut func = prog.funcs.pop().expect("one function");
            let mut decl = prog.decls[func.id].clone();
            decl.name = name.into();
            func.id = decls.push(decl);
            out.push(func);
        }
        Program { decls, globals: IdTable::new(), file_asm: vec![], funcs: out }
    }

    // Select, encode and link `prog` against a C `driver`, run the result
    // under the test memory cap, and return its output.
    fn run_ir(name: &str, prog: &Program, driver: &str) -> String {
        run_ir_cfg(name, prog, driver, false)
    }

    fn run_ir_cfg(name: &str, prog: &Program, driver: &str, virtual_cfg: bool) -> String {
        crate::ir::verify(prog).expect("valid IR");
        let mode = if virtual_cfg {
            CodegenMode::virtual_cfg()
        } else {
            CodegenMode::regalloc(crate::backend::regalloc::ScanOpts::default_pools())
        };
        let machine = select_program_cfg(prog, &SysV64, &mode).expect("selects");
        let elf = crate::backend::emit_object(&crate::backend::encode(machine)).unwrap();
        let dir = std::env::temp_dir().join(format!("chellsey-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ir.o"), elf).unwrap();
        std::fs::write(dir.join("driver.c"), driver).unwrap();
        let cc = std::process::Command::new("cc")
            .current_dir(&dir)
            .args([
                "-fuse-ld=mold",
                "-z",
                "noexecstack",
                "ir.o",
                "driver.c",
                "-o",
                "prog",
            ])
            .output()
            .expect("cc runs");
        assert!(
            cc.status.success(),
            "{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let run = std::process::Command::new("sh")
            .current_dir(&dir)
            .args(["-c", "ulimit -v 4194304; timeout 60 ./prog"])
            .output()
            .expect("prog runs");
        std::fs::remove_dir_all(&dir).ok();
        assert!(run.status.success(), "{:?}", run.status);
        String::from_utf8(run.stdout).unwrap()
    }

    fn ibin(op: IBinOp, dst: u32, lhs: Value, rhs: Value) -> InstKind {
        let (ty, flags) = (Type::I64, UbFlags::default());
        InstKind::IBin { dst: RegId(dst), op, lhs, rhs, ty, flags }
    }

    // Edge copies end to end, with shared spill homes: a loop rotating
    // three values and swapping two (cycles, on a critical back edge taken
    // through a stub), a join fed a constant on one arm and a register on
    // the other (both arms critical), the same through f64, and switch edges
    // with arguments under search, linear and jump-table lowering.
    #[test]
    fn edge_arguments_copy_in_parallel() {
        use crate::ir::analysis::build::{Builder, r};
        let i64s = |n| vec![AbiParam::i64(); n];
        let ret = Some(AbiParam::i64());
        let edge = |block, args| BlockCall { block, args };

        let mut f = Builder::new(&i64s(6), ret);
        let (head, exit) = (f.block(), f.block());
        for k in 0..6 {
            f.load(k, SlotId(k));
        }
        f.jump(head, (0..6).map(r).collect());
        f.at(head);
        for k in 10..16 {
            f.param(k, Type::I64);
        }
        f.inst(ibin(IBinOp::Add, 16, r(15), Value::Const(-1)));
        let ne = InstKind::ICmp {
            dst: RegId(17),
            pred: IPred::Ne,
            lhs: r(15),
            rhs: Value::Const(0),
            ty: Type::I64,
        };
        f.inst(ne).term(Terminator::CondBr {
            cond: r(17),
            then_bb: edge(head, vec![r(11), r(12), r(10), r(14), r(13), r(16)]),
            else_bb: BlockCall::new(exit),
        });
        // ((((a*16 + b)*16 + c)*16 + x)*16 + y)
        f.at(exit);
        let mut acc = r(10);
        for (k, next) in (11..15).enumerate() {
            let k = k as u32;
            f.inst(ibin(IBinOp::Mul, 20 + 2 * k, acc, Value::Const(16)));
            f.inst(ibin(IBinOp::Add, 21 + 2 * k, r(20 + 2 * k), r(next)));
            acc = r(21 + 2 * k);
        }
        f.ret(Some(acc));

        let mut g = Builder::new(&i64s(1), ret);
        let join = g.block();
        g.load(0, SlotId(0)).term(Terminator::CondBr {
            cond: r(0),
            then_bb: edge(join, vec![Value::Const(7)]),
            else_bb: edge(join, vec![r(0)]),
        });
        g.at(join).param(1, Type::I64);
        g.inst(ibin(IBinOp::Add, 2, r(1), Value::Const(100)))
            .ret(Some(r(2)));

        let f64p = AbiParam::wide(Type::F64).unwrap();
        let mut h = Builder::new(&[f64p], Some(f64p));
        let join = h.block();
        let gt = InstKind::FCmp {
            dst: RegId(1),
            pred: FPred::OGt,
            lhs: r(0),
            rhs: Value::FConst(0.0),
            ty: Type::F64,
            mode: crate::ir::FpMode::Strict,
        };
        h.load(0, SlotId(0)).inst(gt).term(Terminator::CondBr {
            cond: r(1),
            then_bb: edge(join, vec![r(0)]),
            else_bb: edge(join, vec![Value::FConst(-1.5)]),
        });
        h.at(join).param(2, Type::F64).ret(Some(r(2)));

        let switch = |cases: Vec<(i64, i64, BlockCall)>, default| {
            let mut s = Builder::new(&i64s(1), ret);
            let (one, two) = (s.block(), s.block());
            let cases = cases
                .into_iter()
                .map(|(lo, hi, e): (i64, i64, BlockCall)| {
                    (
                        i128::from(lo),
                        i128::from(hi),
                        BlockCall { block: [one, two][e.block.0 as usize], ..e },
                    )
                })
                .collect();
            let default = BlockCall { block: [one, two][1], args: default };
            s.load(0, SlotId(0)).term(Terminator::Switch {
                scrut: r(0),
                ty: Type::I64,
                signed: true,
                cases,
                default,
            });
            s.at(one).param(1, Type::I64);
            s.inst(ibin(IBinOp::Add, 2, r(1), Value::Const(1)))
                .ret(Some(r(2)));
            s.at(two).param(3, Type::I64);
            s.inst(ibin(IBinOp::Add, 4, r(3), Value::Const(2)))
                .ret(Some(r(4)));
            s.finish()
        };
        // case targets name bb1 as index 0 and bb2 as index 1
        let (to1, to2) = (BlockId(0), BlockId(1));
        let search = switch(
            vec![
                (1, 1, edge(to1, vec![Value::Const(10)])),
                (2, 2, edge(to1, vec![Value::Const(20)])),
                (3, 5, edge(to2, vec![Value::Const(30)])),
                (9, 9, edge(to1, vec![r(0)])),
            ],
            vec![r(0)],
        );
        let linear = switch(
            vec![
                (1, 1, edge(to1, vec![Value::Const(50)])),
                (2, 2, edge(to2, vec![r(0)])),
            ],
            vec![Value::Const(-2)],
        );
        let table = switch(
            vec![
                (1, 1, edge(to1, vec![Value::Const(10)])),
                (2, 2, edge(to1, vec![Value::Const(20)])),
                (3, 5, edge(to2, vec![Value::Const(30)])),
                (8, 8, edge(to2, vec![Value::Const(80)])),
                (9, 9, edge(to1, vec![r(0)])),
            ],
            vec![r(0)],
        );

        let prog = module(vec![
            ("f", f.finish()),
            ("g", g.finish()),
            ("h", h.finish()),
            ("s", search),
            ("t", linear),
            ("u", table),
        ]);
        let driver = r#"
            #include <stdio.h>
            long f(long, long, long, long, long, long);
            long g(long);
            double h(double);
            long s(long);
            long t(long);
            long u(long);
            int main(void) {
                for (long n = 0; n < 4; n++) printf("%lx ", f(1, 2, 3, 4, 5, n));
                printf("| %ld %ld %g %g |", g(0), g(5), h(2.5), h(-3.0));
                long xs[] = {1, 2, 4, 9, 7, -1};
                for (int i = 0; i < 6; i++) printf(" %ld", s(xs[i]));
                printf(" | %ld %ld %ld |", t(1), t(2), t(3));
                for (int i = 0; i < 6; i++) printf(" %ld", u(xs[i]));
                printf(" %ld\n", u(8));
                return 0;
            }
        "#;
        for virtual_cfg in [false, true] {
            assert_eq!(
                run_ir_cfg("edge-args", &prog, driver, virtual_cfg),
                "12345 23154 31245 12354 | 100 107 2.5 -1.5 | 11 21 32 10 9 1 | 51 4 0 | 11 21 32 10 9 1 82\n"
            );
        }
    }

    // A compare that ends its block and feeds the branch is fused only
    // when the branch is its sole use: here the successors read it too.
    #[test]
    fn branch_compare_used_elsewhere_is_not_fused() {
        use crate::ir::analysis::build::{Builder, r};
        let mut f = Builder::new(&[AbiParam::i64(), AbiParam::i64()], Some(AbiParam::i64()));
        let (then, other) = (f.block(), f.block());
        let lt = InstKind::ICmp {
            dst: RegId(2),
            pred: IPred::SLt,
            lhs: r(0),
            rhs: r(1),
            ty: Type::I64,
        };
        f.load(0, SlotId(0)).load(1, SlotId(1)).inst(lt);
        f.cond_br(r(2), then, other);
        f.at(then)
            .inst(ibin(IBinOp::Add, 3, r(2), Value::Const(10)));
        f.ret(Some(r(3)));
        f.at(other).ret(Some(r(2)));
        let prog = module(vec![("k", f.finish())]);
        let driver = r#"
            #include <stdio.h>
            long k(long, long);
            int main(void) { printf("%ld %ld\n", k(1, 2), k(2, 1)); return 0; }
        "#;
        for virtual_cfg in [false, true] {
            assert_eq!(
                run_ir_cfg("fuse-used", &prog, driver, virtual_cfg),
                "11 0\n"
            );
        }
    }

    // The constant folder's `eval` (src/types.rs) against the backend:
    // every integer operation, comparison and extension, and the f32/f64
    // arithmetic, comparisons, conversions and fneg, each compiled from
    // hand-built IR and run on an operand grid. Every result must equal
    // what `eval` computes; the pairs `eval` refuses (traps, NaNs,
    // out-of-range conversions) are not run.
    #[test]
    fn eval_agrees_with_the_backend() {
        use crate::ir::analysis::build::{Builder, r};
        use crate::types::{Scalar, eval_fneg};
        let (i64p, f64p, f32p) = (
            AbiParam::i64(),
            AbiParam::wide(Type::F64).unwrap(),
            AbiParam::wide(Type::F32).unwrap(),
        );
        let float_param = |ty| if ty == Type::F64 { f64p } else { f32p };
        // one function `name(params) -> ret` computing `kind` from its parameters
        let func = |params: &[AbiParam], ret: AbiParam, kind: InstKind| {
            let mut f = Builder::new(params, Some(ret));
            for k in 0..params.len() as u32 {
                f.load(k, SlotId(k));
            }
            f.inst(kind).ret(Some(r(9)));
            f.finish()
        };
        let ints: Vec<i64> = vec![
            0,
            1,
            -1,
            2,
            3,
            7,
            31,
            32,
            33,
            63,
            64,
            65,
            127,
            128,
            -128,
            255,
            256,
            0x7FFF_FFFF,
            -0x8000_0000,
            0xFFFF_FFFF,
            0x1_0000_0000,
            i64::MAX,
            i64::MIN,
            0x5555_5555_5555_5555,
        ];
        let doubles: Vec<f64> = vec![
            0.0,
            -0.0,
            1.0,
            -1.0,
            0.5,
            -2.5,
            3.0,
            0.1,
            1e10,
            -1e10,
            1e308,
            -1e308,
            5e-324,
            2.2250738585072014e-308,
            9007199254740993.0,
            9223372036854775807.0,
            -9223372036854775808.0,
            18446744073709551615.0,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            1e-40,
        ];
        let mut funcs = Vec::new();
        // The driver is a table of (function, operand bits) rows and one
        // dispatcher: cc compiles that quickly, unlike 25k direct calls.
        let mut rows = String::new();
        let mut names: Vec<String> = Vec::new();
        let mut want: Vec<u64> = Vec::new();
        let bits = |s: Scalar, ty: Type| match (s, ty) {
            (Scalar::Int(i), _) => i as u64,
            (Scalar::Int128(i), _) => i as u64,
            (Scalar::Float(x), Type::F32) => u64::from((x as f32).to_bits()),
            (Scalar::Float(x), _) => x.to_bits(),
        };
        let mut case = |name: String, args: Vec<(Scalar, Type)>, ret: Type, got: Scalar| {
            let f = names.iter().position(|n| *n == name).unwrap_or_else(|| {
                names.push(name);
                names.len() - 1
            });
            let a = args.first().map_or(0, |&(s, ty)| bits(s, ty));
            let b = args.get(1).map_or(0, |&(s, ty)| bits(s, ty));
            rows.push_str(&format!("{{{f}, {a}UL, {b}UL}},\n"));
            want.push(match (ret, got) {
                (Type::F32, Scalar::Float(x)) => u64::from((x as f32).to_bits()),
                (Type::F64, Scalar::Float(x)) => x.to_bits(),
                (_, Scalar::Int(i)) => i as u64,
                _ => unreachable!("result class matches the return type"),
            });
        };
        let int_ops = [
            IBinOp::Add,
            IBinOp::Sub,
            IBinOp::Mul,
            IBinOp::SDiv,
            IBinOp::UDiv,
            IBinOp::SRem,
            IBinOp::URem,
            IBinOp::And,
            IBinOp::Or,
            IBinOp::Xor,
            IBinOp::Shl,
            IBinOp::AShr,
            IBinOp::LShr,
        ];
        for (k, op) in int_ops.into_iter().enumerate() {
            let name = format!("ibin{k}");
            let (ty, flags) = (Type::I64, UbFlags::default());
            let kind = InstKind::IBin { dst: RegId(9), op, lhs: r(0), rhs: r(1), ty, flags };
            funcs.push((name.clone(), func(&[i64p, i64p], i64p, kind)));
            for &a in &ints {
                for &b in &ints {
                    let traps = matches!(
                        op,
                        IBinOp::SDiv | IBinOp::UDiv | IBinOp::SRem | IBinOp::URem
                    ) && (b == 0
                        || (matches!(op, IBinOp::SDiv | IBinOp::SRem) && a == i64::MIN && b == -1));
                    assert_eq!(op.eval(a, b).is_none(), traps, "{op} {a} {b}");
                    if let Some(v) = op.eval(a, b) {
                        let args = vec![(Scalar::Int(a), Type::I64), (Scalar::Int(b), Type::I64)];
                        case(name.clone(), args, Type::I64, Scalar::Int(v));
                    }
                }
            }
        }
        let preds = [
            IPred::Eq,
            IPred::Ne,
            IPred::SLt,
            IPred::SLe,
            IPred::SGt,
            IPred::SGe,
            IPred::ULt,
            IPred::ULe,
            IPred::UGt,
            IPred::UGe,
        ];
        for (k, pred) in preds.into_iter().enumerate() {
            let name = format!("icmp{k}");
            let kind = InstKind::ICmp { dst: RegId(9), pred, lhs: r(0), rhs: r(1), ty: Type::I64 };
            funcs.push((name.clone(), func(&[i64p, i64p], i64p, kind)));
            for &a in &ints {
                for &b in &ints {
                    let args = vec![(Scalar::Int(a), Type::I64), (Scalar::Int(b), Type::I64)];
                    case(
                        name.clone(),
                        args,
                        Type::I64,
                        Scalar::Int(pred.eval(a, b) as i64),
                    );
                }
            }
        }
        // conversions: (kind, operand type, result type)
        let mut casts = Vec::new();
        for kind in [CastKind::Sext8, CastKind::Sext16, CastKind::Sext32] {
            casts.push((kind, Type::I64, Type::I64));
        }
        for kind in [CastKind::Zext8, CastKind::Zext16, CastKind::Zext32] {
            casts.push((kind, Type::I64, Type::I64));
        }
        for ty in [Type::F32, Type::F64] {
            casts.push((CastKind::SIToF(ty), Type::I64, ty));
            casts.push((CastKind::UIToF(ty), Type::I64, ty));
            casts.push((CastKind::FToSI(ty), ty, Type::I64));
            casts.push((CastKind::FToUI(ty), ty, Type::I64));
        }
        casts.push((CastKind::FExt(Type::F32, Type::F64), Type::F32, Type::F64));
        casts.push((CastKind::FTrunc(Type::F64, Type::F32), Type::F64, Type::F32));
        let param = |ty: Type| if ty.is_float() { float_param(ty) } else { i64p };
        let operand = |ty: Type, i: usize| -> Option<Scalar> {
            match ty {
                Type::F32 => doubles.get(i).map(|&x| Scalar::Float(f64::from(x as f32))),
                Type::F64 => doubles.get(i).map(|&x| Scalar::Float(x)),
                _ => ints.get(i).map(|&x| Scalar::Int(x)),
            }
        };
        for (k, (kind, from, to)) in casts.into_iter().enumerate() {
            let name = format!("conv{k}");
            let conv = InstKind::Convert { dst: RegId(9), kind, val: r(0) };
            funcs.push((name.clone(), func(&[param(from)], param(to), conv)));
            for i in 0.. {
                let Some(v) = operand(from, i) else { break };
                if let Some(got) = kind.eval(v) {
                    case(name.clone(), vec![(v, from)], to, got);
                }
            }
        }
        for ty in [Type::F32, Type::F64] {
            let fp = float_param(ty);
            let mode = crate::ir::FpMode::Strict;
            for (k, op) in [FBinOp::Add, FBinOp::Sub, FBinOp::Mul, FBinOp::Div]
                .into_iter()
                .enumerate()
            {
                let name = format!("fbin{k}_{ty}");
                let kind = InstKind::FBin { dst: RegId(9), op, lhs: r(0), rhs: r(1), ty, mode };
                funcs.push((name.clone(), func(&[fp, fp], fp, kind)));
                for i in 0..doubles.len() {
                    for j in 0..doubles.len() {
                        let (Some(Scalar::Float(a)), Some(Scalar::Float(b))) =
                            (operand(ty, i), operand(ty, j))
                        else {
                            unreachable!()
                        };
                        if let Some(v) = op.eval(ty, a, b) {
                            let args = vec![(Scalar::Float(a), ty), (Scalar::Float(b), ty)];
                            case(name.clone(), args, ty, Scalar::Float(v));
                        }
                    }
                }
            }
            let preds = [
                FPred::OEq,
                FPred::UNe,
                FPred::OLt,
                FPred::OLe,
                FPred::OGt,
                FPred::OGe,
                FPred::QLt,
                FPred::QLe,
                FPred::QGt,
                FPred::QGe,
                FPred::ONe,
                FPred::Uno,
            ];
            for (k, pred) in preds.into_iter().enumerate() {
                let name = format!("fcmp{k}_{ty}");
                let kind = InstKind::FCmp { dst: RegId(9), pred, lhs: r(0), rhs: r(1), ty, mode };
                funcs.push((name.clone(), func(&[fp, fp], i64p, kind)));
                for i in 0..doubles.len() {
                    for j in 0..doubles.len() {
                        let (Some(Scalar::Float(a)), Some(Scalar::Float(b))) =
                            (operand(ty, i), operand(ty, j))
                        else {
                            unreachable!()
                        };
                        let args = vec![(Scalar::Float(a), ty), (Scalar::Float(b), ty)];
                        case(
                            name.clone(),
                            args,
                            Type::I64,
                            Scalar::Int(pred.eval(a, b) as i64),
                        );
                    }
                }
            }
            let name = format!("fneg_{ty}");
            let kind = InstKind::FNeg { dst: RegId(9), val: r(0), ty, mode };
            funcs.push((name.clone(), func(&[fp], fp, kind)));
            for i in 0..doubles.len() {
                let Some(Scalar::Float(a)) = operand(ty, i) else {
                    unreachable!()
                };
                if let Some(v) = eval_fneg(a) {
                    case(
                        name.clone(),
                        vec![(Scalar::Float(a), ty)],
                        ty,
                        Scalar::Float(v),
                    );
                }
            }
        }
        let mut decls = String::from(
            "#include <stdio.h>\n#include <string.h>\n\
             static double f64b(unsigned long b) { double x; memcpy(&x, &b, 8); return x; }\n\
             static float f32b(unsigned b) { float x; memcpy(&x, &b, 4); return x; }\n\
             static unsigned long b64(double x) { unsigned long b; memcpy(&b, &x, 8); return b; }\n\
             static unsigned long b32(float x) { unsigned b; memcpy(&b, &x, 4); return b; }\n",
        );
        // each function's declaration, and its dispatcher case: operands
        // from bits, the result back to bits
        let mut dispatch = String::new();
        for (name, prog) in &funcs {
            let sig = &prog.decls[prog.funcs[0].id].sig;
            let c = |p: &AbiParam| match p.ty() {
                Type::F64 => "double",
                Type::F32 => "float",
                _ => "long",
            };
            let params: Vec<&str> = sig.params.iter().map(c).collect();
            let ret = c(sig.ret.as_ref().unwrap());
            decls.push_str(&format!("{ret} {name}({});\n", params.join(", ")));
            let Some(f) = names.iter().position(|n| n == name) else {
                continue;
            };
            let args: Vec<String> = sig
                .params
                .iter()
                .zip(["a", "b"])
                .map(|(p, v)| match p.ty() {
                    Type::F64 => format!("f64b({v})"),
                    Type::F32 => format!("f32b((unsigned){v})"),
                    _ => format!("(long){v}"),
                })
                .collect();
            let call = format!("{name}({})", args.join(", "));
            let result = match ret {
                "double" => format!("b64({call})"),
                "float" => format!("b32({call})"),
                _ => format!("(unsigned long){call}"),
            };
            dispatch.push_str(&format!("    case {f}: return {result};\n"));
        }
        let driver = format!(
            "{decls}static const struct {{ int f; unsigned long a, b; }} rows[] = {{\n{rows}}};\n\
             static unsigned long call(int f, unsigned long a, unsigned long b) {{\n\
             switch (f) {{\n{dispatch}    }}\n    return 0;\n}}\n\
             int main(void) {{\n    for (unsigned i = 0; i < sizeof rows / sizeof rows[0]; i++)\n\
             printf(\"%lx\\n\", call(rows[i].f, rows[i].a, rows[i].b));\n    return 0;\n}}\n"
        );
        let calls: Vec<&str> = rows.lines().collect();
        let names: Vec<String> = funcs.iter().map(|(n, _)| n.clone()).collect();
        let progs = funcs.into_iter().map(|(_, p)| p);
        let prog = module(names.iter().map(String::as_str).zip(progs).collect());
        let got = run_ir("eval-grid", &prog, &driver);
        let got: Vec<&str> = got.lines().collect();
        assert_eq!(got.len(), want.len());
        for (k, (g, w)) in got.iter().zip(&want).enumerate() {
            let f = calls[k].trim_start_matches('{').split(',').next().unwrap();
            let name = &names[f.parse::<usize>().unwrap()];
            assert_eq!(*g, format!("{w:x}"), "{name} {}", calls[k]);
        }
    }

    #[test]
    fn small_block_copies_inline_and_preserve_neighbors() {
        use crate::ir::analysis::build::{Builder, r};

        const SIZES: &[usize] = &[
            1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 24, 31, 32, 33, 63, 64, 65,
        ];
        let mut funcs = Vec::new();
        for &size in SIZES {
            let mut f = Builder::new(&[AbiParam::ptr(), AbiParam::ptr()], None);
            f.load(0, SlotId(0))
                .load(1, SlotId(1))
                .inst(InstKind::Copy { dst: r(0), src: r(1), size })
                .ret(None);
            let prog = f.finish();
            for mode in [
                CodegenMode::virtual_cfg(),
                CodegenMode::regalloc(crate::backend::regalloc::ScanOpts::default_pools()),
            ] {
                let machine = select_program_cfg(&prog, &SysV64, &mode).expect("selects");
                let has_rep = machine.funcs[0]
                    .insts
                    .iter()
                    .any(|i| matches!(i, MInst::RepMovsb));
                assert_eq!(
                    has_rep,
                    size > SMALL_COPY_LIMIT,
                    "size {size} under {mode:?}"
                );
            }
            funcs.push((format!("copy_{size}"), prog));
        }

        let mut decls = String::from("#include <stdio.h>\n#include <stdlib.h>\n");
        let mut calls = String::new();
        for &size in SIZES {
            decls.push_str(&format!(
                "extern void copy_{size}(void *dst, const void *src);\n"
            ));
            calls.push_str(&format!("    check({size}, copy_{size});\n"));
        }
        let driver = format!(
            "{decls}
static void check(size_t n, void (*fn)(void *, const void *)) {{
    unsigned char src[128], dst[128];
    for (size_t off = 0; off < 4; off++) {{
        size_t s0 = 16 + off;
        size_t d0 = 16 + ((off * 3) & 3);
        for (size_t i = 0; i < sizeof src; i++) {{
            src[i] = (unsigned char)((i * 37 + n * 13 + off + 1) & 0xFF);
            dst[i] = (unsigned char)((0xA0 ^ i ^ n) & 0xFF);
        }}
        fn(dst + d0, src + s0);
        for (size_t i = 0; i < sizeof dst; i++) {{
            unsigned char want = (i >= d0 && i < d0 + n)
                ? src[s0 + (i - d0)]
                : (unsigned char)((0xA0 ^ i ^ n) & 0xFF);
            if (dst[i] != want) {{
                fprintf(stderr, \"copy_%zu off=%zu mismatch at %zu: got %u want %u\\n\",
                        n, off, i, dst[i], want);
                exit(1);
            }}
        }}
        /* exact self-overlap */
        fn(dst + d0, dst + d0);
        for (size_t i = 0; i < sizeof dst; i++) {{
            unsigned char want = (i >= d0 && i < d0 + n)
                ? src[s0 + (i - d0)]
                : (unsigned char)((0xA0 ^ i ^ n) & 0xFF);
            if (dst[i] != want) {{
                fprintf(stderr, \"copy_%zu self-overlap mismatch at %zu\\n\", n, i);
                exit(2);
            }}
        }}
    }}
}}
int main(void) {{
{calls}    puts(\"ok\");
    return 0;
}}
"
        );
        let names: Vec<String> = funcs.iter().map(|(n, _)| n.clone()).collect();
        let progs = funcs.into_iter().map(|(_, p)| p);
        let prog = module(names.iter().map(String::as_str).zip(progs).collect());
        assert_eq!(run_ir_cfg("copy-sizes-ra", &prog, &driver, false), "ok\n");
        assert_eq!(run_ir_cfg("copy-sizes-vcfg", &prog, &driver, true), "ok\n");
    }

    #[test]
    fn i32_ops_zero_and_sign_extend_correctly() {
        use crate::ir::analysis::build::{Builder, r};

        let i64p = AbiParam::i64();
        let make_i32_bin = |op: IBinOp, cast: CastKind| {
            let mut f = Builder::new(&[i64p, i64p], Some(i64p));
            f.load(0, SlotId(0))
                .load(1, SlotId(1))
                .inst(InstKind::IBin {
                    dst: RegId(2),
                    op,
                    lhs: r(0),
                    rhs: r(1),
                    ty: Type::I32,
                    flags: UbFlags::default(),
                })
                .inst(InstKind::Convert { dst: RegId(3), kind: cast, val: r(2) })
                .ret(Some(r(3)));
            f.finish()
        };
        let make_i32_neg = |cast: CastKind| {
            let mut f = Builder::new(&[i64p], Some(i64p));
            f.load(0, SlotId(0))
                .inst(InstKind::IBin {
                    dst: RegId(1),
                    op: IBinOp::Sub,
                    lhs: Value::Const(0),
                    rhs: r(0),
                    ty: Type::I32,
                    flags: UbFlags::default(),
                })
                .inst(InstKind::Convert { dst: RegId(2), kind: cast, val: r(1) })
                .ret(Some(r(2)));
            f.finish()
        };
        let make_i32_mask_hi = || {
            let mut f = Builder::new(&[i64p], Some(i64p));
            f.load(0, SlotId(0))
                .inst(InstKind::IBin {
                    dst: RegId(1),
                    op: IBinOp::And,
                    lhs: r(0),
                    rhs: Value::Const(0xFF00_0000),
                    ty: Type::I32,
                    flags: UbFlags::default(),
                })
                .inst(InstKind::Convert { dst: RegId(2), kind: CastKind::Zext32, val: r(1) })
                .ret(Some(r(2)));
            f.finish()
        };
        let make_i32_ashr_const = || {
            let mut f = Builder::new(&[i64p], Some(i64p));
            f.load(0, SlotId(0))
                .inst(InstKind::Convert { dst: RegId(1), kind: CastKind::Sext32, val: r(0) })
                .inst(InstKind::IBin {
                    dst: RegId(2),
                    op: IBinOp::AShr,
                    lhs: r(1),
                    rhs: Value::Const(3),
                    ty: Type::I32,
                    flags: UbFlags::default(),
                })
                .inst(InstKind::Convert { dst: RegId(3), kind: CastKind::Sext32, val: r(2) })
                .ret(Some(r(3)));
            f.finish()
        };

        // Verify 32-bit add + zext32 drops redundant `mov r32, r32` under regalloc,
        // while 32-bit add + sext32 keeps `movsxd`.
        let uadd = make_i32_bin(IBinOp::Add, CastKind::Zext32);
        let sadd = make_i32_bin(IBinOp::Add, CastKind::Sext32);
        let ra_mode = CodegenMode::regalloc(crate::backend::regalloc::ScanOpts::default_pools());
        let uadd_m = select_program_cfg(&uadd, &SysV64, &ra_mode).expect("selects");
        assert!(
            uadd_m.funcs[0]
                .insts
                .iter()
                .any(|i| matches!(i, MInst::Alu32 { op: AluOp::Add, .. }))
        );
        assert!(
            !uadd_m.funcs[0].insts.iter().any(|i| matches!(
                i,
                MInst::Extend { dst, src, width: NarrowWidth::B4, ext: Extend::Zero } if dst == src
            )),
            "redundant self-zext32 should be elided: {:?}",
            uadd_m.funcs[0].insts
        );
        let sadd_m = select_program_cfg(&sadd, &SysV64, &ra_mode).expect("selects");
        assert!(sadd_m.funcs[0].insts.iter().any(|i| matches!(
            i,
            MInst::Extend { width: NarrowWidth::B4, ext: Extend::Sign, .. }
        )));

        let prog = module(vec![
            ("uadd", uadd),
            ("sadd", sadd),
            ("usub", make_i32_bin(IBinOp::Sub, CastKind::Zext32)),
            ("ssub", make_i32_bin(IBinOp::Sub, CastKind::Sext32)),
            ("umul", make_i32_bin(IBinOp::Mul, CastKind::Zext32)),
            ("smul", make_i32_bin(IBinOp::Mul, CastKind::Sext32)),
            ("uand", make_i32_bin(IBinOp::And, CastKind::Zext32)),
            ("sand", make_i32_bin(IBinOp::And, CastKind::Sext32)),
            ("uor", make_i32_bin(IBinOp::Or, CastKind::Zext32)),
            ("sor", make_i32_bin(IBinOp::Or, CastKind::Sext32)),
            ("uxor", make_i32_bin(IBinOp::Xor, CastKind::Zext32)),
            ("sxor", make_i32_bin(IBinOp::Xor, CastKind::Sext32)),
            ("ushl", make_i32_bin(IBinOp::Shl, CastKind::Zext32)),
            ("sshl", make_i32_bin(IBinOp::Shl, CastKind::Sext32)),
            ("ulshr", make_i32_bin(IBinOp::LShr, CastKind::Zext32)),
            ("sashr", make_i32_bin(IBinOp::AShr, CastKind::Sext32)),
            ("udiv", make_i32_bin(IBinOp::UDiv, CastKind::Zext32)),
            ("urem", make_i32_bin(IBinOp::URem, CastKind::Zext32)),
            ("sdiv", make_i32_bin(IBinOp::SDiv, CastKind::Sext32)),
            ("srem", make_i32_bin(IBinOp::SRem, CastKind::Sext32)),
            ("uneg", make_i32_neg(CastKind::Zext32)),
            ("sneg", make_i32_neg(CastKind::Sext32)),
            ("mask_hi", make_i32_mask_hi()),
            ("ashr3", make_i32_ashr_const()),
        ]);

        let driver = r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

extern uint64_t uadd(uint64_t, uint64_t), usub(uint64_t, uint64_t), umul(uint64_t, uint64_t);
extern uint64_t uand(uint64_t, uint64_t), uor(uint64_t, uint64_t), uxor(uint64_t, uint64_t);
extern uint64_t ushl(uint64_t, uint64_t), ulshr(uint64_t, uint64_t);
extern uint64_t udiv(uint64_t, uint64_t), urem(uint64_t, uint64_t), uneg(uint64_t);
extern int64_t sadd(int64_t, int64_t), ssub(int64_t, int64_t), smul(int64_t, int64_t);
extern int64_t sand(int64_t, int64_t), sor(int64_t, int64_t), sxor(int64_t, int64_t);
extern int64_t sshl(int64_t, int64_t), sashr(int64_t, int64_t);
extern int64_t sdiv(int64_t, int64_t), srem(int64_t, int64_t), sneg(int64_t);
extern uint64_t mask_hi(uint64_t);
extern int64_t ashr3(int64_t);

#define CHECK_U(got, want) do { \
    uint64_t g = (got), w = (want); \
    if (g != w) { fprintf(stderr, "%s line %d: got 0x%lx want 0x%lx\n", #got, __LINE__, g, w); exit(1); } \
} while (0)
#define CHECK_S(got, want) do { \
    int64_t g = (got), w = (want); \
    if (g != w) { fprintf(stderr, "%s line %d: got %ld want %ld\n", #got, __LINE__, g, w); exit(1); } \
} while (0)

int main(void) {
    /* Values with bit 31 set, negative values, and dirty upper 32 bits. */
    const uint64_t vals[] = {
        0ULL, 1ULL, 0x7FFFFFFFULL, 0x80000000ULL, 0xFFFFFFFFULL,
        0xFFFFFFFF80000001ULL, 0xDEADBEEF87654321ULL, 0x123456789ABCDEF0ULL,
    };
    for (size_t i = 0; i < sizeof vals / sizeof vals[0]; i++) {
        uint32_t au = (uint32_t)vals[i];
        int32_t as = (int32_t)au;
        CHECK_U(uneg(vals[i]), (uint64_t)(uint32_t)(-au));
        CHECK_S(sneg((int64_t)vals[i]), (int64_t)(int32_t)(0u - au));
        CHECK_U(mask_hi(vals[i]), (uint64_t)(au & 0xFF000000u));
        CHECK_S(ashr3((int64_t)vals[i]), (int64_t)(as >> 3));
        for (size_t j = 0; j < sizeof vals / sizeof vals[0]; j++) {
            uint32_t bu = (uint32_t)vals[j];
            int32_t bs = (int32_t)bu;
            CHECK_U(uadd(vals[i], vals[j]), (uint64_t)(uint32_t)(au + bu));
            CHECK_S(sadd((int64_t)vals[i], (int64_t)vals[j]), (int64_t)(int32_t)(au + bu));
            CHECK_U(usub(vals[i], vals[j]), (uint64_t)(uint32_t)(au - bu));
            CHECK_S(ssub((int64_t)vals[i], (int64_t)vals[j]), (int64_t)(int32_t)(au - bu));
            CHECK_U(umul(vals[i], vals[j]), (uint64_t)(uint32_t)(au * bu));
            CHECK_S(smul((int64_t)vals[i], (int64_t)vals[j]), (int64_t)(int32_t)(au * bu));
            CHECK_U(uand(vals[i], vals[j]), (uint64_t)(au & bu));
            CHECK_S(sand((int64_t)vals[i], (int64_t)vals[j]), (int64_t)(as & bs));
            CHECK_U(uor(vals[i], vals[j]), (uint64_t)(au | bu));
            CHECK_S(sor((int64_t)vals[i], (int64_t)vals[j]), (int64_t)(as | bs));
            CHECK_U(uxor(vals[i], vals[j]), (uint64_t)(au ^ bu));
            CHECK_S(sxor((int64_t)vals[i], (int64_t)vals[j]), (int64_t)(as ^ bs));
            if (bu != 0) {
                CHECK_U(udiv(vals[i], vals[j]), (uint64_t)(au / bu));
                CHECK_U(urem(vals[i], vals[j]), (uint64_t)(au % bu));
                if (!(as == INT32_MIN && bs == -1)) {
                    CHECK_S(sdiv((int64_t)vals[i], (int64_t)vals[j]), (int64_t)(as / bs));
                    CHECK_S(srem((int64_t)vals[i], (int64_t)vals[j]), (int64_t)(as % bs));
                }
            }
        }
        for (uint64_t sh = 0; sh < 32; sh++) {
            CHECK_U(ushl(vals[i], sh), (uint64_t)(uint32_t)(au << sh));
            CHECK_S(sshl((int64_t)vals[i], (int64_t)sh), (int64_t)(int32_t)(au << sh));
            CHECK_U(ulshr(vals[i], sh), (uint64_t)(au >> sh));
            CHECK_S(sashr((int64_t)vals[i], (int64_t)sh), (int64_t)(as >> sh));
        }
    }
    puts("ok");
    return 0;
}
"#;
        assert_eq!(run_ir_cfg("i32-ops-ra", &prog, driver, false), "ok\n");
        assert_eq!(run_ir_cfg("i32-ops-vcfg", &prog, driver, true), "ok\n");
    }

    #[test]
    fn lea_three_address_add_and_scales() {
        use crate::ir::analysis::build::{Builder, r};

        let i64p = AbiParam::i64();
        let ibin_ty = |dst, op, lhs, rhs, ty| InstKind::IBin {
            dst: RegId(dst),
            op,
            lhs,
            rhs,
            ty,
            flags: UbFlags::default(),
        };

        // Keep `a` and `b` live past the add/sub so `dst` lands in a different
        // register and uses three-address `lea`.
        let mut add_rr = Builder::new(&[i64p, i64p], Some(i64p));
        add_rr
            .load(0, SlotId(0))
            .load(1, SlotId(1))
            .inst(ibin_ty(2, IBinOp::Add, r(0), r(1), Type::I64))
            .inst(ibin_ty(3, IBinOp::Add, r(0), Value::Const(17), Type::I64))
            .inst(ibin_ty(4, IBinOp::Sub, r(1), Value::Const(9), Type::I64))
            .inst(ibin_ty(5, IBinOp::Xor, r(2), r(3), Type::I64))
            .inst(ibin_ty(6, IBinOp::Xor, r(5), r(4), Type::I64))
            .inst(ibin_ty(7, IBinOp::Xor, r(6), r(0), Type::I64))
            .inst(ibin_ty(8, IBinOp::Xor, r(7), r(1), Type::I64))
            .ret(Some(r(8)));
        let add_rr = add_rr.finish();

        // Multi-use `a + b*4` folds into `lea` too.
        let mut add_scaled = Builder::new(&[i64p, i64p], Some(i64p));
        add_scaled
            .load(0, SlotId(0))
            .load(1, SlotId(1))
            .inst(ibin_ty(2, IBinOp::Mul, r(1), Value::Const(4), Type::I64))
            .inst(ibin_ty(3, IBinOp::Add, r(0), r(2), Type::I64))
            .inst(ibin_ty(4, IBinOp::Add, r(3), r(3), Type::I64))
            .ret(Some(r(4)));
        let add_scaled = add_scaled.finish();

        // Small constant multiplies use `lea` (2,3,5,9) and `shl` (4,8).
        let mut scales = Builder::new(&[i64p], Some(i64p));
        scales.load(0, SlotId(0));
        let mut acc = r(0);
        for (k, &c) in [2i64, 3, 4, 5, 8, 9].iter().enumerate() {
            let m = 10 + 2 * k as u32;
            let s = m + 1;
            scales
                .inst(ibin_ty(m, IBinOp::Mul, r(0), Value::Const(c), Type::I64))
                .inst(ibin_ty(s, IBinOp::Add, acc, r(m), Type::I64));
            acc = r(s);
        }
        scales.ret(Some(acc));
        let scales = scales.finish();

        // Same for 32-bit unsigned adds/scales (must zero-extend cleanly).
        let mut add32 = Builder::new(&[i64p, i64p], Some(i64p));
        add32
            .load(0, SlotId(0))
            .load(1, SlotId(1))
            .inst(ibin_ty(2, IBinOp::Add, r(0), r(1), Type::I32))
            .inst(InstKind::Convert { dst: RegId(3), kind: CastKind::Zext32, val: r(2) })
            .inst(ibin_ty(4, IBinOp::Add, r(0), Value::Const(5), Type::I32))
            .inst(InstKind::Convert { dst: RegId(5), kind: CastKind::Zext32, val: r(4) })
            .inst(ibin_ty(6, IBinOp::Mul, r(1), Value::Const(9), Type::I32))
            .inst(InstKind::Convert { dst: RegId(7), kind: CastKind::Zext32, val: r(6) })
            .inst(ibin_ty(8, IBinOp::Xor, r(3), r(5), Type::I64))
            .inst(ibin_ty(9, IBinOp::Xor, r(8), r(7), Type::I64))
            .inst(ibin_ty(10, IBinOp::Xor, r(9), r(0), Type::I64))
            .inst(ibin_ty(11, IBinOp::Xor, r(10), r(1), Type::I64))
            .ret(Some(r(11)));
        let add32 = add32.finish();

        let ra = CodegenMode::regalloc(crate::backend::regalloc::ScanOpts::default_pools());
        let add_rr_m = select_program_cfg(&add_rr, &SysV64, &ra).expect("selects");
        assert!(
            add_rr_m.funcs[0].insts.iter().any(|i| matches!(
                i,
                MInst::Lea { addr: Mem::Indexed { scale: Scale::One, disp: 0, .. }, .. }
            )),
            "expected three-address indexed lea: {:?}",
            add_rr_m.funcs[0].insts
        );
        assert!(
            add_rr_m.funcs[0]
                .insts
                .iter()
                .any(|i| matches!(i, MInst::Lea { addr: Mem::BaseDisp { disp: 17, .. }, .. }))
        );
        assert!(
            add_rr_m.funcs[0]
                .insts
                .iter()
                .any(|i| matches!(i, MInst::Lea { addr: Mem::BaseDisp { disp: -9, .. }, .. }))
        );
        let scales_m = select_program_cfg(&scales, &SysV64, &ra).expect("selects");
        assert!(
            !scales_m.funcs[0]
                .insts
                .iter()
                .any(|i| matches!(i, MInst::IMulImm { .. } | MInst::IMul { .. })),
            "small constant muls should avoid imul: {:?}",
            scales_m.funcs[0].insts
        );
        let add_scaled_m = select_program_cfg(&add_scaled, &SysV64, &ra).expect("selects");
        assert!(add_scaled_m.funcs[0].insts.iter().any(|i| matches!(
            i,
            MInst::Lea { addr: Mem::Indexed { scale: Scale::Four, disp: 0, .. }, .. }
        )));

        let prog = module(vec![
            ("add_rr", add_rr),
            ("add_scaled", add_scaled),
            ("scales", scales),
            ("add32", add32),
        ]);
        let driver = r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

extern uint64_t add_rr(uint64_t, uint64_t);
extern uint64_t add_scaled(uint64_t, uint64_t);
extern uint64_t scales(uint64_t);
extern uint64_t add32(uint64_t, uint64_t);

int main(void) {
    const uint64_t vals[] = {
        0ULL, 1ULL, 0x7FFFFFFFULL, 0x80000000ULL, 0xFFFFFFFFULL,
        0xFFFFFFFF80000001ULL, 0x123456789ABCDEF0ULL,
    };
    for (size_t i = 0; i < sizeof vals / sizeof vals[0]; i++) {
        uint64_t a = vals[i];
        if (scales(a) != a + a*2 + a*3 + a*4 + a*5 + a*8 + a*9) exit(1);
        for (size_t j = 0; j < sizeof vals / sizeof vals[0]; j++) {
            uint64_t b = vals[j];
            uint64_t w1 = (a + b) ^ (a + 17) ^ (b - 9) ^ a ^ b;
            if (add_rr(a, b) != w1) exit(2);
            if (add_scaled(a, b) != (a + b * 4) * 2) exit(3);
            uint64_t w32 = (uint64_t)(uint32_t)(a + b)
                         ^ (uint64_t)(uint32_t)(a + 5)
                         ^ (uint64_t)(uint32_t)(b * 9)
                         ^ a ^ b;
            if (add32(a, b) != w32) exit(4);
        }
    }
    puts("ok");
    return 0;
}
"#;
        assert_eq!(run_ir_cfg("lea-add-ra", &prog, driver, false), "ok\n");
        assert_eq!(run_ir_cfg("lea-add-vcfg", &prog, driver, true), "ok\n");
    }

    #[test]
    fn peephole_jumps_inverts_and_preserves_float_nan() {
        use crate::ir::analysis::build::{Builder, r};

        // Direct peephole cases: jump-over-jump, jump-to-next, and float jp+jcc untouched.
        let mut seq = vec![
            MInst::JmpCc { cc: Cc::L, target: LabelId(1) },
            MInst::Jmp(LabelId(2)),
            MInst::Label(LabelId(1)),
            MInst::Jmp(LabelId(3)),
            MInst::Label(LabelId(4)),
            MInst::Label(LabelId(3)),
            MInst::JmpCc { cc: Cc::P, target: LabelId(5) },
            MInst::JmpCc { cc: Cc::E, target: LabelId(6) },
            MInst::Jmp(LabelId(5)),
            MInst::Label(LabelId(6)),
        ];
        peephole_jumps(&mut seq);
        assert_eq!(
            seq,
            vec![
                MInst::JmpCc { cc: Cc::Ge, target: LabelId(2) },
                MInst::Label(LabelId(1)),
                MInst::Label(LabelId(4)),
                MInst::Label(LabelId(3)),
                MInst::JmpCc { cc: Cc::P, target: LabelId(5) },
                MInst::JmpCc { cc: Cc::E, target: LabelId(6) },
                MInst::Jmp(LabelId(5)),
                MInst::Label(LabelId(6)),
            ]
        );

        // End-to-end: an edge-stubbed CondBr produces `jcc stub; jmp else; stub:`
        // before peephole and must invert cleanly; float OEq/UNe/OLt/OGt must
        // stay exact with NaN.
        let i64p = AbiParam::i64();
        let f64p = AbiParam::wide(Type::F64).unwrap();
        let edge = |block, args| BlockCall { block, args };

        let mut int_br = Builder::new(&[i64p, i64p], Some(i64p));
        let (join, other) = (int_br.block(), int_br.block());
        int_br
            .load(0, SlotId(0))
            .load(1, SlotId(1))
            .inst(InstKind::ICmp {
                dst: RegId(2),
                pred: IPred::SLt,
                lhs: r(0),
                rhs: r(1),
                ty: Type::I64,
            })
            .term(Terminator::CondBr {
                cond: r(2),
                then_bb: edge(join, vec![Value::Const(10)]),
                else_bb: BlockCall::new(other),
            });
        int_br.at(other).jump(join, vec![Value::Const(20)]);
        int_br.at(join).param(3, Type::I64).ret(Some(r(3)));
        let int_br = int_br.finish();

        // Confirm no `jcc L; jmp M; L:` survives in int_br.
        let ra = CodegenMode::regalloc(crate::backend::regalloc::ScanOpts::default_pools());
        let int_m = select_program_cfg(&int_br, &SysV64, &ra).expect("selects");
        for win in int_m.funcs[0].insts.windows(3) {
            if let [
                MInst::JmpCc { target: l1, .. },
                MInst::Jmp(_),
                MInst::Label(l2),
            ] = win
            {
                assert_ne!(
                    l1, l2,
                    "jump-over-jump survived: {:?}",
                    int_m.funcs[0].insts
                );
            }
        }

        let make_fcmp_br = |pred: FPred| {
            let mut f = Builder::new(&[f64p, f64p], Some(i64p));
            let (join, other) = (f.block(), f.block());
            f.load(0, SlotId(0))
                .load(1, SlotId(1))
                .inst(InstKind::FCmp {
                    dst: RegId(2),
                    pred,
                    lhs: r(0),
                    rhs: r(1),
                    ty: Type::F64,
                    mode: crate::types::FpMode::Strict,
                })
                .term(Terminator::CondBr {
                    cond: r(2),
                    then_bb: edge(join, vec![Value::Const(1)]),
                    else_bb: BlockCall::new(other),
                });
            f.at(other).jump(join, vec![Value::Const(0)]);
            f.at(join).param(3, Type::I64).ret(Some(r(3)));
            f.finish()
        };

        let prog = module(vec![
            ("int_br", int_br),
            ("f_oeq", make_fcmp_br(FPred::OEq)),
            ("f_une", make_fcmp_br(FPred::UNe)),
            ("f_olt", make_fcmp_br(FPred::OLt)),
            ("f_ole", make_fcmp_br(FPred::OLe)),
            ("f_ogt", make_fcmp_br(FPred::OGt)),
            ("f_oge", make_fcmp_br(FPred::OGe)),
            ("f_one", make_fcmp_br(FPred::ONe)),
            ("f_uno", make_fcmp_br(FPred::Uno)),
        ]);
        let driver = r#"
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

extern int64_t int_br(int64_t, int64_t);
extern int64_t f_oeq(double, double), f_une(double, double);
extern int64_t f_olt(double, double), f_ole(double, double);
extern int64_t f_ogt(double, double), f_oge(double, double);
extern int64_t f_one(double, double), f_uno(double, double);

int main(void) {
    if (int_br(-5, 3) != 10 || int_br(3, 3) != 20 || int_br(5, 3) != 20) exit(1);
    double vals[] = { -1.0, -0.0, 0.0, 1.0, NAN };
    for (int i = 0; i < 5; i++) {
        for (int j = 0; j < 5; j++) {
            double a = vals[i], b = vals[j];
            if (f_oeq(a, b) != (a == b)) exit(2);
            if (f_une(a, b) != (a != b)) exit(3);
            if (f_olt(a, b) != (a < b)) exit(4);
            if (f_ole(a, b) != (a <= b)) exit(5);
            if (f_ogt(a, b) != (a > b)) exit(6);
            if (f_oge(a, b) != (a >= b)) exit(7);
            if (f_one(a, b) != ((a < b || a > b) ? 1 : 0)) exit(8);
            if (f_uno(a, b) != ((a != a || b != b) ? 1 : 0)) exit(9);
        }
    }
    puts("ok");
    return 0;
}
"#;
        assert_eq!(
            run_ir_cfg("peephole-jumps-ra", &prog, driver, false),
            "ok\n"
        );
        assert_eq!(
            run_ir_cfg("peephole-jumps-vcfg", &prog, driver, true),
            "ok\n"
        );
    }

    #[test]
    fn atomic_scalar_ops_work_across_widths_and_stress_modes() {
        use crate::ir::analysis::build::{Builder, r};
        let ptr_p = AbiParam::ptr();
        let i64_p = AbiParam::i64();

        let mk_suite = |ty: Type, signed: bool| {
            let sign = if signed {
                Signedness::Signed
            } else {
                Signedness::Unsigned
            };
            let ret_p = match ty {
                Type::I8 => AbiParam::narrow(crate::types::NarrowInt::I8, sign),
                Type::I16 => AbiParam::narrow(crate::types::NarrowInt::I16, sign),
                Type::I32 => AbiParam::narrow(crate::types::NarrowInt::I32, sign),
                _ => i64_p,
            };
            let mut f = Builder::new(&[ptr_p, i64_p, i64_p], Some(ret_p));
            f.load(0, SlotId(0)).load(1, SlotId(1)).load(2, SlotId(2));
            f.inst(InstKind::AtomicStore { addr: r(0), val: r(1), ty, order: AtomicOrder::SeqCst });
            f.inst(InstKind::AtomicFence { order: AtomicOrder::SeqCst, signal: false });
            f.inst(InstKind::AtomicFence { order: AtomicOrder::AcqRel, signal: true });
            f.inst(InstKind::AtomicLoad {
                dst: RegId(3),
                addr: r(0),
                ty,
                signed,
                order: AtomicOrder::Acquire,
            });
            for (dst, op, c) in [
                (Some(RegId(4)), AtomicRmwOp::Add, 5),
                (Some(RegId(5)), AtomicRmwOp::Sub, 2),
                (Some(RegId(6)), AtomicRmwOp::Or, 0x40),
                (Some(RegId(7)), AtomicRmwOp::Xor, 0x10),
                (Some(RegId(8)), AtomicRmwOp::And, 0x7F),
                (None, AtomicRmwOp::Add, 1),
            ] {
                f.inst(InstKind::AtomicRmw {
                    dst,
                    op,
                    addr: r(0),
                    val: Value::Const(c),
                    ty,
                    signed,
                    order: AtomicOrder::SeqCst,
                });
            }
            for (dst, exp) in [(RegId(9), Value::Const(0)), (RegId(10), r(9))] {
                f.inst(InstKind::AtomicCmpXchg {
                    dst,
                    addr: r(0),
                    expected: exp,
                    desired: r(2),
                    ty,
                    signed,
                    success: AtomicOrder::SeqCst,
                    failure: AtomicOrder::Acquire,
                });
            }
            f.inst(InstKind::AtomicXchg {
                dst: RegId(11),
                addr: r(0),
                val: Value::Const(3),
                ty,
                signed,
                order: AtomicOrder::SeqCst,
            });
            // Mix observed intermediates into return value to check canonicalization
            f.add(12, r(3), r(4))
                .add(13, r(5), r(6))
                .add(14, r(7), r(8))
                .add(15, r(9), r(10))
                .add(16, r(12), r(13))
                .add(17, r(14), r(15))
                .add(18, r(16), r(17))
                .add(19, r(18), r(11));
            f.ret(Some(r(19)));
            f.finish()
        };

        let prog = module(vec![
            ("at_i8s", mk_suite(Type::I8, true)),
            ("at_i8u", mk_suite(Type::I8, false)),
            ("at_i16s", mk_suite(Type::I16, true)),
            ("at_i32s", mk_suite(Type::I32, true)),
            ("at_i32u", mk_suite(Type::I32, false)),
            ("at_i64", mk_suite(Type::I64, true)),
        ]);
        let driver = r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

extern int8_t at_i8s(int8_t *, int64_t, int64_t);
extern uint8_t at_i8u(uint8_t *, int64_t, int64_t);
extern int16_t at_i16s(int16_t *, int64_t, int64_t);
extern int32_t at_i32s(int32_t *, int64_t, int64_t);
extern uint32_t at_i32u(uint32_t *, int64_t, int64_t);
extern int64_t at_i64(int64_t *, int64_t, int64_t);

int main(void) {
    int8_t b = 0;
    uint8_t ub = 0;
    int16_t s = 0;
    int32_t i = 0;
    uint32_t ui = 0;
    int64_t l = 0;
    /* init=-10, des=-20:
       v3=-10, v4=-10 (mem=-5), v5=-5 (mem=-7), v6=-7 (mem=-7|0x40=-7),
       v7=-7 (mem=-7^0x10=-23), v8=-23 (mem=-23&0x7F=105),
       void +1 -> mem=106, v9=106 (fail), v10=106 (ok -> mem=-20),
       v11=-20 (xchg -> mem=3). Sum = -10-10-5-7-7-23+106+106-20 = 130. */
    if (at_i8s(&b, -10, -20) != (int8_t)130 || b != 3) exit(1);
    /* Unsigned 8-bit: init=0xF6 (246), des=0xEC (236) -> low byte identical */
    if (at_i8u(&ub, 0xF6, 0xEC) != (uint8_t)130 || ub != 3) exit(2);
    if (at_i16s(&s, -10, -20) != 130 || s != 3) exit(3);
    if (at_i32s(&i, -10, -20) != 130 || i != 3) exit(4);
    if (at_i32u(&ui, 0x80000010u, 0x90000000u) != (uint32_t)(
            0x80000010u + 0x80000010u + 0x80000015u + 0x80000013u
            + 0x80000053u + 0x80000043u + 0x44u + 0x44u + 0x90000000u)
        || ui != 3) exit(5);
    if (at_i64(&l, -10, -20) != 130 || l != 3) exit(6);
    puts("ok");
    return 0;
}
"#;
        for (tag, mode) in [
            (
                "atomic-ra",
                CodegenMode::regalloc(crate::backend::regalloc::ScanOpts::default_pools()),
            ),
            (
                "atomic-spill",
                CodegenMode::regalloc(crate::backend::regalloc::ScanOpts::spill_all()),
            ),
            (
                "atomic-restricted",
                CodegenMode::regalloc(crate::backend::regalloc::ScanOpts::restricted()),
            ),
            ("atomic-vcfg", CodegenMode::virtual_cfg()),
        ] {
            crate::ir::verify(&prog).expect("valid IR");
            let machine = select_program_cfg(&prog, &SysV64, &mode).expect("selects");
            let elf = crate::backend::emit_object(&crate::backend::encode(machine)).unwrap();
            let dir = std::env::temp_dir().join(format!("chellsey-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("ir.o"), elf).unwrap();
            std::fs::write(dir.join("driver.c"), driver).unwrap();
            let cc = std::process::Command::new("cc")
                .current_dir(&dir)
                .args([
                    "-fuse-ld=mold",
                    "-z",
                    "noexecstack",
                    "ir.o",
                    "driver.c",
                    "-o",
                    "prog",
                ])
                .output()
                .expect("cc runs");
            assert!(
                cc.status.success(),
                "{}",
                String::from_utf8_lossy(&cc.stderr)
            );
            let run = std::process::Command::new("sh")
                .current_dir(&dir)
                .args(["-c", "ulimit -v 4194304; timeout 60 ./prog"])
                .output()
                .expect("prog runs");
            std::fs::remove_dir_all(&dir).ok();
            assert!(run.status.success(), "{tag}: {:?}", run.status);
            assert_eq!(String::from_utf8(run.stdout).unwrap(), "ok\n");
        }
    }
}
