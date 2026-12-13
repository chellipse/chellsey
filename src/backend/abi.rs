//! Calling-convention classification and ABI transport plans (D-10).
//!
//! One classifier owns register assignment, return placement, stack alignment,
//! caller/callee-saved sets, and boundary normalization; callee prologues,
//! caller argument marshalling, and return lowering all consume its validated
//! `TransportPlan`.

use std::fmt;

use super::machine::Reg;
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

/// Validated non-zero power-of-two stack alignment in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct StackAlign(u32);

impl StackAlign {
    pub const fn new(bytes: u32) -> Self {
        assert!(
            bytes.is_power_of_two(),
            "stack alignment must be a power of two"
        );
        Self(bytes)
    }

    pub const fn try_new(bytes: u32) -> Option<Self> {
        if bytes.is_power_of_two() {
            Some(Self(bytes))
        } else {
            None
        }
    }

    pub const fn bytes(self) -> u32 {
        self.0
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgLoc<R> {
    Reg { reg: R, pass: ScalarPass },
    Stack { slot: StackSlot, pass: ScalarPass },
}

/// Where a function's return value travels. `pass` describes the scalar width
/// and any caller-side extension emitted after `call` to restore canonical
/// 64-bit form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetLoc<R> {
    Void,
    Reg { reg: R, pass: ScalarPass },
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
    stack_align: StackAlign,
    stack_arg_bytes: u32,
}

impl<R: Copy + Eq> TransportPlan<R> {
    pub fn try_new(
        args: Vec<ArgLoc<R>>,
        ret: RetLoc<R>,
        stack_align: StackAlign,
        stack_arg_bytes: u32,
    ) -> Result<Self, PlanError> {
        if i32::try_from(stack_arg_bytes).is_err() {
            return Err(PlanError::StackAreaTooLarge);
        }
        let mut used_regs: Vec<R> = Vec::new();
        let mut used_slots: Vec<(u32, u32)> = Vec::new();
        for &loc in &args {
            match loc {
                ArgLoc::Reg { reg, .. } => {
                    if used_regs.contains(&reg) {
                        return Err(PlanError::DuplicateArgReg);
                    }
                    used_regs.push(reg);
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
        Ok(Self { args, ret, stack_align, stack_arg_bytes })
    }

    pub fn args(&self) -> &[ArgLoc<R>] {
        &self.args
    }

    pub fn ret(&self) -> RetLoc<R> {
        self.ret
    }

    pub fn stack_align(&self) -> StackAlign {
        self.stack_align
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
                ArgLoc::Stack { .. } => None,
            })
    }

    /// Stack-passed arguments paired with their parameter index.
    pub fn stack_args(&self) -> impl Iterator<Item = (usize, StackSlot, ScalarPass)> + '_ {
        self.args
            .iter()
            .enumerate()
            .filter_map(|(i, loc)| match *loc {
                ArgLoc::Stack { slot, pass } => Some((i, slot, pass)),
                ArgLoc::Reg { .. } => None,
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

    fn stack_align(&self) -> StackAlign;
    fn incoming_arg_base(&self) -> u32;
    fn caller_saved(&self) -> &'static [Self::Reg];
    fn callee_saved(&self) -> &'static [Self::Reg];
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
    const STACK_ALIGN: StackAlign = StackAlign::new(16);
    const INCOMING_ARG_BASE: u32 = 16;
    // System V AMD64 psABI §3.2.3: stack arguments are rounded up to eightbytes.
    const STACK_SLOT_WIDTH: ScalarWidth = ScalarWidth::B8;
    // Every register in `Reg::ALL` is caller-saved under System V AMD64.
    const CALLER_SAVED: [Reg; 7] = Reg::ALL;
    const CALLEE_SAVED: [Reg; 0] = [];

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

    fn stack_align(&self) -> StackAlign {
        Self::STACK_ALIGN
    }

    fn incoming_arg_base(&self) -> u32 {
        Self::INCOMING_ARG_BASE
    }

    fn caller_saved(&self) -> &'static [Reg] {
        &Self::CALLER_SAVED
    }

    fn callee_saved(&self) -> &'static [Reg] {
        &Self::CALLEE_SAVED
    }

    fn classify(&self, sig: &Signature) -> Result<TransportPlan<Reg>, AbiError> {
        let mut args = Vec::with_capacity(sig.params.len());
        let mut next_int = 0usize;
        let mut stack_bytes = 0u32;
        for &param in &sig.params {
            let pass =
                Self::classify_arg_pass(param).ok_or(AbiError::UnsupportedParamType(param.ty()))?;
            if let Some(&reg) = Self::INT_ARG_REGS.get(next_int) {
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
            Some(ret) => {
                let pass = Self::classify_ret_pass(ret)
                    .ok_or(AbiError::UnsupportedReturnType(ret.ty()))?;
                RetLoc::Reg { reg: Self::INT_RET_REG, pass }
            }
        };
        let plan = TransportPlan::try_new(args, ret, Self::STACK_ALIGN, stack_bytes)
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
        assert_eq!(plan.stack_align().bytes(), 16);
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
            assert_eq!(plan.stack_align().bytes(), 16);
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
    fn rejects_unsupported_abi_types() {
        let fp_param = Signature { params: vec![AbiParam::wide(Type::F64).unwrap()], ret: None };
        assert_eq!(
            SysV64.classify(&fp_param),
            Err(AbiError::UnsupportedParamType(Type::F64))
        );

        let mut fp_stack_params = vec![AbiParam::i64(); 6];
        fp_stack_params.push(AbiParam::wide(Type::F32).unwrap());
        let fp_stack = Signature { params: fp_stack_params, ret: None };
        assert_eq!(
            SysV64.classify(&fp_stack),
            Err(AbiError::UnsupportedParamType(Type::F32))
        );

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
        let align16 = StackAlign::new(16);
        assert_eq!(StackAlign::try_new(0), None);
        assert_eq!(StackAlign::try_new(12), None);
        assert_eq!(StackAlign::try_new(16), Some(align16));

        // Duplicate destination register would clobber an earlier argument.
        assert_eq!(
            TransportPlan::try_new(
                vec![
                    ArgLoc::Reg { reg: Reg::Rdi, pass: ScalarPass::Wide },
                    ArgLoc::Reg { reg: Reg::Rdi, pass: ScalarPass::Wide },
                ],
                RetLoc::Void,
                align16,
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
                align16,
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
                align16,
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
                align16,
                8,
            ),
            Err(PlanError::StackAreaTooSmall)
        );

        // Stack area exceeding i32::MAX.
        assert_eq!(
            TransportPlan::<Reg>::try_new(vec![], RetLoc::Void, align16, i32::MAX as u32 + 1),
            Err(PlanError::StackAreaTooLarge)
        );
    }

    #[test]
    fn sysv_register_sets_are_consistent() {
        let caller = SysV64.caller_saved();
        let callee = SysV64.callee_saved();
        for r in SysV64::INT_ARG_REGS {
            assert!(caller.contains(&r));
            assert!(!callee.contains(&r));
        }
        assert!(caller.contains(&SysV64::INT_RET_REG));
        assert!(!callee.contains(&SysV64::INT_RET_REG));
        assert_eq!(SysV64.incoming_arg_base(), 16);
    }
}
