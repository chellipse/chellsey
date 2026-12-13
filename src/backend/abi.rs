//! Calling-convention classification and ABI transport plans (D-10).
//!
//! One classifier owns register assignment, return placement, stack alignment,
//! and boundary normalization; callee prologues, caller argument marshalling,
//! and return lowering all consume its `TransportPlan`.

use std::fmt;

use super::machine::{Extend, NarrowWidth, Reg, ScalarWidth};
use crate::types::Type;
pub use crate::types::{AbiParam, NarrowInt, Signature, Signedness};

/// Normalization required for a narrow scalar crossing an ABI boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbiNorm {
    None,
    Extend { width: NarrowWidth, ext: Extend },
}

/// Byte offset and slot width of a stack-passed argument relative to the base
/// of the stack argument area (psABI §3.2.3); constructed only by a `CallConv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackSlot {
    offset: u32,
    slot_width: ScalarWidth,
}

impl StackSlot {
    fn new(offset: u32, slot_width: ScalarWidth) -> Self {
        Self { offset, slot_width }
    }

    pub fn offset(self) -> u32 {
        self.offset
    }

    pub fn slot_width(self) -> ScalarWidth {
        self.slot_width
    }

    pub fn end(self) -> usize {
        self.offset as usize + self.slot_width.bytes()
    }
}

/// Where one argument travels across a call boundary. `caller_norm` is the
/// extension the caller emits before passing; the callee stores `width` bytes
/// into its sized local slot and extends on typed loads (psABI §3.2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgLoc<R> {
    Reg { reg: R, width: ScalarWidth, caller_norm: AbiNorm },
    Stack { slot: StackSlot, width: ScalarWidth, caller_norm: AbiNorm },
}

/// Where a function's return value travels. `caller_norm` is the extension the
/// caller emits after `call` to restore canonical 64-bit form; the callee
/// already holds canonical values in the return register (psABI §3.2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetLoc<R> {
    Void,
    Reg { reg: R, width: ScalarWidth, caller_norm: AbiNorm },
}

/// Classified ABI transport plan for one signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportPlan<R> {
    pub args: Vec<ArgLoc<R>>,
    pub ret: RetLoc<R>,
    pub stack_align: usize,
    pub stack_arg_bytes: usize,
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
/// second target (e.g. AArch64) implements the same boundary.
pub trait CallConv {
    type Reg: Copy;

    fn classify(&self, sig: &Signature) -> Result<TransportPlan<Self::Reg>, AbiError>;
}

/// System V AMD64 ABI (psABI §3.2.2–§3.2.3), integer/pointer subset.
#[derive(Debug, Clone, Copy, Default)]
pub struct SysV64;

impl SysV64 {
    // System V AMD64 psABI §3.2.3 Figure 3.4: integer argument registers.
    const INT_ARG_REGS: [Reg; 6] = [Reg::Rdi, Reg::Rsi, Reg::Rdx, Reg::Rcx, Reg::R8, Reg::R9];
    const INT_RET_REG: Reg = Reg::Rax;
    // System V AMD64 psABI §3.2.2: 16-byte stack alignment at call sites.
    const STACK_ALIGN: usize = 16;
    // System V AMD64 psABI §3.2.3: stack arguments are rounded up to eightbytes.
    const STACK_SLOT_WIDTH: ScalarWidth = ScalarWidth::B8;

    fn integer_width(ty: Type) -> Option<ScalarWidth> {
        match ty {
            Type::I8 => Some(ScalarWidth::B1),
            Type::I16 => Some(ScalarWidth::B2),
            Type::I32 => Some(ScalarWidth::B4),
            Type::I64 | Type::Ptr => Some(ScalarWidth::B8),
            Type::Void | Type::F32 | Type::F64 | Type::Agg { .. } => None,
        }
    }
    fn extend_of(sign: Signedness) -> Extend {
        match sign {
            Signedness::Signed => Extend::Sign,
            Signedness::Unsigned => Extend::Zero,
        }
    }

    // psABI §3.2.3 leaves upper bits of narrow integer arguments unspecified
    // (except `_Bool` bits 1..7 = 0), while GCC (`TARGET_PROMOTE_PROTOTYPES`)
    // and Clang extend sub-`int` (`i8`/`i16`) arguments to 32 bits in the
    // caller for both register and stack slots; `i32` is passed unextended.
    fn caller_arg_norm(param: AbiParam) -> AbiNorm {
        let Some(sign) = param.sign() else {
            return AbiNorm::None;
        };
        match param.ty() {
            Type::I8 => AbiNorm::Extend { width: NarrowWidth::B1, ext: Self::extend_of(sign) },
            Type::I16 => AbiNorm::Extend { width: NarrowWidth::B2, ext: Self::extend_of(sign) },
            _ => AbiNorm::None,
        }
    }

    // psABI §3.2.3 leaves upper bits of narrow return registers unspecified
    // (GCC leaves bits 8..63 dirty on `char`/`short`/`_Bool` and zeroes bits
    // 32..63 on negative `int`), so the caller extends `%rax` to canonical
    // 64-bit form before spilling.
    fn caller_ret_norm(ret: AbiParam) -> AbiNorm {
        let Some(sign) = ret.sign() else {
            return AbiNorm::None;
        };
        match ret.ty() {
            Type::I8 => AbiNorm::Extend { width: NarrowWidth::B1, ext: Self::extend_of(sign) },
            Type::I16 => AbiNorm::Extend { width: NarrowWidth::B2, ext: Self::extend_of(sign) },
            Type::I32 => AbiNorm::Extend { width: NarrowWidth::B4, ext: Self::extend_of(sign) },
            _ => AbiNorm::None,
        }
    }
}

impl CallConv for SysV64 {
    type Reg = Reg;

    fn classify(&self, sig: &Signature) -> Result<TransportPlan<Reg>, AbiError> {
        let mut args = Vec::with_capacity(sig.params.len());
        let mut next_int = 0usize;
        let mut stack_bytes = 0u32;
        let slot_bytes = Self::STACK_SLOT_WIDTH.bytes() as u32;
        for &param in &sig.params {
            let width = Self::integer_width(param.ty())
                .ok_or(AbiError::UnsupportedParamType(param.ty()))?;
            let caller_norm = Self::caller_arg_norm(param);
            if let Some(&reg) = Self::INT_ARG_REGS.get(next_int) {
                next_int += 1;
                args.push(ArgLoc::Reg { reg, width, caller_norm });
            } else {
                let next_stack = stack_bytes
                    .checked_add(slot_bytes)
                    .filter(|&end| i32::try_from(end).is_ok())
                    .ok_or(AbiError::StackArgsTooLarge)?;
                let slot = StackSlot::new(stack_bytes, Self::STACK_SLOT_WIDTH);
                stack_bytes = next_stack;
                args.push(ArgLoc::Stack { slot, width, caller_norm });
            }
        }
        let ret = match sig.ret {
            None => RetLoc::Void,
            Some(ret) => {
                let width = Self::integer_width(ret.ty())
                    .ok_or(AbiError::UnsupportedReturnType(ret.ty()))?;
                RetLoc::Reg {
                    reg: Self::INT_RET_REG,
                    width,
                    caller_norm: Self::caller_ret_norm(ret),
                }
            }
        };
        Ok(TransportPlan {
            args,
            ret,
            stack_align: Self::STACK_ALIGN,
            stack_arg_bytes: stack_bytes as usize,
        })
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
        assert_eq!(plan.stack_align, 16);
        assert_eq!(plan.stack_arg_bytes, 0);
        assert_eq!(
            plan.args,
            vec![
                ArgLoc::Reg {
                    reg: Reg::Rdi,
                    width: ScalarWidth::B1,
                    caller_norm: AbiNorm::Extend { width: NarrowWidth::B1, ext: Extend::Sign },
                },
                ArgLoc::Reg {
                    reg: Reg::Rsi,
                    width: ScalarWidth::B2,
                    caller_norm: AbiNorm::Extend { width: NarrowWidth::B2, ext: Extend::Zero },
                },
                ArgLoc::Reg {
                    reg: Reg::Rdx,
                    width: ScalarWidth::B4,
                    caller_norm: AbiNorm::None,
                },
                ArgLoc::Reg {
                    reg: Reg::Rcx,
                    width: ScalarWidth::B8,
                    caller_norm: AbiNorm::None,
                },
                ArgLoc::Reg {
                    reg: Reg::R8,
                    width: ScalarWidth::B8,
                    caller_norm: AbiNorm::None,
                },
                ArgLoc::Reg {
                    reg: Reg::R9,
                    width: ScalarWidth::B4,
                    caller_norm: AbiNorm::None,
                },
            ]
        );
        assert_eq!(
            plan.ret,
            RetLoc::Reg {
                reg: Reg::Rax,
                width: ScalarWidth::B2,
                caller_norm: AbiNorm::Extend { width: NarrowWidth::B2, ext: Extend::Sign },
            }
        );
    }

    #[test]
    fn classifies_void_and_narrow_returns() {
        let void_sig = Signature { params: vec![], ret: None };
        let plan = SysV64.classify(&void_sig).unwrap();
        assert!(plan.args.is_empty());
        assert_eq!(plan.stack_arg_bytes, 0);
        assert_eq!(plan.ret, RetLoc::Void);

        for (ret, expected_width, expected_norm) in [
            (
                AbiParam::signed(NarrowInt::I8),
                ScalarWidth::B1,
                AbiNorm::Extend { width: NarrowWidth::B1, ext: Extend::Sign },
            ),
            (
                AbiParam::unsigned(NarrowInt::I8),
                ScalarWidth::B1,
                AbiNorm::Extend { width: NarrowWidth::B1, ext: Extend::Zero },
            ),
            (
                AbiParam::signed(NarrowInt::I32),
                ScalarWidth::B4,
                AbiNorm::Extend { width: NarrowWidth::B4, ext: Extend::Sign },
            ),
            (
                AbiParam::unsigned(NarrowInt::I32),
                ScalarWidth::B4,
                AbiNorm::Extend { width: NarrowWidth::B4, ext: Extend::Zero },
            ),
            (AbiParam::i64(), ScalarWidth::B8, AbiNorm::None),
            (AbiParam::ptr(), ScalarWidth::B8, AbiNorm::None),
        ] {
            let sig = Signature { params: vec![], ret: Some(ret) };
            let plan = SysV64.classify(&sig).unwrap();
            assert_eq!(
                plan.ret,
                RetLoc::Reg {
                    reg: Reg::Rax,
                    width: expected_width,
                    caller_norm: expected_norm,
                }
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
            let stack_count = count - 6;
            assert_eq!(plan.stack_align, 16);
            assert_eq!(plan.stack_arg_bytes, stack_count * 8);
            assert_eq!(plan.args.len(), count);
            for (k, loc) in plan.args[6..].iter().enumerate() {
                assert_eq!(
                    *loc,
                    ArgLoc::Stack {
                        slot: StackSlot::new((k * 8) as u32, ScalarWidth::B8),
                        width: ScalarWidth::B4,
                        caller_norm: AbiNorm::None,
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
        assert_eq!(plan.stack_arg_bytes, 40);
        assert_eq!(
            plan.args[6..],
            [
                ArgLoc::Stack {
                    slot: StackSlot::new(0, ScalarWidth::B8),
                    width: ScalarWidth::B1,
                    caller_norm: AbiNorm::Extend { width: NarrowWidth::B1, ext: Extend::Sign },
                },
                ArgLoc::Stack {
                    slot: StackSlot::new(8, ScalarWidth::B8),
                    width: ScalarWidth::B2,
                    caller_norm: AbiNorm::Extend { width: NarrowWidth::B2, ext: Extend::Zero },
                },
                ArgLoc::Stack {
                    slot: StackSlot::new(16, ScalarWidth::B8),
                    width: ScalarWidth::B4,
                    caller_norm: AbiNorm::None,
                },
                ArgLoc::Stack {
                    slot: StackSlot::new(24, ScalarWidth::B8),
                    width: ScalarWidth::B8,
                    caller_norm: AbiNorm::None,
                },
                ArgLoc::Stack {
                    slot: StackSlot::new(32, ScalarWidth::B8),
                    width: ScalarWidth::B8,
                    caller_norm: AbiNorm::None,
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
}
