//! Calling-convention classification and ABI transport plans (D-10).
//!
//! One classifier owns register assignment, return placement, stack alignment,
//! caller/callee-saved sets, and boundary normalization; callee prologues,
//! caller argument marshalling, and return lowering all consume its validated
//! `TransportPlan`.

use std::fmt;

use super::machine::{Reg, Xmm};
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
}

impl FloatWidth {
    pub fn from_type(ty: Type) -> Option<Self> {
        match ty {
            Type::F32 => Some(Self::F32),
            Type::F64 => Some(Self::F64),
            _ => None,
        }
    }

    // The same bits viewed as an integer scalar (a stack slot or spill moves
    // a float through a GPR untouched).
    pub fn scalar_width(self) -> ScalarWidth {
        match self {
            Self::F32 => ScalarWidth::B4,
            Self::F64 => ScalarWidth::B8,
        }
    }

    /// The bit pattern of `x` at this precision (`x` is exact at `F32`).
    pub fn bits(self, x: f64) -> i64 {
        match self {
            Self::F32 => i64::from((x as f32).to_bits()),
            Self::F64 => x.to_bits() as i64,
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
            Type::Void | Type::F32 | Type::F64 | Type::Agg { .. } => None,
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
            FloatWidth::F32 => Self::Narrow { width: NarrowWidth::B4, caller_ext: None },
            FloatWidth::F64 => Self::Wide,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgLoc<R> {
    Reg { reg: R, pass: ScalarPass },
    Xmm { reg: Xmm, width: FloatWidth },
    Stack { slot: StackSlot, pass: ScalarPass },
}

/// Where a function's return value travels. `pass` describes the scalar width
/// and any caller-side extension emitted after `call` to restore canonical
/// 64-bit form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetLoc<R> {
    Void,
    Reg { reg: R, pass: ScalarPass },
    Xmm { reg: Xmm, width: FloatWidth },
}

/// Structural violation rejected when constructing a `TransportPlan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    DuplicateArgReg,
    OverlappingStackSlots,
    SlotNarrowerThanValue,
    StackAreaTooSmall,
    StackAreaTooLarge,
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
        let mut used_regs: Vec<R> = Vec::new();
        let mut used_xmms: Vec<Xmm> = Vec::new();
        let mut used_slots: Vec<(u32, u32)> = Vec::new();
        for &loc in &args {
            match loc {
                ArgLoc::Reg { reg, .. } => {
                    if used_regs.contains(&reg) {
                        return Err(PlanError::DuplicateArgReg);
                    }
                    used_regs.push(reg);
                }
                ArgLoc::Xmm { reg, .. } => {
                    if used_xmms.contains(&reg) {
                        return Err(PlanError::DuplicateArgReg);
                    }
                    used_xmms.push(reg);
                }
                ArgLoc::Stack { slot, pass } => {
                    if pass.width().bytes() > slot.slot_width().bytes() {
                        return Err(PlanError::SlotNarrowerThanValue);
                    }
                    let start = slot.offset();
                    let end = slot.end();
                    if end > stack_arg_bytes {
                        return Err(PlanError::StackAreaTooSmall);
                    }
                    if used_slots.iter().any(|&(s, e)| start < e && s < end) {
                        return Err(PlanError::OverlappingStackSlots);
                    }
                    used_slots.push((start, end));
                }
            }
        }
        Ok(Self { args, ret, stack_arg_bytes })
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

    /// Register-passed arguments paired with their parameter index.
    pub fn reg_args(&self) -> impl Iterator<Item = (usize, R, ScalarPass)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::Reg { reg, pass } => Some((i, reg, pass)),
                ArgLoc::Xmm { .. } | ArgLoc::Stack { .. } => None,
            })
    }

    /// SSE-register-passed arguments paired with their parameter index.
    pub fn xmm_args(&self) -> impl Iterator<Item = (usize, Xmm, FloatWidth)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::Xmm { reg, width } => Some((i, reg, width)),
                ArgLoc::Reg { .. } | ArgLoc::Stack { .. } => None,
            })
    }

    /// Stack-passed arguments paired with their parameter index.
    pub fn stack_args(&self) -> impl Iterator<Item = (usize, StackSlot, ScalarPass)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::Stack { slot, pass } => Some((i, slot, pass)),
                ArgLoc::Reg { .. } | ArgLoc::Xmm { .. } => None,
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

/// System V AMD64 ABI (psABI §3.2.2–§3.2.3), integer/pointer subset.
#[derive(Debug, Clone, Copy, Default)]
pub struct SysV64;

impl SysV64 {
    // System V AMD64 psABI §3.2.3 Figure 3.4: integer argument registers.
    const INT_ARG_REGS: [Reg; 6] = [Reg::Rdi, Reg::Rsi, Reg::Rdx, Reg::Rcx, Reg::R8, Reg::R9];
    const INT_RET_REG: Reg = Reg::Rax;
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
        for &param in &sig.params {
            // psABI §3.2.3: a `float`/`double` is class SSE — the next of
            // `xmm0`–`xmm7`, else an eightbyte stack slot (`float` in its
            // low four bytes); the two register sequences advance independently.
            let float = FloatWidth::from_type(param.ty());
            if let Some(width) = float
                && let Some(&reg) = Xmm::ALL.get(next_sse)
            {
                next_sse += 1;
                args.push(ArgLoc::Xmm { reg, width });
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
        let ret = match sig.ret {
            None => RetLoc::Void,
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
        let plan = TransportPlan::try_new(args, ret, stack_bytes)
            .expect("SysV64 classifier produces non-aliasing transport plans");
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let void_sig = Signature { params: vec![], ret: None };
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
            let sig = Signature { params: vec![], ret: Some(ret) };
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
        let sig = Signature { params, ret: None };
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
        let sig = Signature { params, ret: Some(f32p) };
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
}
