//! Calling-convention classification and ABI transport plans (D-10).
//!
//! One classifier owns register assignment, return placement, stack alignment,
//! and boundary normalization; callee prologues, caller argument marshalling,
//! and return lowering all consume its `TransportPlan`.

use std::fmt;

use super::machine::{Extend, NarrowWidth, Reg, ScalarWidth};
use crate::ir;
use crate::types::Type;

/// Normalization required for a narrow scalar crossing an ABI boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbiNorm {
    None,
    Extend { width: NarrowWidth, ext: Extend },
}

/// One parameter or return slot in a language-level call signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiParam {
    pub ty: Type,
    pub norm: AbiNorm,
}

impl AbiParam {
    pub fn plain(ty: Type) -> Self {
        Self { ty, norm: AbiNorm::None }
    }

    /// Normalize a narrow integer boundary value per `ext`; 64-bit, pointer,
    /// and `void` values need no re-extension.
    pub fn normalized(ty: Type, ext: Extend) -> Self {
        let norm = match ty {
            Type::I8 => AbiNorm::Extend { width: NarrowWidth::B1, ext },
            Type::I16 => AbiNorm::Extend { width: NarrowWidth::B2, ext },
            Type::I32 => AbiNorm::Extend { width: NarrowWidth::B4, ext },
            _ => AbiNorm::None,
        };
        Self { ty, norm }
    }
}

/// Language-level function or call signature classified by a `CallConv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub params: Vec<AbiParam>,
    pub ret: AbiParam,
}

impl Signature {
    pub fn from_ir_func(func: &ir::Function) -> Self {
        Self {
            params: func.params.iter().copied().map(AbiParam::plain).collect(),
            ret: AbiParam::plain(func.ret_ty),
        }
    }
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

/// Where one argument travels across a call boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgLoc<R> {
    Reg { reg: R, width: ScalarWidth, norm: AbiNorm },
    Stack { slot: StackSlot, width: ScalarWidth, norm: AbiNorm },
}

/// Where a function's return value travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetLoc<R> {
    Void,
    Reg { reg: R, width: ScalarWidth, norm: AbiNorm },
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
}

impl CallConv for SysV64 {
    type Reg = Reg;

    fn classify(&self, sig: &Signature) -> Result<TransportPlan<Reg>, AbiError> {
        let mut args = Vec::with_capacity(sig.params.len());
        let mut next_int = 0usize;
        let mut stack_bytes = 0u32;
        let slot_bytes = Self::STACK_SLOT_WIDTH.bytes() as u32;
        for param in &sig.params {
            let width =
                Self::integer_width(param.ty).ok_or(AbiError::UnsupportedParamType(param.ty))?;
            if let Some(&reg) = Self::INT_ARG_REGS.get(next_int) {
                next_int += 1;
                args.push(ArgLoc::Reg { reg, width, norm: param.norm });
            } else {
                let next_stack = stack_bytes
                    .checked_add(slot_bytes)
                    .filter(|&end| i32::try_from(end).is_ok())
                    .ok_or(AbiError::StackArgsTooLarge)?;
                let slot = StackSlot::new(stack_bytes, Self::STACK_SLOT_WIDTH);
                stack_bytes = next_stack;
                args.push(ArgLoc::Stack { slot, width, norm: param.norm });
            }
        }
        let ret = if sig.ret.ty == Type::Void {
            RetLoc::Void
        } else {
            let width = Self::integer_width(sig.ret.ty)
                .ok_or(AbiError::UnsupportedReturnType(sig.ret.ty))?;
            RetLoc::Reg { reg: Self::INT_RET_REG, width, norm: sig.ret.norm }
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
                AbiParam::plain(Type::I8),
                AbiParam::plain(Type::I16),
                AbiParam::plain(Type::I32),
                AbiParam::plain(Type::I64),
                AbiParam::plain(Type::Ptr),
                AbiParam::plain(Type::I32),
            ],
            ret: AbiParam::normalized(Type::I16, Extend::Sign),
        };
        let plan = SysV64.classify(&sig).unwrap();
        assert_eq!(plan.stack_align, 16);
        assert_eq!(plan.stack_arg_bytes, 0);
        assert_eq!(
            plan.args,
            vec![
                ArgLoc::Reg { reg: Reg::Rdi, width: ScalarWidth::B1, norm: AbiNorm::None },
                ArgLoc::Reg { reg: Reg::Rsi, width: ScalarWidth::B2, norm: AbiNorm::None },
                ArgLoc::Reg { reg: Reg::Rdx, width: ScalarWidth::B4, norm: AbiNorm::None },
                ArgLoc::Reg { reg: Reg::Rcx, width: ScalarWidth::B8, norm: AbiNorm::None },
                ArgLoc::Reg { reg: Reg::R8, width: ScalarWidth::B8, norm: AbiNorm::None },
                ArgLoc::Reg { reg: Reg::R9, width: ScalarWidth::B4, norm: AbiNorm::None },
            ]
        );
        assert_eq!(
            plan.ret,
            RetLoc::Reg {
                reg: Reg::Rax,
                width: ScalarWidth::B2,
                norm: AbiNorm::Extend { width: NarrowWidth::B2, ext: Extend::Sign },
            }
        );
    }

    #[test]
    fn classifies_void_return() {
        let sig = Signature { params: vec![], ret: AbiParam::plain(Type::Void) };
        let plan = SysV64.classify(&sig).unwrap();
        assert!(plan.args.is_empty());
        assert_eq!(plan.stack_arg_bytes, 0);
        assert_eq!(plan.ret, RetLoc::Void);
    }

    #[test]
    fn classifies_seven_eight_nine_params_into_eightbyte_stack_slots() {
        for count in [7usize, 8, 9] {
            let sig = Signature {
                params: vec![AbiParam::plain(Type::I32); count],
                ret: AbiParam::plain(Type::I32),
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
                        norm: AbiNorm::None,
                    }
                );
            }
        }
    }

    #[test]
    fn preserves_widths_and_normalization_for_stack_params() {
        let mut params = vec![AbiParam::plain(Type::I64); 6];
        params.extend([
            AbiParam::normalized(Type::I8, Extend::Sign),
            AbiParam::normalized(Type::I16, Extend::Zero),
            AbiParam::normalized(Type::I32, Extend::Sign),
            AbiParam::plain(Type::I64),
            AbiParam::plain(Type::Ptr),
        ]);
        let sig = Signature { params, ret: AbiParam::plain(Type::Void) };
        let plan = SysV64.classify(&sig).unwrap();
        assert_eq!(plan.stack_arg_bytes, 40);
        assert_eq!(
            plan.args[6..],
            [
                ArgLoc::Stack {
                    slot: StackSlot::new(0, ScalarWidth::B8),
                    width: ScalarWidth::B1,
                    norm: AbiNorm::Extend { width: NarrowWidth::B1, ext: Extend::Sign },
                },
                ArgLoc::Stack {
                    slot: StackSlot::new(8, ScalarWidth::B8),
                    width: ScalarWidth::B2,
                    norm: AbiNorm::Extend { width: NarrowWidth::B2, ext: Extend::Zero },
                },
                ArgLoc::Stack {
                    slot: StackSlot::new(16, ScalarWidth::B8),
                    width: ScalarWidth::B4,
                    norm: AbiNorm::Extend { width: NarrowWidth::B4, ext: Extend::Sign },
                },
                ArgLoc::Stack {
                    slot: StackSlot::new(24, ScalarWidth::B8),
                    width: ScalarWidth::B8,
                    norm: AbiNorm::None,
                },
                ArgLoc::Stack {
                    slot: StackSlot::new(32, ScalarWidth::B8),
                    width: ScalarWidth::B8,
                    norm: AbiNorm::None,
                },
            ]
        );
    }

    #[test]
    fn rejects_unsupported_abi_types() {
        let fp_param = Signature {
            params: vec![AbiParam::plain(Type::F64)],
            ret: AbiParam::plain(Type::Void),
        };
        assert_eq!(
            SysV64.classify(&fp_param),
            Err(AbiError::UnsupportedParamType(Type::F64))
        );

        let mut fp_stack_params = vec![AbiParam::plain(Type::I64); 6];
        fp_stack_params.push(AbiParam::plain(Type::F32));
        let fp_stack = Signature { params: fp_stack_params, ret: AbiParam::plain(Type::Void) };
        assert_eq!(
            SysV64.classify(&fp_stack),
            Err(AbiError::UnsupportedParamType(Type::F32))
        );

        let agg_ret = Signature {
            params: vec![],
            ret: AbiParam::plain(Type::Agg { size: 16, align: 8 }),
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
