//! Calling-convention classification and ABI transport plans (D-10).
//!
//! One classifier owns register assignment, return placement, stack alignment,
//! caller/callee-saved sets, and boundary normalization; callee prologues,
//! caller argument marshalling, and return lowering all consume its validated
//! `TransportPlan`.

use std::fmt;

use super::machine::{Reg, RegSet, Xmm};
use crate::types::Type;
pub use crate::types::{AbiParam, NarrowInt, Signature, Signedness};

/// Sign- or zero-extension mode for narrow scalar loads and register extensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extend {
    Zero,
    Sign,
}

impl From<Signedness> for Extend {
    fn from(sign: Signedness) -> Self {
        match sign {
            Signedness::Signed => Self::Sign,
            Signedness::Unsigned => Self::Zero,
        }
    }
}

/// Scalar widths narrower than a 64-bit register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NarrowWidth {
    B1,
    B2,
    B4,
}

impl From<NarrowInt> for NarrowWidth {
    fn from(width: NarrowInt) -> Self {
        match width {
            NarrowInt::I8 => Self::B1,
            NarrowInt::I16 => Self::B2,
            NarrowInt::I32 => Self::B4,
        }
    }
}

impl From<NarrowWidth> for ScalarWidth {
    fn from(width: NarrowWidth) -> Self {
        match width {
            NarrowWidth::B1 => Self::B1,
            NarrowWidth::B2 => Self::B2,
            NarrowWidth::B4 => Self::B4,
        }
    }
}

/// IEEE binary32/binary64 — the scalar float precisions SSE operates on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatWidth {
    F32,
    F64,
    // a whole 16-byte register: a `_Float128` scalar / lone-`_Float128`
    // aggregate, or a 16-byte GNU vector — travelled whole in one XMM
    F128,
    F16,
}

impl FloatWidth {
    pub fn from_type(ty: Type) -> Option<Self> {
        match ty {
            Type::F32 => Some(Self::F32),
            Type::F64 => Some(Self::F64),
            Type::F128 => Some(Self::F128),
            Type::F16 => Some(Self::F16),
            _ => None,
        }
    }

    // The same bits viewed as an integer scalar (a stack slot or spill moves
    // a float through a GPR untouched). `F128` has no GPR width: it travels
    // whole in XMM registers or 16-byte stack slots, never through here.
    pub fn scalar_width(self) -> ScalarWidth {
        match self {
            Self::F16 => ScalarWidth::B2,
            Self::F32 => ScalarWidth::B4,
            Self::F64 | Self::F128 => ScalarWidth::B8,
        }
    }

    /// The bit pattern of `x` at this precision (`x` is exact at `F32`).
    pub fn bits(self, x: f64) -> i64 {
        match self {
            Self::F16 => i64::from(crate::types::F16::from_f64(x).0),
            Self::F32 => i64::from(crate::types::f32_bits(x)),
            Self::F64 => x.to_bits() as i64,
            Self::F128 => 0,
        }
    }
}

/// Legal integer/pointer scalar widths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarWidth {
    B1,
    B2,
    B4,
    B8,
}

impl ScalarWidth {
    /// Map an integer or pointer machine `Type` to its scalar width; rejects
    /// `void`, floating-point, and aggregate types so width tables stay single-sourced.
    pub fn from_int_ptr_type(ty: Type) -> Option<Self> {
        match ty {
            Type::I8 => Some(Self::B1),
            Type::I16 => Some(Self::B2),
            Type::I32 => Some(Self::B4),
            Type::I64 | Type::Ptr => Some(Self::B8),
            Type::Void
            | Type::I128
            | Type::F32
            | Type::F64
            | Type::F80
            | Type::F128
            | Type::F16
            | Type::Agg { .. } => None,
        }
    }

    pub const fn bytes(self) -> usize {
        match self {
            Self::B1 => 1,
            Self::B2 => 2,
            Self::B4 => 4,
            Self::B8 => 8,
        }
    }
}

/// Width and optional caller-side extension of a scalar crossing an ABI
/// boundary. Full-width (64-bit) values cannot carry an extension, and narrow
/// values can only extend at their own width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarPass {
    Narrow { width: NarrowWidth, caller_ext: Option<Extend> },
    Wide,
}

impl ScalarPass {
    pub const fn width(self) -> ScalarWidth {
        match self {
            Self::Narrow { width: NarrowWidth::B1, .. } => ScalarWidth::B1,
            Self::Narrow { width: NarrowWidth::B2, .. } => ScalarWidth::B2,
            Self::Narrow { width: NarrowWidth::B4, .. } => ScalarWidth::B4,
            Self::Wide => ScalarWidth::B8,
        }
    }

    // A stack-passed float: its raw bits at their own width, never extended.
    pub const fn float_bits(width: FloatWidth) -> Self {
        match width {
            FloatWidth::F16 => Self::Narrow { width: NarrowWidth::B2, caller_ext: None },
            FloatWidth::F32 => Self::Narrow { width: NarrowWidth::B4, caller_ext: None },
            FloatWidth::F64 | FloatWidth::F128 => Self::Wide,
        }
    }

    pub const fn caller_extend(self) -> Option<(NarrowWidth, Extend)> {
        match self {
            Self::Narrow { width, caller_ext: Some(ext) } => Some((width, ext)),
            _ => None,
        }
    }
}

/// Byte offset and slot width of a stack-passed argument relative to the base
/// of the stack argument area (psABI §3.2.3), guaranteed not to exceed `i32::MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackSlot {
    offset: u32,
    slot_width: ScalarWidth,
}

impl StackSlot {
    pub fn try_new(offset: u32, slot_width: ScalarWidth) -> Option<Self> {
        let end = offset.checked_add(slot_width.bytes() as u32)?;
        i32::try_from(end).ok()?;
        Some(Self { offset, slot_width })
    }

    pub const fn offset(self) -> u32 {
        self.offset
    }

    pub const fn slot_width(self) -> ScalarWidth {
        self.slot_width
    }

    pub const fn end(self) -> u32 {
        self.offset + self.slot_width.bytes() as u32
    }
}

/// Where one argument travels across a call boundary. `pass` describes the
/// scalar width stored by the callee and any caller-side extension emitted
/// before passing.
/// A float travels in an SSE register (`Xmm`) or, past the last one, in a
/// stack slot as raw bits (`pass` is then its unextended 4- or 8-byte width).
/// A `long double` (class X87/X87UP) always travels in memory: a 16-byte,
/// 16-aligned slot at `offset` in the stack argument area (`X87`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgLoc<R> {
    Reg { reg: R, pass: ScalarPass },
    RegPair { lo: R, hi: R },
    Xmm { reg: Xmm, width: FloatWidth },
    Stack { slot: StackSlot, pass: ScalarPass },
    Stack128 { offset: u32 },
    X87 { offset: u32 },
    // a `_Float128` that overflowed the XMM registers: a 16-byte,
    // 16-aligned stack slot (psABI §3.2.3, SSE class spilled)
    Float128Stack { offset: u32 },
    // an aggregate of `size` bytes in registers: its first eightbyte in
    // `lo`, its second (if any) in `hi`
    AggReg { lo: Eightbyte<R>, hi: Option<Eightbyte<R>>, size: u32 },
    // an aggregate copied whole into the stack argument area: MEMORY class,
    // or too few registers left for its eightbytes (psABI §3.2.3)
    AggStack { offset: u32, size: u32 },
    // a 16-byte GNU vector in one SSE register
    AggVec { reg: Xmm, size: u32 },
    // a zero-size aggregate (GNU empty struct/union): no register, no
    // stack slot, as gcc passes it
    AggEmpty,
    // an aggregate that is exactly one `_Float128`: the whole value
    // travels in one XMM register
    Float128Agg { reg: Xmm },
}

/// The register one eightbyte of a register-passed aggregate travels in:
/// a general register for an INTEGER eightbyte, an SSE one for SSE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eightbyte<R> {
    Int(R),
    Sse(Xmm),
}

/// Where a function's return value travels. `pass` describes the scalar width
/// and any caller-side extension emitted after `call` to restore canonical
/// 64-bit form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetLoc<R> {
    Void,
    Reg { reg: R, pass: ScalarPass },
    RegPair { lo: R, hi: R },
    Xmm { reg: Xmm, width: FloatWidth },
    // a `long double` returns in `st(0)` (psABI §3.2.3, class X87)
    X87,
    // an aggregate in registers, eightbyte by eightbyte
    AggReg { lo: Eightbyte<R>, hi: Option<Eightbyte<R>>, size: u32 },
    // a MEMORY-class aggregate written to caller storage whose address the
    // caller passes in `ptr` and the callee returns in `ret`
    AggMemory { ptr: R, ret: R, size: u32 },
    // an aggregate that is exactly one `long double` (eightbytes X87,
    // X87UP): its ten value bytes return in `st(0)`
    AggX87 { size: u32 },
    // a zero-size aggregate (no registers, no hidden pointer)
    AggEmpty,
    // a 16-byte GNU vector returned in one SSE register
    AggVec { reg: Xmm, size: u32 },
    // a `long double _Complex` (class COMPLEX_X87): the real part returns
    // in `st(0)`, the imaginary part in `st(1)`
    ComplexX87,
    // an aggregate that is exactly one `_Float128`: returned whole in
    // one XMM register
    Float128Agg { reg: Xmm },
}

/// The class of one eightbyte of an aggregate (psABI §3.2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EightbyteClass {
    Integer,
    Sse,
}

/// The class of an aggregate argument or return (psABI §3.2.3): passed in
/// memory, or eightbyte by eightbyte in registers; `X87` is a lone
/// `long double` (X87, X87UP): memory as an argument, `st(0)` as a return.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggClass {
    Memory,
    Regs(EightbyteClass, Option<EightbyteClass>),
    X87,
    // Exactly one `_Float128` field: one whole XMM register (SSE+SSEUP).
    Float128,
    Empty,
    VectorXmm,
}

/// Structural violation rejected when constructing a `TransportPlan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    DuplicateArgReg,
    OverlappingStackSlots,
    SlotNarrowerThanValue,
    StackAreaTooSmall,
    StackAreaTooLarge,
    MisalignedX87Slot,
}

/// Validated ABI transport plan for one signature.
///
/// Construction enforces that every register destination is distinct, every
/// stack slot is non-overlapping and wide enough for its scalar, and every
/// stack slot lies within `stack_arg_bytes <= i32::MAX`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportPlan<R> {
    args: Vec<ArgLoc<R>>,
    ret: RetLoc<R>,
    stack_arg_bytes: u32,
    stack_arg_align: u32,
}

impl<R: Copy + Eq> TransportPlan<R> {
    pub fn try_new(
        args: Vec<ArgLoc<R>>,
        ret: RetLoc<R>,
        stack_arg_bytes: u32,
    ) -> Result<Self, PlanError> {
        if i32::try_from(stack_arg_bytes).is_err() {
            return Err(PlanError::StackAreaTooLarge);
        }
        // the hidden return-storage pointer occupies its register too
        let mut used_regs: Vec<Eightbyte<R>> = match ret {
            RetLoc::AggMemory { ptr, .. } => vec![Eightbyte::Int(ptr)],
            _ => Vec::new(),
        };
        let mut used_slots: Vec<(u32, u32)> = Vec::new();
        for &loc in &args {
            let (regs, range) = match loc {
                ArgLoc::Reg { reg, .. } => ([Some(Eightbyte::Int(reg)), None], None),
                ArgLoc::RegPair { lo, hi } => {
                    ([Some(Eightbyte::Int(lo)), Some(Eightbyte::Int(hi))], None)
                }
                ArgLoc::Xmm { reg, .. } => ([Some(Eightbyte::Sse(reg)), None], None),
                ArgLoc::AggReg { lo, hi, .. } => ([Some(lo), hi], None),
                ArgLoc::Float128Agg { reg } => ([Some(Eightbyte::Sse(reg)), None], None),
                ArgLoc::Stack { slot, pass } => {
                    if pass.width().bytes() > slot.slot_width().bytes() {
                        return Err(PlanError::SlotNarrowerThanValue);
                    }
                    ([None, None], Some((slot.offset(), slot.end())))
                }
                // (a `_BitInt(65..=128)` slot is only 8-aligned)
                ArgLoc::Stack128 { offset } => {
                    if offset % 8 != 0 {
                        return Err(PlanError::MisalignedX87Slot);
                    }
                    let end = offset.checked_add(16).ok_or(PlanError::StackAreaTooLarge)?;
                    ([None, None], Some((offset, end)))
                }
                ArgLoc::X87 { offset } | ArgLoc::Float128Stack { offset } => {
                    if offset % 16 != 0 {
                        return Err(PlanError::MisalignedX87Slot);
                    }
                    let end = offset.checked_add(16).ok_or(PlanError::StackAreaTooLarge)?;
                    ([None, None], Some((offset, end)))
                }
                ArgLoc::AggStack { offset, size } => {
                    let end = offset
                        .checked_add(size.next_multiple_of(8))
                        .ok_or(PlanError::StackAreaTooLarge)?;
                    ([None, None], Some((offset, end)))
                }
                ArgLoc::AggEmpty => ([None, None], None),
                ArgLoc::AggVec { reg, .. } => ([Some(Eightbyte::Sse(reg)), None], None),
            };
            for reg in regs.into_iter().flatten() {
                if used_regs.contains(&reg) {
                    return Err(PlanError::DuplicateArgReg);
                }
                used_regs.push(reg);
            }
            if let Some((start, end)) = range {
                if end > stack_arg_bytes {
                    return Err(PlanError::StackAreaTooSmall);
                }
                if used_slots.iter().any(|&(s, e)| start < e && s < end) {
                    return Err(PlanError::OverlappingStackSlots);
                }
                used_slots.push((start, end));
            }
        }
        Ok(Self { args, ret, stack_arg_bytes, stack_arg_align: 1 })
    }

    pub fn with_stack_align(mut self, align: u32) -> Self {
        debug_assert!(align.is_power_of_two());
        self.stack_arg_align = align;
        self
    }

    pub fn args(&self) -> &[ArgLoc<R>] {
        &self.args
    }

    pub fn ret(&self) -> RetLoc<R> {
        self.ret
    }

    pub fn stack_arg_bytes(&self) -> u32 {
        self.stack_arg_bytes
    }

    pub fn stack_arg_align(&self) -> u32 {
        self.stack_arg_align
    }

    /// How many general and vector argument registers the plan occupies —
    /// the hidden return-storage pointer and aggregate eightbytes included
    /// (where a variadic callee's `va_start` begins, psABI §3.5.7).
    pub fn regs_used(&self) -> (usize, usize) {
        let hidden = usize::from(matches!(self.ret, RetLoc::AggMemory { .. }));
        let parts = self.args.iter().flat_map(|loc| match *loc {
            ArgLoc::Reg { .. } => [Some(true), None],
            ArgLoc::RegPair { .. } => [Some(true), Some(true)],
            ArgLoc::Xmm { .. } | ArgLoc::Float128Agg { .. } => [Some(false), None],
            ArgLoc::AggReg { lo, hi, .. } => {
                let int = |e: Eightbyte<R>| matches!(e, Eightbyte::Int(_));
                [Some(int(lo)), hi.map(int)]
            }
            ArgLoc::Stack { .. }
            | ArgLoc::Stack128 { .. }
            | ArgLoc::X87 { .. }
            | ArgLoc::Float128Stack { .. }
            | ArgLoc::AggStack { .. }
            | ArgLoc::AggEmpty => [None, None],
            ArgLoc::AggVec { .. } => [Some(false), None],
        });
        let ints = parts.clone().flatten().filter(|&int| int).count();
        let sses = parts.flatten().filter(|&int| !int).count();
        (ints + hidden, sses)
    }

    /// Register-passed arguments paired with their parameter index.
    pub fn reg_args(&self) -> impl Iterator<Item = (usize, R, ScalarPass)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::Reg { reg, pass } => Some((i, reg, pass)),
                _ => None,
            })
    }

    pub fn reg_pair_args(&self) -> impl Iterator<Item = (usize, R, R)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::RegPair { lo, hi } => Some((i, lo, hi)),
                _ => None,
            })
    }

    pub fn stack128_args(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::Stack128 { offset } => Some((i, offset)),
                _ => None,
            })
    }

    /// Memory-passed `long double` arguments paired with their parameter
    /// index and 16-aligned stack-area offset.
    pub fn x87_args(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::X87 { offset } => Some((i, offset)),
                _ => None,
            })
    }

    /// Register-passed lone-`_Float128` aggregate arguments paired
    /// with their parameter index and XMM register.
    pub fn float128_agg_args(&self) -> impl Iterator<Item = (usize, Xmm)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::Float128Agg { reg } => Some((i, reg)),
                _ => None,
            })
    }

    /// Stack-passed `_Float128` arguments paired with their parameter
    /// index and 16-aligned stack-area offset.
    pub fn float128_stack_args(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::Float128Stack { offset } => Some((i, offset)),
                _ => None,
            })
    }

    /// SSE-register-passed arguments paired with their parameter index.
    pub fn xmm_args(&self) -> impl Iterator<Item = (usize, Xmm, FloatWidth)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::Xmm { reg, width } => Some((i, reg, width)),
                _ => None,
            })
    }

    /// Stack-passed arguments paired with their parameter index.
    pub fn stack_args(&self) -> impl Iterator<Item = (usize, StackSlot, ScalarPass)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::Stack { slot, pass } => Some((i, slot, pass)),
                _ => None,
            })
    }
}

/// Backend ABI classification error (e.g. unimplemented FP or aggregate types).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AbiError {
    UnsupportedParamType(Type),
    UnsupportedReturnType(Type),
    StackArgsTooLarge,
}

impl fmt::Display for AbiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedParamType(ty) => {
                write!(f, "`{ty}` parameters are not yet supported (TBD)")
            }
            Self::UnsupportedReturnType(ty) => {
                write!(f, "`{ty}` return values are not yet supported (TBD)")
            }
            Self::StackArgsTooLarge => {
                write!(f, "stack argument area too large (over 2 GiB)")
            }
        }
    }
}

/// Calling-convention classifier parameterized over target registers so a
/// second convention (e.g. Win64) or target implements the same boundary
/// without editing instruction selection.
pub trait CallConv {
    type Reg: Copy + Eq;

    fn classify(&self, sig: &Signature) -> Result<TransportPlan<Self::Reg>, AbiError>;
}

/// System V AMD64 ABI (psABI §3.2.2–§3.2.3).
#[derive(Debug, Clone, Copy, Default)]
pub struct SysV64;

impl SysV64 {
    // System V AMD64 psABI §3.2.3 Figure 3.4: integer argument registers.
    pub const INT_ARG_REGS: [Reg; 6] = [Reg::Rdi, Reg::Rsi, Reg::Rdx, Reg::Rcx, Reg::R8, Reg::R9];
    pub const SSE_ARG_REGS: [Xmm; 8] = [
        Xmm::X0,
        Xmm::X1,
        Xmm::X2,
        Xmm::X3,
        Xmm::X4,
        Xmm::X5,
        Xmm::X6,
        Xmm::X7,
    ];

    // Save policy for value registers. The fixed prologue preserves rbp.
    pub const CALLER_SAVED_GPRS: RegSet = RegSet::from_regs(&[
        Reg::Rax,
        Reg::Rcx,
        Reg::Rdx,
        Reg::Rsi,
        Reg::Rdi,
        Reg::R8,
        Reg::R9,
        Reg::R10,
        Reg::R11,
    ]);
    pub const CALLEE_SAVED_GPRS: RegSet =
        RegSet::from_regs(&[Reg::Rbx, Reg::R12, Reg::R13, Reg::R14, Reg::R15]);
    // One bit per architectural SSE register, including xmm8–15 even though
    // the machine layer currently only exposes xmm0–7.
    pub const CALLER_SAVED_XMM_MASK: u16 = 0xffff;
    pub const CALLEE_SAVED_XMM_MASK: u16 = 0;
    // psABI §3.5.7: a variadic callee's register save area holds the six
    // integer argument registers, then `xmm0`–`xmm7` in 16-byte slots; the
    // `va_list` tag is `{ u32 gp_offset, fp_offset; void *overflow_arg_area,
    // *reg_save_area; }`, its offsets counting into that area.
    pub const REG_SAVE_AREA_SIZE: u32 = 176;
    pub const REG_SAVE_GP_END: u32 = 48;
    pub const REG_SAVE_FP_SLOT: u32 = 16;
    pub const VA_GP_OFFSET: i64 = 0;
    pub const VA_FP_OFFSET: i64 = 4;
    pub const VA_OVERFLOW_ARG_AREA: i64 = 8;
    pub const VA_REG_SAVE_AREA: i64 = 16;
    const INT_RET_REG: Reg = Reg::Rax;
    const INT_RET_REG2: Reg = Reg::Rdx;
    const SSE_RET_REGS: [Xmm; 2] = [Xmm::X0, Xmm::X1];
    // System V AMD64 psABI §3.2.2: 16-byte stack alignment at call sites and
    // 16 bytes of saved `rbp` + return address below the first incoming stack arg.
    pub const STACK_ALIGN: usize = 16;
    pub const INCOMING_ARG_BASE: u32 = 16;
    // System V AMD64 psABI §3.2.3: stack arguments are rounded up to eightbytes.
    const STACK_SLOT_WIDTH: ScalarWidth = ScalarWidth::B8;
    // psABI §3.2.3 leaves upper bits of narrow integer arguments unspecified
    // (except `_Bool` bits 1..7 = 0), while GCC (`TARGET_PROMOTE_PROTOTYPES`)
    // and Clang extend sub-`int` (`i8`/`i16`) arguments to 32 bits in the
    // caller for both register and stack slots; `i32` is passed unextended.
    fn classify_arg_pass(param: AbiParam) -> Option<ScalarPass> {
        let width = ScalarWidth::from_int_ptr_type(param.ty())?;
        let ext = param.sign().map(Extend::from);
        Some(match width {
            ScalarWidth::B1 => ScalarPass::Narrow { width: NarrowWidth::B1, caller_ext: ext },
            ScalarWidth::B2 => ScalarPass::Narrow { width: NarrowWidth::B2, caller_ext: ext },
            ScalarWidth::B4 => ScalarPass::Narrow { width: NarrowWidth::B4, caller_ext: None },
            ScalarWidth::B8 => ScalarPass::Wide,
        })
    }

    // psABI §3.2.3: an aggregate over two eightbytes is MEMORY; otherwise
    // each eightbyte is INTEGER if any integer or pointer scalar overlaps it,
    // else SSE if a `float`/`double` one does. A `long double` makes its two
    // eightbytes X87 and X87UP, and merging X87 with anything else gives
    // MEMORY, so only an aggregate that is exactly one `long double` stays
    // `X87`. A second eightbyte holding none of them (only padding, as
    // `struct { _Alignas(16) char c; }` has) stays NO_CLASS and travels in
    // no register: the aggregate passes and returns in the first
    // eightbyte's register alone, as gcc and clang do. A NO_CLASS first
    // eightbyte needs a zero-size leading member, which C17 cannot
    // declare; it stays TBD (`None`). An aggregate with an unaligned
    // member is MEMORY whatever its size.
    pub fn classify_agg(param: AbiParam) -> Option<AggClass> {
        let size = param.ty().size();
        if size == 0 {
            return Some(AggClass::Empty);
        }
        if param.agg_bytes().vector16 {
            return Some(AggClass::VectorXmm);
        }
        let bytes = param.agg_bytes();
        if size > 16 || bytes.unaligned {
            return Some(AggClass::Memory);
        }
        if bytes.float128 && size == 16 {
            return Some(AggClass::Float128);
        }
        if bytes.x87 != 0 {
            let lone = bytes.x87 == 0xffff && bytes.int == 0 && bytes.float == 0;
            return Some(if lone {
                AggClass::X87
            } else {
                AggClass::Memory
            });
        }
        let class = |i: usize| {
            let mask = 0xffu16 << (8 * i);
            if bytes.int & mask != 0 {
                Some(EightbyteClass::Integer)
            } else if bytes.float & mask != 0 {
                Some(EightbyteClass::Sse)
            } else {
                None
            }
        };
        let lo = class(0)?;
        let hi = if size > 8 { class(1) } else { None };
        Some(AggClass::Regs(lo, hi))
    }

    // Registers for a register aggregate's eightbytes, taken in order from
    // the integer and SSE sequences, which advance independently.
    fn eightbytes(
        lo: EightbyteClass,
        hi: Option<EightbyteClass>,
        ints: &[Reg],
        sses: &[Xmm],
    ) -> Option<(Eightbyte<Reg>, Option<Eightbyte<Reg>>, usize, usize)> {
        let (mut ni, mut ns) = (0, 0);
        let mut pick = |c: EightbyteClass| match c {
            EightbyteClass::Integer => {
                ni += 1;
                ints.get(ni - 1).map(|&r| Eightbyte::Int(r))
            }
            EightbyteClass::Sse => {
                ns += 1;
                sses.get(ns - 1).map(|&x| Eightbyte::Sse(x))
            }
        };
        let lo = pick(lo)?;
        let hi = match hi {
            Some(c) => Some(pick(c)?),
            None => None,
        };
        Some((lo, hi, ni, ns))
    }

    // psABI §3.2.3 leaves upper bits of narrow return registers unspecified
    // (GCC leaves bits 8..63 dirty on `char`/`short`/`_Bool` and zeroes bits
    // 32..63 on negative `int`), so the caller extends `%rax` to canonical
    // 64-bit form before spilling.
    fn classify_ret_pass(ret: AbiParam) -> Option<ScalarPass> {
        let width = ScalarWidth::from_int_ptr_type(ret.ty())?;
        let ext = ret.sign().map(Extend::from);
        Some(match width {
            ScalarWidth::B1 => ScalarPass::Narrow { width: NarrowWidth::B1, caller_ext: ext },
            ScalarWidth::B2 => ScalarPass::Narrow { width: NarrowWidth::B2, caller_ext: ext },
            ScalarWidth::B4 => ScalarPass::Narrow { width: NarrowWidth::B4, caller_ext: ext },
            ScalarWidth::B8 => ScalarPass::Wide,
        })
    }
}

impl CallConv for SysV64 {
    type Reg = Reg;

    fn classify(&self, sig: &Signature) -> Result<TransportPlan<Reg>, AbiError> {
        let mut args = Vec::with_capacity(sig.params.len());
        let mut next_int = 0usize;
        let mut next_sse = 0usize;
        let mut stack_bytes = 0u32;
        let mut stack_align = Self::STACK_ALIGN as u32;
        // The return comes first: a MEMORY-class return takes the first
        // integer register for its hidden storage pointer (§3.2.3).
        let ret = match sig.ret {
            None => RetLoc::Void,
            // psABI §3.2.3: class COMPLEX_X87 returns in `st(0)` and `st(1)`
            // (as an argument it is MEMORY, the aggregate path below)
            Some(ret) if ret.agg_bytes().complex_x87 => RetLoc::ComplexX87,
            Some(ret) if ret.ty().is_agg() => {
                let size = ret.ty().size() as u32;
                match Self::classify_agg(ret).ok_or(AbiError::UnsupportedReturnType(ret.ty()))? {
                    AggClass::Memory => {
                        next_int = 1;
                        RetLoc::AggMemory {
                            ptr: Self::INT_ARG_REGS[0],
                            ret: Self::INT_RET_REG,
                            size,
                        }
                    }
                    AggClass::Regs(lo, hi) => {
                        let ints = [Self::INT_RET_REG, Self::INT_RET_REG2];
                        let (lo, hi, _, _) = Self::eightbytes(lo, hi, &ints, &Self::SSE_RET_REGS)
                            .expect("two return registers of each class");
                        RetLoc::AggReg { lo, hi, size }
                    }
                    AggClass::X87 => RetLoc::AggX87 { size },
                    AggClass::Float128 => RetLoc::Float128Agg { reg: Xmm::X0 },
                    AggClass::Empty => RetLoc::AggEmpty,
                    AggClass::VectorXmm => RetLoc::AggVec { reg: Self::SSE_RET_REGS[0], size },
                }
            }
            Some(ret) if ret.ty() == Type::F80 => RetLoc::X87,
            Some(ret) if ret.ty() == Type::I128 => {
                RetLoc::RegPair { lo: Self::INT_RET_REG, hi: Self::INT_RET_REG2 }
            }
            Some(ret) => match FloatWidth::from_type(ret.ty()) {
                // a float returns in `xmm0` (psABI §3.2.3)
                Some(width) => RetLoc::Xmm { reg: Xmm::X0, width },
                None => {
                    let pass = Self::classify_ret_pass(ret)
                        .ok_or(AbiError::UnsupportedReturnType(ret.ty()))?;
                    RetLoc::Reg { reg: Self::INT_RET_REG, pass }
                }
            },
        };
        for &param in &sig.params {
            if param.is_static_chain() {
                args.push(ArgLoc::Reg { reg: Reg::R10, pass: ScalarPass::Wide });
                continue;
            }
            // psABI §3.2.3: a `long double` is class X87/X87UP — always in
            // memory, a 16-byte slot at the next 16-aligned offset
            if param.ty() == Type::F80 {
                let offset = stack_bytes
                    .checked_next_multiple_of(16)
                    .filter(|o| o.checked_add(16).is_some_and(|e| i32::try_from(e).is_ok()))
                    .ok_or(AbiError::StackArgsTooLarge)?;
                stack_bytes = offset + 16;
                args.push(ArgLoc::X87 { offset });
                continue;
            }
            // psABI §3.2.3: `__int128` is two INTEGER eightbytes — either a
            // pair of GPRs, or a 16-aligned stack slot (without consuming a
            // lone remaining GPR); a `_BitInt(65..=128)`'s slot is 8-aligned.
            if param.ty() == Type::I128 {
                if next_int + 2 <= Self::INT_ARG_REGS.len() {
                    let lo = Self::INT_ARG_REGS[next_int];
                    let hi = Self::INT_ARG_REGS[next_int + 1];
                    next_int += 2;
                    args.push(ArgLoc::RegPair { lo, hi });
                } else {
                    let align = param.stack_align() as u32;
                    let offset = stack_bytes
                        .checked_next_multiple_of(align)
                        .filter(|o| o.checked_add(16).is_some_and(|e| i32::try_from(e).is_ok()))
                        .ok_or(AbiError::StackArgsTooLarge)?;
                    stack_bytes = offset + 16;
                    stack_align = stack_align.max(align);
                    args.push(ArgLoc::Stack128 { offset });
                }
                continue;
            }
            if param.ty().is_agg() {
                let size =
                    u32::try_from(param.ty().size()).map_err(|_| AbiError::StackArgsTooLarge)?;
                let class =
                    Self::classify_agg(param).ok_or(AbiError::UnsupportedParamType(param.ty()))?;
                if matches!(class, AggClass::Empty) {
                    args.push(ArgLoc::AggEmpty);
                    continue;
                }
                if matches!(class, AggClass::Float128) {
                    // one whole XMM register, or a 16-byte stack slot
                    if let Some(&reg) = Self::SSE_ARG_REGS.get(next_sse) {
                        next_sse += 1;
                        args.push(ArgLoc::Float128Agg { reg });
                    } else {
                        let offset = stack_bytes
                            .checked_next_multiple_of(16)
                            .filter(|o| o.checked_add(16).is_some_and(|e| i32::try_from(e).is_ok()))
                            .ok_or(AbiError::StackArgsTooLarge)?;
                        stack_bytes = offset + 16;
                        stack_align = stack_align.max(16);
                        args.push(ArgLoc::Float128Stack { offset });
                    }
                    continue;
                }
                if matches!(class, AggClass::VectorXmm)
                    && let Some(&reg) = Self::SSE_ARG_REGS.get(next_sse)
                {
                    next_sse += 1;
                    args.push(ArgLoc::AggVec { reg, size });
                    continue;
                }
                // a register aggregate goes whole into registers, or whole
                // onto the stack if too few of either class are left
                if let AggClass::Regs(lo, hi) = class
                    && let Some((lo, hi, ni, ns)) = Self::eightbytes(
                        lo,
                        hi,
                        &Self::INT_ARG_REGS[next_int..],
                        &Self::SSE_ARG_REGS[next_sse..],
                    )
                {
                    next_int += ni;
                    next_sse += ns;
                    args.push(ArgLoc::AggReg { lo, hi, size });
                    continue;
                }
                let align = u32::try_from(param.ty().align())
                    .map_err(|_| AbiError::StackArgsTooLarge)?
                    .max(8);
                let offset = stack_bytes
                    .checked_next_multiple_of(align)
                    .ok_or(AbiError::StackArgsTooLarge)?;
                let padded = size
                    .checked_next_multiple_of(8)
                    .ok_or(AbiError::StackArgsTooLarge)?;
                let end = offset
                    .checked_add(padded)
                    .filter(|&end| i32::try_from(end).is_ok())
                    .ok_or(AbiError::StackArgsTooLarge)?;
                stack_bytes = end;
                stack_align = stack_align.max(align);
                args.push(ArgLoc::AggStack { offset, size });
                continue;
            }
            // psABI §3.2.3: a `float`/`double` is class SSE — the next of
            // `xmm0`–`xmm7`, else an eightbyte stack slot (`float` in its
            // low four bytes); the two register sequences advance independently.
            let float = FloatWidth::from_type(param.ty());
            if let Some(width) = float
                && let Some(&reg) = Self::SSE_ARG_REGS.get(next_sse)
            {
                next_sse += 1;
                args.push(ArgLoc::Xmm { reg, width });
                continue;
            }
            if float == Some(FloatWidth::F128) {
                // out of XMM registers: a 16-byte, 16-aligned stack slot
                let offset = stack_bytes
                    .checked_next_multiple_of(16)
                    .filter(|o| o.checked_add(16).is_some_and(|e| i32::try_from(e).is_ok()))
                    .ok_or(AbiError::StackArgsTooLarge)?;
                stack_bytes = offset + 16;
                stack_align = stack_align.max(16);
                args.push(ArgLoc::Float128Stack { offset });
                continue;
            }
            let pass = match float {
                Some(width) => ScalarPass::float_bits(width),
                None => Self::classify_arg_pass(param)
                    .ok_or(AbiError::UnsupportedParamType(param.ty()))?,
            };
            if float.is_none()
                && let Some(&reg) = Self::INT_ARG_REGS.get(next_int)
            {
                next_int += 1;
                args.push(ArgLoc::Reg { reg, pass });
            } else {
                let slot = StackSlot::try_new(stack_bytes, Self::STACK_SLOT_WIDTH)
                    .ok_or(AbiError::StackArgsTooLarge)?;
                stack_bytes = slot.end();
                args.push(ArgLoc::Stack { slot, pass });
            }
        }
        let plan = TransportPlan::try_new(args, ret, stack_bytes)
            .expect("SysV64 classifier produces non-aliasing transport plans")
            .with_stack_align(stack_align);
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::AggBytes;

    #[test]
    fn classifies_six_integer_params_and_return() {
        let sig = Signature {
            params: vec![
                AbiParam::signed(NarrowInt::I8),
                AbiParam::unsigned(NarrowInt::I16),
                AbiParam::signed(NarrowInt::I32),
                AbiParam::i64(),
                AbiParam::ptr(),
                AbiParam::unsigned(NarrowInt::I32),
            ],
            ret: Some(AbiParam::signed(NarrowInt::I16)),
            variadic: false,
        };
        let plan = SysV64.classify(&sig).unwrap();
        assert_eq!(plan.stack_arg_bytes(), 0);
        assert_eq!(
            plan.args(),
            &[
                ArgLoc::Reg {
                    reg: Reg::Rdi,
                    pass: ScalarPass::Narrow {
                        width: NarrowWidth::B1,
                        caller_ext: Some(Extend::Sign),
                    },
                },
                ArgLoc::Reg {
                    reg: Reg::Rsi,
                    pass: ScalarPass::Narrow {
                        width: NarrowWidth::B2,
                        caller_ext: Some(Extend::Zero),
                    },
                },
                ArgLoc::Reg {
                    reg: Reg::Rdx,
                    pass: ScalarPass::Narrow { width: NarrowWidth::B4, caller_ext: None },
                },
                ArgLoc::Reg { reg: Reg::Rcx, pass: ScalarPass::Wide },
                ArgLoc::Reg { reg: Reg::R8, pass: ScalarPass::Wide },
                ArgLoc::Reg {
                    reg: Reg::R9,
                    pass: ScalarPass::Narrow { width: NarrowWidth::B4, caller_ext: None },
                },
            ]
        );
        assert_eq!(
            plan.ret(),
            RetLoc::Reg {
                reg: Reg::Rax,
                pass: ScalarPass::Narrow { width: NarrowWidth::B2, caller_ext: Some(Extend::Sign) },
            }
        );
    }

    #[test]
    fn classifies_void_and_narrow_returns() {
        let void_sig = Signature { params: vec![], ret: None, variadic: false };
        let plan = SysV64.classify(&void_sig).unwrap();
        assert!(plan.args().is_empty());
        assert_eq!(plan.stack_arg_bytes(), 0);
        assert_eq!(plan.ret(), RetLoc::Void);

        for (ret, expected_pass) in [
            (
                AbiParam::signed(NarrowInt::I8),
                ScalarPass::Narrow { width: NarrowWidth::B1, caller_ext: Some(Extend::Sign) },
            ),
            (
                AbiParam::unsigned(NarrowInt::I8),
                ScalarPass::Narrow { width: NarrowWidth::B1, caller_ext: Some(Extend::Zero) },
            ),
            (
                AbiParam::signed(NarrowInt::I32),
                ScalarPass::Narrow { width: NarrowWidth::B4, caller_ext: Some(Extend::Sign) },
            ),
            (
                AbiParam::unsigned(NarrowInt::I32),
                ScalarPass::Narrow { width: NarrowWidth::B4, caller_ext: Some(Extend::Zero) },
            ),
            (AbiParam::i64(), ScalarPass::Wide),
            (AbiParam::ptr(), ScalarPass::Wide),
        ] {
            let sig = Signature { params: vec![], ret: Some(ret), variadic: false };
            let plan = SysV64.classify(&sig).unwrap();
            assert_eq!(
                plan.ret(),
                RetLoc::Reg { reg: Reg::Rax, pass: expected_pass }
            );
        }
    }

    #[test]
    fn classifies_seven_eight_nine_params_into_eightbyte_stack_slots() {
        for count in [7usize, 8, 9] {
            let sig = Signature {
                params: vec![AbiParam::signed(NarrowInt::I32); count],
                ret: Some(AbiParam::signed(NarrowInt::I32)),
                variadic: false,
            };
            let plan = SysV64.classify(&sig).unwrap();
            let stack_count = (count - 6) as u32;
            assert_eq!(plan.stack_arg_bytes(), stack_count * 8);
            assert_eq!(plan.args().len(), count);
            for (k, loc) in plan.args()[6..].iter().enumerate() {
                assert_eq!(
                    *loc,
                    ArgLoc::Stack {
                        slot: StackSlot::try_new((k * 8) as u32, ScalarWidth::B8).unwrap(),
                        pass: ScalarPass::Narrow { width: NarrowWidth::B4, caller_ext: None },
                    }
                );
            }
        }
    }

    #[test]
    fn classifies_stack_param_widths_and_caller_normalization() {
        let mut params = vec![AbiParam::i64(); 6];
        params.extend([
            AbiParam::signed(NarrowInt::I8),
            AbiParam::unsigned(NarrowInt::I16),
            AbiParam::signed(NarrowInt::I32),
            AbiParam::i64(),
            AbiParam::ptr(),
        ]);
        let sig = Signature { params, ret: None, variadic: false };
        let plan = SysV64.classify(&sig).unwrap();
        assert_eq!(plan.stack_arg_bytes(), 40);
        assert_eq!(
            plan.args()[6..],
            [
                ArgLoc::Stack {
                    slot: StackSlot::try_new(0, ScalarWidth::B8).unwrap(),
                    pass: ScalarPass::Narrow {
                        width: NarrowWidth::B1,
                        caller_ext: Some(Extend::Sign),
                    },
                },
                ArgLoc::Stack {
                    slot: StackSlot::try_new(8, ScalarWidth::B8).unwrap(),
                    pass: ScalarPass::Narrow {
                        width: NarrowWidth::B2,
                        caller_ext: Some(Extend::Zero),
                    },
                },
                ArgLoc::Stack {
                    slot: StackSlot::try_new(16, ScalarWidth::B8).unwrap(),
                    pass: ScalarPass::Narrow { width: NarrowWidth::B4, caller_ext: None },
                },
                ArgLoc::Stack {
                    slot: StackSlot::try_new(24, ScalarWidth::B8).unwrap(),
                    pass: ScalarPass::Wide,
                },
                ArgLoc::Stack {
                    slot: StackSlot::try_new(32, ScalarWidth::B8).unwrap(),
                    pass: ScalarPass::Wide,
                },
            ]
        );
    }

    #[test]
    fn classifies_floats_into_sse_registers_independently_of_integers() {
        let f64p = AbiParam::wide(Type::F64).unwrap();
        let f32p = AbiParam::wide(Type::F32).unwrap();
        // 7 ints interleaved with 10 floats: ints take rdi..r9 then the
        // stack, floats take xmm0..xmm7 then the stack, slots in source order
        let mut params = vec![f64p, AbiParam::i64(), f32p];
        params.extend([AbiParam::i64(); 6]);
        params.extend([f64p; 6]);
        params.extend([f32p, f64p]);
        let sig = Signature { params, ret: Some(f32p), variadic: false };
        let plan = SysV64.classify(&sig).unwrap();
        let xmms: Vec<_> = plan.xmm_args().collect();
        assert_eq!(xmms.len(), 8);
        assert_eq!(xmms[0], (0, Xmm::X0, FloatWidth::F64));
        assert_eq!(xmms[1], (2, Xmm::X1, FloatWidth::F32));
        assert_eq!(xmms[7], (14, Xmm::X7, FloatWidth::F64));
        assert_eq!(plan.reg_args().count(), 6);
        let stack: Vec<_> = plan.stack_args().collect();
        let slot = |off| StackSlot::try_new(off, ScalarWidth::B8).unwrap();
        assert_eq!(
            stack,
            vec![
                (8, slot(0), ScalarPass::Wide),
                (15, slot(8), ScalarPass::float_bits(FloatWidth::F32)),
                (16, slot(16), ScalarPass::Wide),
            ]
        );
        assert_eq!(plan.stack_arg_bytes(), 24);
        assert_eq!(
            plan.ret(),
            RetLoc::Xmm { reg: Xmm::X0, width: FloatWidth::F32 }
        );
    }

    #[test]
    fn rejects_unsupported_abi_types() {
        let agg_ret = Signature {
            params: vec![],
            ret: Some(AbiParam::wide(Type::Agg { size: 16, align: 8 }).unwrap()),
            variadic: false,
        };
        assert_eq!(
            SysV64.classify(&agg_ret),
            Err(AbiError::UnsupportedReturnType(Type::Agg {
                size: 16,
                align: 8
            }))
        );
    }

    #[test]
    fn classifies_aggregates_by_eightbyte() {
        let int_bytes = |size: usize| AggBytes {
            int: (1u32 << size.min(16)).wrapping_sub(1) as u16,
            ..AggBytes::NONE
        };
        let agg = |size, align| AbiParam::agg(size, align, int_bytes(size));
        // 12 bytes: two INTEGER eightbytes; 24 bytes: MEMORY
        let sig = Signature {
            params: vec![agg(12, 4), agg(24, 8), agg(3, 1)],
            ret: Some(agg(24, 8)),
            variadic: false,
        };
        let plan = SysV64.classify(&sig).unwrap();
        assert_eq!(
            plan.ret(),
            RetLoc::AggMemory { ptr: Reg::Rdi, ret: Reg::Rax, size: 24 }
        );
        assert_eq!(
            plan.args(),
            &[
                ArgLoc::AggReg {
                    lo: Eightbyte::Int(Reg::Rsi),
                    hi: Some(Eightbyte::Int(Reg::Rdx)),
                    size: 12
                },
                ArgLoc::AggStack { offset: 0, size: 24 },
                ArgLoc::AggReg { lo: Eightbyte::Int(Reg::Rcx), hi: None, size: 3 },
            ]
        );
        assert_eq!(plan.stack_arg_bytes(), 24);

        // a two-eightbyte record with one register left goes whole on the
        // stack, and the register stays free for a later scalar
        let mut params = vec![AbiParam::i64(); 5];
        params.extend([agg(16, 8), AbiParam::i64()]);
        let plan = SysV64
            .classify(&Signature { params, ret: Some(agg(16, 8)), variadic: false })
            .unwrap();
        assert_eq!(plan.args()[5], ArgLoc::AggStack { offset: 0, size: 16 });
        assert_eq!(
            plan.args()[6],
            ArgLoc::Reg { reg: Reg::R9, pass: ScalarPass::Wide }
        );
        assert_eq!(
            plan.ret(),
            RetLoc::AggReg {
                lo: Eightbyte::Int(Reg::Rax),
                hi: Some(Eightbyte::Int(Reg::Rdx)),
                size: 16
            }
        );

        // SSE eightbytes take xmm registers, independently of INTEGER ones:
        // `{double, double}`, `{float, float, int}` (SSE then INTEGER), and
        // `{long, double}` returned in rax and xmm0
        let dd = AbiParam::agg(16, 8, AggBytes { float: 0xffff, ..AggBytes::NONE });
        let ffi = AbiParam::agg(
            12,
            4,
            AggBytes { int: 0x0f00, float: 0x00ff, ..AggBytes::NONE },
        );
        let ld = AbiParam::agg(
            16,
            8,
            AggBytes { int: 0x00ff, float: 0xff00, ..AggBytes::NONE },
        );
        let sig = Signature {
            params: vec![dd, ffi, AbiParam::i64()],
            ret: Some(ld),
            variadic: false,
        };
        let plan = SysV64.classify(&sig).unwrap();
        assert_eq!(
            plan.args(),
            &[
                ArgLoc::AggReg {
                    lo: Eightbyte::Sse(Xmm::X0),
                    hi: Some(Eightbyte::Sse(Xmm::X1)),
                    size: 16
                },
                ArgLoc::AggReg {
                    lo: Eightbyte::Sse(Xmm::X2),
                    hi: Some(Eightbyte::Int(Reg::Rdi)),
                    size: 12
                },
                ArgLoc::Reg { reg: Reg::Rsi, pass: ScalarPass::Wide },
            ]
        );
        assert_eq!(
            plan.ret(),
            RetLoc::AggReg {
                lo: Eightbyte::Int(Reg::Rax),
                hi: Some(Eightbyte::Sse(Xmm::X0)),
                size: 16
            }
        );
        // with xmm7 the only SSE register left, `{double, double}` goes
        // whole on the stack
        let mut params = vec![AbiParam::wide(Type::F64).unwrap(); 7];
        params.push(dd);
        let plan = SysV64
            .classify(&Signature { params, ret: None, variadic: false })
            .unwrap();
        assert_eq!(plan.args()[7], ArgLoc::AggStack { offset: 0, size: 16 });
        // an eightbyte holding no scalar at all is not supported
        let pad = AbiParam::agg(8, 8, AggBytes::NONE);
        let sig = Signature { params: vec![pad], ret: None, variadic: false };
        assert_eq!(
            SysV64.classify(&sig),
            Err(AbiError::UnsupportedParamType(pad.ty()))
        );
    }

    #[test]
    fn transport_plan_rejects_clobbering_and_malformed_layouts() {
        // Duplicate destination register would clobber an earlier argument.
        assert_eq!(
            TransportPlan::try_new(
                vec![
                    ArgLoc::Reg { reg: Reg::Rdi, pass: ScalarPass::Wide },
                    ArgLoc::Reg { reg: Reg::Rdi, pass: ScalarPass::Wide },
                ],
                RetLoc::Void,
                0,
            ),
            Err(PlanError::DuplicateArgReg)
        );

        // Overlapping stack slots would clobber an earlier stack argument.
        assert_eq!(
            TransportPlan::<Reg>::try_new(
                vec![
                    ArgLoc::Stack {
                        slot: StackSlot::try_new(0, ScalarWidth::B8).unwrap(),
                        pass: ScalarPass::Wide,
                    },
                    ArgLoc::Stack {
                        slot: StackSlot::try_new(4, ScalarWidth::B8).unwrap(),
                        pass: ScalarPass::Wide,
                    },
                ],
                RetLoc::Void,
                16,
            ),
            Err(PlanError::OverlappingStackSlots)
        );

        // Stack slot narrower than the scalar passed through it.
        assert_eq!(
            TransportPlan::<Reg>::try_new(
                vec![ArgLoc::Stack {
                    slot: StackSlot::try_new(0, ScalarWidth::B4).unwrap(),
                    pass: ScalarPass::Wide,
                }],
                RetLoc::Void,
                8,
            ),
            Err(PlanError::SlotNarrowerThanValue)
        );

        // Stack area smaller than the slot's end offset.
        assert_eq!(
            TransportPlan::<Reg>::try_new(
                vec![ArgLoc::Stack {
                    slot: StackSlot::try_new(8, ScalarWidth::B8).unwrap(),
                    pass: ScalarPass::Wide,
                }],
                RetLoc::Void,
                8,
            ),
            Err(PlanError::StackAreaTooSmall)
        );

        // Stack area exceeding i32::MAX.
        assert_eq!(
            TransportPlan::<Reg>::try_new(vec![], RetLoc::Void, i32::MAX as u32 + 1),
            Err(PlanError::StackAreaTooLarge)
        );
    }

    // psABI §3.2.3: X87 arguments go to memory at 16-aligned offsets, in
    // source order with the eightbytes that overflow their registers; the
    // result is returned in st(0)
    #[test]
    fn classifies_long_double_into_aligned_stack_slots() {
        let f80 = AbiParam::wide(Type::F80).unwrap();
        let mut params = vec![f80, AbiParam::i64()];
        params.extend([AbiParam::i64(); 5]);
        params.extend([AbiParam::i64(), f80, AbiParam::wide(Type::F64).unwrap()]);
        let plan = SysV64
            .classify(&Signature { params, ret: Some(f80), variadic: false })
            .unwrap();
        assert_eq!(plan.args()[0], ArgLoc::X87 { offset: 0 });
        assert_eq!(plan.x87_args().collect::<Vec<_>>(), vec![(0, 0), (8, 32)]);
        // the seventh integer lands at 16; the next X87 slot skips to 32
        let stack: Vec<_> = plan.stack_args().map(|(i, s, _)| (i, s.offset())).collect();
        assert_eq!(stack, vec![(7, 16)]);
        assert!(matches!(plan.args()[9], ArgLoc::Xmm { reg: Xmm::X0, .. }));
        assert_eq!(plan.stack_arg_bytes(), 48);
        assert_eq!(plan.ret(), RetLoc::X87);

        assert_eq!(
            TransportPlan::<Reg>::try_new(vec![ArgLoc::X87 { offset: 8 }], RetLoc::Void, 32),
            Err(PlanError::MisalignedX87Slot)
        );
        assert_eq!(
            TransportPlan::<Reg>::try_new(
                vec![ArgLoc::X87 { offset: 0 }, ArgLoc::X87 { offset: 0 }],
                RetLoc::Void,
                16
            ),
            Err(PlanError::OverlappingStackSlots)
        );

        // `struct { _Alignas(16) char c; }` (INTEGER, NO_CLASS) and its
        // `float` twin (SSE, NO_CLASS): one register each, so the next
        // argument of the class takes the next register
        let pc = AbiParam::agg(16, 16, AggBytes { int: 0x0001, ..AggBytes::NONE });
        let pf = AbiParam::agg(16, 16, AggBytes { float: 0x000f, ..AggBytes::NONE });
        assert_eq!(
            SysV64::classify_agg(pc),
            Some(AggClass::Regs(EightbyteClass::Integer, None))
        );
        assert_eq!(
            SysV64::classify_agg(pf),
            Some(AggClass::Regs(EightbyteClass::Sse, None))
        );
        let sig = Signature {
            params: vec![pc, AbiParam::i64(), pf, AbiParam::wide(Type::F64).unwrap()],
            ret: Some(pc),
            variadic: false,
        };
        let plan = SysV64.classify(&sig).unwrap();
        assert_eq!(
            plan.args(),
            &[
                ArgLoc::AggReg { lo: Eightbyte::Int(Reg::Rdi), hi: None, size: 16 },
                ArgLoc::Reg { reg: Reg::Rsi, pass: ScalarPass::Wide },
                ArgLoc::AggReg { lo: Eightbyte::Sse(Xmm::X0), hi: None, size: 16 },
                ArgLoc::Xmm { reg: Xmm::X1, width: FloatWidth::F64 },
            ]
        );
        assert_eq!(
            plan.ret(),
            RetLoc::AggReg { lo: Eightbyte::Int(Reg::Rax), hi: None, size: 16 }
        );

        // `struct { long double }` (X87, X87UP): memory as an argument,
        // `st(0)` as a return; any other scalar beside it makes it MEMORY
        let lone = AbiParam::agg(16, 16, AggBytes { x87: 0xffff, ..AggBytes::NONE });
        let mixed = AbiParam::agg(
            16,
            16,
            AggBytes { int: 0x000f, x87: 0xffff, ..AggBytes::NONE },
        );
        assert_eq!(SysV64::classify_agg(lone), Some(AggClass::X87));
        assert_eq!(SysV64::classify_agg(mixed), Some(AggClass::Memory));
        let sig = Signature {
            params: vec![AbiParam::i64(), lone],
            ret: Some(lone),
            variadic: false,
        };
        let plan = SysV64.classify(&sig).unwrap();
        assert_eq!(
            plan.args()[0],
            ArgLoc::Reg { reg: Reg::Rdi, pass: ScalarPass::Wide }
        );
        assert_eq!(plan.args()[1], ArgLoc::AggStack { offset: 0, size: 16 });
        assert_eq!(plan.ret(), RetLoc::AggX87 { size: 16 });
        let plan = SysV64
            .classify(&Signature { params: vec![], ret: Some(mixed), variadic: false })
            .unwrap();
        assert!(matches!(plan.ret(), RetLoc::AggMemory { .. }));
        assert_eq!(plan.stack_arg_align(), 16);
    }

    #[test]
    fn classifies_complex_values_as_their_parts() {
        // `float _Complex` is one SSE eightbyte, `double _Complex` two;
        // `long double _Complex` (COMPLEX_X87) is memory as an argument and
        // returns in `st(0)`/`st(1)`, which a structure holding one does not
        let fc = AbiParam::agg(8, 4, AggBytes { float: 0x00ff, ..AggBytes::NONE });
        let dc = AbiParam::agg(16, 8, AggBytes { float: 0xffff, ..AggBytes::NONE });
        let x87 = AggBytes { x87: 0xffff, ..AggBytes::NONE };
        let ldc = AbiParam::agg(32, 16, AggBytes { complex_x87: true, ..x87 });
        let holder = AbiParam::agg(32, 16, x87);
        let sig = Signature {
            params: vec![fc, dc, ldc, dc, dc, dc],
            ret: Some(ldc),
            variadic: false,
        };
        let plan = SysV64.classify(&sig).unwrap();
        assert_eq!(
            plan.args(),
            &[
                ArgLoc::AggReg { lo: Eightbyte::Sse(Xmm::X0), hi: None, size: 8 },
                ArgLoc::AggReg {
                    lo: Eightbyte::Sse(Xmm::X1),
                    hi: Some(Eightbyte::Sse(Xmm::X2)),
                    size: 16
                },
                ArgLoc::AggStack { offset: 0, size: 32 },
                ArgLoc::AggReg {
                    lo: Eightbyte::Sse(Xmm::X3),
                    hi: Some(Eightbyte::Sse(Xmm::X4)),
                    size: 16
                },
                ArgLoc::AggReg {
                    lo: Eightbyte::Sse(Xmm::X5),
                    hi: Some(Eightbyte::Sse(Xmm::X6)),
                    size: 16
                },
                // one SSE register left: the whole value goes to memory
                ArgLoc::AggStack { offset: 32, size: 16 },
            ]
        );
        assert_eq!(plan.ret(), RetLoc::ComplexX87);
        let plan = SysV64
            .classify(&Signature { params: vec![], ret: Some(holder), variadic: false })
            .unwrap();
        assert!(matches!(plan.ret(), RetLoc::AggMemory { .. }));
    }

    #[test]
    fn classifies_overaligned_stack_aggregates() {
        let s32 = AbiParam::agg(32, 32, AggBytes::NONE);
        let s64 = AbiParam::agg(64, 64, AggBytes::NONE);
        let mut params = vec![AbiParam::i64(); 7];
        params.push(s32);
        params.push(s64);
        let plan = SysV64
            .classify(&Signature { params, ret: Some(s32), variadic: false })
            .unwrap();
        // sret takes rdi, so 5 ints in regs and 2 ints on stack (offsets 0, 8);
        // s32 pads to offset 32 (end 64), s64 starts at offset 64 (end 128).
        assert_eq!(plan.args()[7], ArgLoc::AggStack { offset: 32, size: 32 });
        assert_eq!(plan.args()[8], ArgLoc::AggStack { offset: 64, size: 64 });
        assert_eq!(plan.stack_arg_bytes(), 128);
        assert_eq!(plan.stack_arg_align(), 64);
    }

    #[test]
    fn classifies_int128_pairs_returns_and_aligned_stack_slots() {
        let i128p = AbiParam::wide(Type::I128).unwrap();
        let i64p = AbiParam::i64();
        // 3 __int128 fill all 6 GPRs; the 4th spills to 16-aligned offset 0;
        // an i64 takes offset 16; the 5th __int128 aligns to offset 32.
        let plan = SysV64
            .classify(&Signature {
                params: vec![i128p, i128p, i128p, i128p, i64p, i128p],
                ret: Some(i128p),
                variadic: false,
            })
            .unwrap();
        assert_eq!(plan.ret(), RetLoc::RegPair { lo: Reg::Rax, hi: Reg::Rdx });
        assert_eq!(
            plan.args(),
            &[
                ArgLoc::RegPair { lo: Reg::Rdi, hi: Reg::Rsi },
                ArgLoc::RegPair { lo: Reg::Rdx, hi: Reg::Rcx },
                ArgLoc::RegPair { lo: Reg::R8, hi: Reg::R9 },
                ArgLoc::Stack128 { offset: 0 },
                ArgLoc::Stack {
                    slot: StackSlot::try_new(16, ScalarWidth::B8).unwrap(),
                    pass: ScalarPass::Wide,
                },
                ArgLoc::Stack128 { offset: 32 },
            ]
        );
        assert_eq!(plan.stack_arg_bytes(), 48);
        assert_eq!(plan.stack_arg_align(), 16);
        assert_eq!(plan.regs_used(), (6, 0));

        // 5 i64s leave only r9: __int128 spills without consuming r9, so the
        // following i64 still lands in r9.
        let plan = SysV64
            .classify(&Signature {
                params: vec![i64p, i64p, i64p, i64p, i64p, i128p, i64p],
                ret: Some(i128p),
                variadic: false,
            })
            .unwrap();
        assert_eq!(plan.args()[5], ArgLoc::Stack128 { offset: 0 });
        assert_eq!(
            plan.args()[6],
            ArgLoc::Reg { reg: Reg::R9, pass: ScalarPass::Wide }
        );
        assert_eq!(plan.regs_used(), (6, 0));
    }
}
