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

/// Where one argument travels across a call boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgLoc<R> {
    Reg { reg: R, width: ScalarWidth, norm: AbiNorm },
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
}

/// Backend ABI classification error (e.g. unimplemented stack passing or FP).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AbiError {
    TooManyParams { max: usize, got: usize },
    UnsupportedParamType(Type),
    UnsupportedReturnType(Type),
}

impl fmt::Display for AbiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyParams { max, .. } => {
                write!(f, "more than {max} parameters are not yet supported (TBD)")
            }
            Self::UnsupportedParamType(ty) => {
                write!(f, "`{ty}` parameters are not yet supported (TBD)")
            }
            Self::UnsupportedReturnType(ty) => {
                write!(f, "`{ty}` return values are not yet supported (TBD)")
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

/// System V AMD64 ABI (psABI §3.2.2–§3.2.3), integer/pointer register subset.
#[derive(Debug, Clone, Copy, Default)]
pub struct SysV64;

impl SysV64 {
    // System V AMD64 psABI §3.2.3 Figure 3.4: integer argument registers.
    const INT_ARG_REGS: [Reg; 6] = [Reg::Rdi, Reg::Rsi, Reg::Rdx, Reg::Rcx, Reg::R8, Reg::R9];
    const INT_RET_REG: Reg = Reg::Rax;
    // System V AMD64 psABI §3.2.2: 16-byte stack alignment at call sites.
    const STACK_ALIGN: usize = 16;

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
        for param in &sig.params {
            let width =
                Self::integer_width(param.ty).ok_or(AbiError::UnsupportedParamType(param.ty))?;
            let Some(&reg) = Self::INT_ARG_REGS.get(next_int) else {
                return Err(AbiError::TooManyParams {
                    max: Self::INT_ARG_REGS.len(),
                    got: sig.params.len(),
                });
            };
            next_int += 1;
            args.push(ArgLoc::Reg { reg, width, norm: param.norm });
        }
        let ret = if sig.ret.ty == Type::Void {
            RetLoc::Void
        } else {
            let width = Self::integer_width(sig.ret.ty)
                .ok_or(AbiError::UnsupportedReturnType(sig.ret.ty))?;
            RetLoc::Reg { reg: Self::INT_RET_REG, width, norm: sig.ret.norm }
        };
        Ok(TransportPlan { args, ret, stack_align: Self::STACK_ALIGN })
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
        assert_eq!(plan.ret, RetLoc::Void);
    }

    #[test]
    fn rejects_more_than_six_params_with_expected_diagnostic() {
        let sig = Signature {
            params: vec![AbiParam::plain(Type::I32); 7],
            ret: AbiParam::plain(Type::I32),
        };
        let err = SysV64.classify(&sig).unwrap_err();
        assert_eq!(err, AbiError::TooManyParams { max: 6, got: 7 });
        assert!(
            err.to_string()
                .contains("more than 6 parameters are not yet supported")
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
