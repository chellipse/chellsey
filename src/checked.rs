//! Checked-program stage boundary between semantic analysis and HIR generation.
//!
//! Only sema constructs a `Program`, and HIR generation accepts nothing else:
//! every name is a typed id, every object type is complete, value categories
//! (`Place`, `ValExpr`, `VoidExpr`) are distinct types with explicit reads and
//! array decay (N3220 6.3.2.1), every operator and conversion is resolved, and
//! every required constant expression (`case` labels, array bounds) is folded.

use crate::ast::{CType, Conv, FuncTy, IntTy, Layout};
use crate::diagnostic::Span;
use crate::types::{DeclId, FuncId, IBinOp, IPred, IdTable, LabelId, Type};

/// A function entity with linkage (N3220 6.2.2p5, 6.2.7p4), indexed by `FuncId`.
/// Compatible redeclarations across the translation unit denote one entity
/// whose `ty` is the composite of the declarations seen so far.
#[derive(Debug)]
pub struct FuncSig {
    pub decl: DeclId,
    pub name: String,
    pub ty: FuncTy,
    pub defined: bool,
    pub span: Span,
}

/// Category of an ordinary-namespace declaration (N3220 6.2.3). Separating
/// storage-bearing objects from functions and prototype-only parameters
/// prevents non-storage symbols from being treated as local slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclKind {
    Func(FuncId),
    Param { func: FuncId, index: usize, ty: CType },
    ProtoParam { ty: CType },
    Local { func: FuncId, ty: CType },
}

/// One ordinary-namespace declaration (N3220 6.2.3), indexed by `DeclId`.
/// Function types live exclusively in `FuncSig` so composite updates have one
/// owner.
#[derive(Debug)]
pub struct DeclInfo {
    pub name: Option<String>,
    pub kind: DeclKind,
    pub span: Span,
}

impl DeclInfo {
    /// Declared type of a storage-bearing object (`Param` or `Local`), or
    /// `None` for non-storage symbols (functions and prototype-only parameters).
    pub fn object_ty(&self) -> Option<&CType> {
        match &self.kind {
            DeclKind::Param { ty, .. } | DeclKind::Local { ty, .. } => Some(ty),
            DeclKind::Func(_) | DeclKind::ProtoParam { .. } => None,
        }
    }
}

/// A function-scoped `goto` label (N3220 6.2.1p3, 6.2.3), indexed by
/// `LabelId`. Only defined labels enter this table.
#[derive(Debug)]
pub struct LabelInfo {
    pub name: String,
    pub func: FuncId,
    pub span: Span,
}

/// Resolved symbol tables owned by a checked `Program`: ordinary declarations,
/// function entities, and labels indexed by namespace-typed ids.
#[derive(Debug, Default)]
pub struct ProgramInfo {
    pub decls: IdTable<DeclId, DeclInfo>,
    pub funcs: IdTable<FuncId, FuncSig>,
    pub labels: IdTable<LabelId, LabelInfo>,
}

impl ProgramInfo {
    pub(crate) fn insert_func(
        &mut self,
        name: String,
        ty: FuncTy,
        defined: bool,
        span: Span,
    ) -> (DeclId, FuncId) {
        let func_id = self.funcs.next_id();
        let decl_id = self.decls.push(DeclInfo {
            name: Some(name.clone()),
            kind: DeclKind::Func(func_id),
            span: span.clone(),
        });
        let pushed = self
            .funcs
            .push(FuncSig { decl: decl_id, name, ty, defined, span });
        debug_assert_eq!(pushed, func_id);
        (decl_id, func_id)
    }
}

/// A scalar value type that can flow through a checked expression
/// (N3220 6.2.5p21). `void`, arrays, and functions are unrepresentable here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarTy {
    Int(IntTy),
    Ptr,
}

impl ScalarTy {
    pub fn from_ctype(ty: &CType) -> Option<Self> {
        match ty {
            CType::Int(i) => Some(Self::Int(*i)),
            CType::Ptr(_) => Some(Self::Ptr),
            _ => None,
        }
    }

    pub fn int(self) -> Option<IntTy> {
        match self {
            Self::Int(i) => Some(i),
            Self::Ptr => None,
        }
    }

    pub fn is_signed(self) -> bool {
        matches!(self, Self::Int(i) if i.is_signed())
    }

    /// Map this scalar to its layout-final machine type for HIR.
    pub fn machine_ty(self) -> Type {
        match self {
            Self::Int(i) => match i.bits() {
                8 => Type::I8,
                16 => Type::I16,
                32 => Type::I32,
                _ => Type::I64,
            },
            Self::Ptr => Type::Ptr,
        }
    }

    /// Value conversion between any two scalars (N3220 6.3.1.2, 6.3.1.3, 6.3.2.3).
    pub fn conversion(self, to: Self) -> Conv {
        let from = match self {
            Self::Int(i) => i,
            Self::Ptr => IntTy::ULong,
        };
        match to {
            Self::Ptr => Conv::Keep,
            Self::Int(to) if to.holds(from) => Conv::Keep,
            Self::Int(IntTy::Bool) => Conv::Test,
            Self::Int(to) => to.wrap(),
        }
    }
}

/// Output of semantic analysis and sole input to HIR generation.
#[derive(Debug)]
pub struct Program {
    pub info: ProgramInfo,
    pub funcs: Vec<Function>,
}

/// One defined function body with resolved return type and parameters.
#[derive(Debug)]
pub struct Function {
    pub id: FuncId,
    pub ret: Option<ScalarTy>,
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
    pub body_span: Span,
}

/// One defined function parameter after parameter adjustment (N3220 6.7.6.3p7).
#[derive(Debug)]
pub struct Param {
    pub decl: DeclId,
    pub ty: ScalarTy,
}

/// Storage shape of a checked local declaration (N3220 6.2.5): scalar with
/// optional converted initializer, or complete array with resolved layout.
#[derive(Debug)]
pub enum LocalKind {
    Scalar { ty: ScalarTy, init: Option<ValExpr> },
    Array(Layout),
}

#[derive(Debug)]
pub struct LocalDecl {
    pub decl: DeclId,
    pub kind: LocalKind,
    pub span: Span,
}

/// The init clause of a `for` statement (N3220 6.8.5.3).
#[derive(Debug)]
pub enum ForInit {
    Decls(Vec<LocalDecl>),
    Expr(VoidExpr),
}

/// A resolved statement label: named `goto` target, folded `case` value
/// converted to the switch's promoted type (6.8.4.2p5), or `default`.
#[derive(Debug)]
pub enum LabelKind {
    Named(LabelId),
    Case(i64),
    Default,
}

#[derive(Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug)]
pub enum StmtKind {
    Compound(Vec<Stmt>),
    Decls(Vec<LocalDecl>),
    Expr(VoidExpr),
    Return(Option<ValExpr>),
    If {
        cond: ValExpr,
        then: Box<Stmt>,
        els: Option<Box<Stmt>>,
    },
    While {
        cond: ValExpr,
        body: Box<Stmt>,
    },
    DoWhile {
        body: Box<Stmt>,
        cond: ValExpr,
    },
    For {
        init: Option<ForInit>,
        cond: Option<ValExpr>,
        step: Option<VoidExpr>,
        body: Box<Stmt>,
    },
    Switch {
        disc: ValExpr,
        disc_ty: IntTy,
        body: Box<Stmt>,
    },
    Break,
    Continue,
    Goto(LabelId),
    Label {
        kind: LabelKind,
        body: Option<Box<Stmt>>,
    },
    Empty,
}

/// A checked lvalue designating storage (N3220 6.3.2.1): a local object or a
/// pointer dereference. Never produces a value directly; reads, array decay,
/// and address-taking are explicit `ValExprKind` nodes.
#[derive(Debug)]
pub enum Place {
    Local(DeclId),
    Deref(Box<ValExpr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntUnOp {
    Neg,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogicOp {
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtrStepDir {
    Add,
    Sub,
}

/// Resolved computation for a read-modify-write update (`lhs op= rhs`,
/// `++lhs`, `--lhs`, `lhs++`, `lhs--`; N3220 6.5.2.4, 6.5.3.1, 6.5.16.2).
#[derive(Debug)]
pub enum UpdateOp {
    Int {
        op: IBinOp,
        comp_ty: IntTy,
        to_comp: Conv,
        to_place: Conv,
        rhs: Box<ValExpr>,
    },
    PtrStep {
        dir: PtrStepDir,
        elem_size: i64,
        index: Box<ValExpr>,
    },
}

/// A checked value expression: always produces a scalar of type `ty`.
#[derive(Debug)]
pub struct ValExpr {
    pub kind: ValExprKind,
    pub ty: ScalarTy,
    pub span: Span,
}

#[derive(Debug)]
pub enum ValExprKind {
    IntLit(i64),
    // Explicit lvalue-to-rvalue conversion (N3220 6.3.2.1p2).
    Load(Place),
    // Explicit address-of (`&place`, N3220 6.5.3.2).
    AddrOf(Place),
    // Explicit array-to-pointer decay (N3220 6.3.2.1p3).
    ArrayDecay(Place),
    // Explicit or implicit scalar conversion (N3220 6.3, 6.5.4).
    Convert {
        expr: Box<ValExpr>,
        conv: Conv,
    },
    IntUn {
        op: IntUnOp,
        ty: IntTy,
        expr: Box<ValExpr>,
    },
    LogNot(Box<ValExpr>),
    IntBin {
        op: IBinOp,
        ty: IntTy,
        lhs: Box<ValExpr>,
        rhs: Box<ValExpr>,
    },
    Cmp {
        pred: IPred,
        operand_ty: ScalarTy,
        lhs: Box<ValExpr>,
        rhs: Box<ValExpr>,
    },
    Logic {
        op: LogicOp,
        lhs: Box<ValExpr>,
        rhs: Box<ValExpr>,
    },
    PtrStep {
        ptr: Box<ValExpr>,
        index: Box<ValExpr>,
        dir: PtrStepDir,
        elem_size: i64,
        index_first: bool,
    },
    PtrDiff {
        lhs: Box<ValExpr>,
        rhs: Box<ValExpr>,
        elem_size: i64,
    },
    Assign {
        lhs: Place,
        rhs: Box<ValExpr>,
    },
    Update {
        lhs: Place,
        op: UpdateOp,
        yield_old: bool,
    },
    Comma {
        lhs: Box<VoidExpr>,
        rhs: Box<ValExpr>,
    },
    Cond {
        cond: Box<ValExpr>,
        then: Box<ValExpr>,
        els: Box<ValExpr>,
    },
    // Direct call to a scalar-returning function (always yields a value).
    Call {
        callee: FuncId,
        args: Vec<ValExpr>,
    },
}

/// A checked expression evaluated strictly for side effects, yielding no value
/// (N3220 6.3.2.2).
#[derive(Debug)]
pub struct VoidExpr {
    pub kind: VoidExprKind,
    pub span: Span,
}

#[derive(Debug)]
pub enum VoidExprKind {
    // Discard the scalar result of an evaluated value expression.
    Discard(ValExpr),
    // Explicit `(void) expr` cast (kept distinct for ICE admissibility, 6.6p8).
    Cast(Box<VoidExpr>),
    // Direct call to a `void`-returning function.
    Call { callee: FuncId, args: Vec<ValExpr> },
    Comma { lhs: Box<VoidExpr>, rhs: Box<VoidExpr> },
    Cond { cond: ValExpr, then: Box<VoidExpr>, els: Box<VoidExpr> },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::CastKind;
    use IntTy::*;

    #[test]
    fn scalar_ty_maps_to_machine_ty_and_total_conversions() {
        assert_eq!(ScalarTy::from_ctype(&CType::Void), None);
        assert_eq!(
            ScalarTy::from_ctype(&CType::Array(Box::new(CType::INT), Some(2))),
            None
        );
        assert_eq!(ScalarTy::Int(Bool).machine_ty(), Type::I8);
        assert_eq!(ScalarTy::Int(Short).machine_ty(), Type::I16);
        assert_eq!(ScalarTy::Int(UInt).machine_ty(), Type::I32);
        assert_eq!(ScalarTy::Int(LongLong).machine_ty(), Type::I64);
        assert_eq!(ScalarTy::Ptr.machine_ty(), Type::Ptr);

        let conv = |a: IntTy, b: IntTy| ScalarTy::Int(a).conversion(ScalarTy::Int(b));
        assert_eq!(conv(UInt, Long), Conv::Keep);
        assert_eq!(conv(SChar, Int), Conv::Keep);
        // a signed source widening to an unsigned target still changes value
        assert_eq!(conv(SChar, UShort), Conv::Wrap(CastKind::Zext16));
        assert_eq!(conv(Int, UInt), Conv::Wrap(CastKind::Zext32));
        assert_eq!(conv(Int, ULong), Conv::Keep);
        assert_eq!(conv(Long, Int), Conv::Wrap(CastKind::Sext32));
        assert_eq!(conv(Int, Bool), Conv::Test);
        assert_eq!(conv(SChar, UShort).apply(-1), 65535);
        assert_eq!(conv(Long, Int).apply(1 << 32 | 7), 7);

        assert_eq!(ScalarTy::Ptr.conversion(ScalarTy::Int(Bool)), Conv::Test);
        assert_eq!(ScalarTy::Ptr.conversion(ScalarTy::Int(Int)), Int.wrap());
        assert_eq!(ScalarTy::Int(Int).conversion(ScalarTy::Ptr), Conv::Keep);
        assert_eq!(ScalarTy::Ptr.conversion(ScalarTy::Ptr), Conv::Keep);
    }
}
