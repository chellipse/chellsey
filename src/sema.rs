use std::collections::{HashMap, HashSet};

use anyhow::anyhow;

use crate::ast::{
    self, ArrayDim, BinOp, CType, Derived, Expr, ExprKind, ExtDeclKind, FuncHeader, FuncTy,
    InitDeclarator, IntTy, Layout, MAX_OBJECT_SIZE, PTRDIFF, ParsedType, Quals, SIZE_T, Stmt,
    StmtKind, StorageClass, TranslationUnit, UnOp,
};
use crate::checked::{
    self, BreakTarget, CheckedFuncTy, ForInit, IntUnOp, LabelKind, LocalDecl, LogicOp, ObjectTy,
    Place, Program, ProgramInfo, PtrStepDir, ScalarCType, ScalarTy, UpdateYield, ValExpr, VoidExpr,
};
use crate::diagnostic::{Error, Span};
use crate::types::{DeclId, FuncId, IBinOp, IPred, Id, LabelId, LoopId, ObjId, SwitchId};

type Result<T> = std::result::Result<T, Error>;

// One binding in a lexical ordinary-identifier scope (N3220 6.2.3). Functions
// carry the composite type visible in that scope (6.2.7p4), keeping block-scope
// refinements from leaking past their block while sharing one `FuncId`.
#[derive(Clone)]
enum ScopeEntry {
    Obj(ObjId),
    ProtoParam(DeclId),
    Func { id: FuncId, ty: QFuncTy },
}

// A function type with qualifiers intact (N3220 6.7.4), as sema checks it;
// `CheckedFuncTy` is its erased form. Parameter types have their top-level
// qualifiers stripped (6.7.7.4p14), so compatibility here is exact at every
// pointee level.
#[derive(Clone, PartialEq, Eq)]
struct QFuncTy {
    ret: Option<CType>,
    params: Vec<CType>,
    varargs: bool,
}

impl QFuncTy {
    fn composite(&self, other: &Self) -> Option<Self> {
        if self.varargs != other.varargs || self.params.len() != other.params.len() {
            return None;
        }
        let ret = match (&self.ret, &other.ret) {
            (None, None) => None,
            (Some(a), Some(b)) => Some(a.composite(b)?),
            _ => return None,
        };
        let params = self
            .params
            .iter()
            .zip(&other.params)
            .map(|(a, b)| a.composite(b))
            .collect::<Option<Vec<_>>>()?;
        Some(Self { ret, params, varargs: self.varargs })
    }
}

// Lexical scope stack for C's ordinary identifier name space (N3220 6.2.3):
// scope 0 is file scope and persists across the translation unit; prototype,
// function-body, block, and `for`-clause scopes nest above it (6.2.1).
struct OrdinaryScopes {
    scopes: Vec<HashMap<String, ScopeEntry>>,
}

impl OrdinaryScopes {
    fn new() -> Self {
        Self { scopes: vec![HashMap::new()] }
    }

    fn push(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop(&mut self) {
        debug_assert!(self.scopes.len() > 1, "cannot pop file scope");
        self.scopes.pop();
    }

    fn lookup(&self, name: &str) -> Option<&ScopeEntry> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    fn lookup_current(&self, name: &str) -> Option<&ScopeEntry> {
        self.scopes.last().unwrap().get(name)
    }

    fn bind(&mut self, name: String, entry: ScopeEntry) {
        let prev = self.scopes.last_mut().unwrap().insert(name, entry);
        debug_assert!(
            prev.is_none(),
            "caller checks for same-scope conflicts before binding"
        );
    }

    fn bind_func(&mut self, name: String, id: FuncId, ty: QFuncTy) {
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name, ScopeEntry::Func { id, ty });
    }
}

// Enclosing structured control-flow construct for `break`, `continue`, `case`,
// and `default` resolution (N3220 6.8.4.2, 6.8.6.2, 6.8.6.3).
enum CfEntry {
    Loop(LoopId),
    Switch(SwitchAcc),
}

// Per-switch accumulator: its id, promoted controlling type, converted case
// values seen so far (for duplicate detection), and whether `default` appeared.
struct SwitchAcc {
    id: SwitchId,
    ty: IntTy,
    values: HashSet<i64>,
    has_default: bool,
}

// ----- integer constant expression folding (N3220 6.6) ---------------------

// Folded ICE state carried alongside every checked expression so runtime
// expressions, array bounds, and `case` labels share one folding rule without
// walking the checked tree a second time.
enum ConstVal {
    Known(i64),
    Ub(Error),
    UntakenOnly,
    NotIce,
}

#[derive(Clone, Copy)]
enum ConstVoid {
    Valid,
    NotIce,
}

impl ConstVal {
    fn is_ice_syntax(&self) -> bool {
        !matches!(self, Self::NotIce)
    }

    fn is_zero(&self) -> bool {
        matches!(self, Self::Known(0))
    }

    fn into_ice(self) -> Result<Option<i64>> {
        match self {
            Self::Known(v) => Ok(Some(v)),
            Self::Ub(err) => Err(err),
            Self::UntakenOnly | Self::NotIce => Ok(None),
        }
    }

    fn convert(self, from: ScalarTy, to: ScalarTy) -> Self {
        if to.int().is_none() {
            return Self::NotIce;
        }
        match self {
            Self::Known(v) => Self::Known(from.conversion(to).apply(v)),
            other => other,
        }
    }

    fn int_un(self, op: IntUnOp, ty: IntTy, span: &Span) -> Self {
        let Self::Known(v) = self else {
            return self;
        };
        match op {
            IntUnOp::Neg if ty.is_signed() => exact_int(-(v as i128), ty, span),
            IntUnOp::Neg => Self::Known(ty.wrap().apply(v.wrapping_neg())),
            IntUnOp::BitNot => Self::Known(ty.wrap().apply(!v)),
        }
    }

    fn log_not(self) -> Self {
        match self {
            Self::Known(v) => Self::Known((v == 0) as i64),
            other => other,
        }
    }

    fn cmp(self, rhs: Self, pred: IPred) -> Self {
        let (a, b) = match (self, rhs) {
            (Self::NotIce, _) | (_, Self::NotIce) => return Self::NotIce,
            (Self::UntakenOnly, _) | (_, Self::UntakenOnly) => return Self::UntakenOnly,
            (Self::Ub(e), _) | (_, Self::Ub(e)) => return Self::Ub(e),
            (Self::Known(a), Self::Known(b)) => (a, b),
        };
        let r = match pred {
            IPred::Eq => a == b,
            IPred::Ne => a != b,
            IPred::SLt => a < b,
            IPred::SLe => a <= b,
            IPred::SGt => a > b,
            IPred::SGe => a >= b,
            IPred::ULt => (a as u64) < (b as u64),
            IPred::ULe => (a as u64) <= (b as u64),
            IPred::UGt => (a as u64) > (b as u64),
            IPred::UGe => (a as u64) >= (b as u64),
        };
        Self::Known(r as i64)
    }

    fn int_bin(self, rhs: Self, op: IBinOp, ty: IntTy, rhs_ty: IntTy, span: &Span) -> Self {
        let (a, b) = match (self, rhs) {
            (Self::NotIce, _) | (_, Self::NotIce) => return Self::NotIce,
            (Self::UntakenOnly, _) | (_, Self::UntakenOnly) => return Self::UntakenOnly,
            (Self::Ub(e), _) | (_, Self::Ub(e)) => return Self::Ub(e),
            (Self::Known(a), Self::Known(b)) => (a, b),
        };
        let wrap = |v: i64| ty.wrap().apply(v);
        let ub = |msg: String| Self::Ub(span.clone().into_error(anyhow!("{msg}")));
        match op {
            IBinOp::Shl | IBinOp::AShr | IBinOp::LShr => {
                if (rhs_ty.is_signed() && b < 0) || b as u64 >= u64::from(ty.bits()) {
                    return ub(format!("shift count `{b}` is out of range for `{ty}`"));
                }
                match op {
                    IBinOp::Shl if !ty.is_signed() => Self::Known(wrap(a << b)),
                    IBinOp::Shl if a < 0 => ub(format!("left shift of negative value `{a}`")),
                    IBinOp::Shl => exact_int((a as i128) << b, ty, span),
                    IBinOp::AShr => Self::Known(a >> b),
                    IBinOp::LShr => Self::Known(((a as u64) >> b) as i64),
                    _ => unreachable!(),
                }
            }
            IBinOp::SDiv | IBinOp::UDiv | IBinOp::SRem | IBinOp::URem if b == 0 => {
                ub("division by zero".into())
            }
            // `a % b` is undefined exactly when `a / b` overflows (6.5.5p6)
            IBinOp::SDiv | IBinOp::SRem => {
                let (a, b) = (a as i128, b as i128);
                if let Self::Ub(err) = exact_int(a / b, ty, span) {
                    return Self::Ub(err);
                }
                Self::Known(if op == IBinOp::SDiv { a / b } else { a % b } as i64)
            }
            IBinOp::UDiv => Self::Known(wrap(((a as u64) / (b as u64)) as i64)),
            IBinOp::URem => Self::Known(wrap(((a as u64) % (b as u64)) as i64)),
            IBinOp::Add if ty.is_signed() => exact_int(a as i128 + b as i128, ty, span),
            IBinOp::Sub if ty.is_signed() => exact_int(a as i128 - b as i128, ty, span),
            IBinOp::Mul if ty.is_signed() => exact_int(a as i128 * b as i128, ty, span),
            IBinOp::Add => Self::Known(wrap((a as u64).wrapping_add(b as u64) as i64)),
            IBinOp::Sub => Self::Known(wrap((a as u64).wrapping_sub(b as u64) as i64)),
            IBinOp::Mul => Self::Known(wrap((a as u64).wrapping_mul(b as u64) as i64)),
            IBinOp::And => Self::Known(wrap(((a as u64) & (b as u64)) as i64)),
            IBinOp::Or => Self::Known(wrap(((a as u64) | (b as u64)) as i64)),
            IBinOp::Xor => Self::Known(wrap(((a as u64) ^ (b as u64)) as i64)),
        }
    }

    fn logic(self, rhs: Self, op: LogicOp) -> Self {
        if !self.is_ice_syntax() || !rhs.is_ice_syntax() {
            return Self::NotIce;
        }
        match self {
            Self::Known(a) => {
                let decided = (a != 0) == (op == LogicOp::Or);
                if decided {
                    Self::Known((a != 0) as i64)
                } else {
                    match rhs {
                        Self::Known(b) => Self::Known((b != 0) as i64),
                        other => other,
                    }
                }
            }
            other => other,
        }
    }

    fn cond(self, then: Self, els: Self) -> Self {
        if !self.is_ice_syntax() || !then.is_ice_syntax() || !els.is_ice_syntax() {
            return Self::NotIce;
        }
        match self {
            Self::Known(c) => {
                if c != 0 {
                    then
                } else {
                    els
                }
            }
            other => other,
        }
    }

    // A comma operator may appear only where it is never evaluated (N3220 6.6p3).
    fn comma(lhs: ConstVoid, rhs: Self) -> Self {
        if matches!(lhs, ConstVoid::Valid) && rhs.is_ice_syntax() {
            Self::UntakenOnly
        } else {
            Self::NotIce
        }
    }
}

fn exact_int(r: i128, ty: IntTy, span: &Span) -> ConstVal {
    if ty.wrap().apply(r as i64) as i128 == r {
        ConstVal::Known(r as i64)
    } else {
        ConstVal::Ub(span.clone().into_error(anyhow!(
            "integer overflow in constant expression of type `{ty}`"
        )))
    }
}

// ----- expression output sink: emit checked IR or fold/type without IR -----

// Abstracts checked-node construction so runtime expressions (`Emit`) and
// non-lowered expressions (`DryRun`: array bounds, `case` labels) share one
// C type-checking implementation without emitting throwaway IR or allowing
// prototype-only parameters into `checked::Place`.
trait ExprSink {
    type Place;
    type Val;
    type Void;

    fn val_ty(val: &Self::Val) -> ScalarTy;
    fn val_span(val: &Self::Val) -> &Span;
    fn with_span(val: Self::Val, span: Span) -> Self::Val;

    fn place_local(obj: ObjId) -> Self::Place;
    fn place_proto_param() -> Self::Place;
    fn place_deref(ptr: Self::Val) -> Self::Place;
    fn discard_void_deref(place: Self::Place, span: Span) -> Self::Void;

    fn int_lit(value: i64, ty: IntTy, span: Span) -> Self::Val;
    fn load(place: Self::Place, ty: ScalarTy, span: Span) -> Self::Val;
    fn addr_of(place: Self::Place, span: Span) -> Self::Val;
    fn array_decay(place: Self::Place, span: Span) -> Self::Val;
    fn convert(expr: Self::Val, to: ScalarTy, span: Span) -> Self::Val;
    fn int_un(op: IntUnOp, expr: Self::Val, span: Span) -> Self::Val;
    fn log_not(expr: Self::Val, span: Span) -> Self::Val;
    fn int_bin(op: IBinOp, lhs: Self::Val, rhs: Self::Val, span: Span) -> Self::Val;
    fn cmp(pred: IPred, lhs: Self::Val, rhs: Self::Val, span: Span) -> Self::Val;
    fn logic(op: LogicOp, lhs: Self::Val, rhs: Self::Val, span: Span) -> Self::Val;
    fn ptr_step(
        ptr: Self::Val,
        index: Self::Val,
        dir: PtrStepDir,
        elem_size: i64,
        index_first: bool,
        span: Span,
    ) -> Self::Val;
    fn ptr_diff(lhs: Self::Val, rhs: Self::Val, elem_size: i64, span: Span) -> Self::Val;
    fn assign(lhs: Self::Place, rhs: Self::Val, span: Span) -> Self::Val;
    fn int_update(
        lhs: Self::Place,
        place_ty: IntTy,
        op: IBinOp,
        comp_ty: IntTy,
        rhs: Self::Val,
        yield_val: UpdateYield,
        span: Span,
    ) -> Self::Val;
    fn ptr_update(
        lhs: Self::Place,
        dir: PtrStepDir,
        elem_size: i64,
        index: Self::Val,
        yield_val: UpdateYield,
        span: Span,
    ) -> Self::Val;
    fn comma(lhs: Self::Void, rhs: Self::Val, span: Span) -> Self::Val;
    fn cond(cond: Self::Val, then: Self::Val, els: Self::Val, span: Span) -> Self::Val;
    fn call_val(callee: FuncId, args: Vec<Self::Val>, ret: ScalarTy, span: Span) -> Self::Val;

    fn void_discard(val: Self::Val, span: Span) -> Self::Void;
    fn void_cast(inner: Self::Void, span: Span) -> Self::Void;
    fn void_call(callee: FuncId, args: Vec<Self::Val>, span: Span) -> Self::Void;
    fn void_comma(lhs: Self::Void, rhs: Self::Void, span: Span) -> Self::Void;
    fn void_cond(cond: Self::Val, then: Self::Void, els: Self::Void, span: Span) -> Self::Void;
}

struct Emit;

impl ExprSink for Emit {
    type Place = Place;
    type Val = ValExpr;
    type Void = VoidExpr;

    fn val_ty(val: &ValExpr) -> ScalarTy {
        val.ty()
    }

    fn val_span(val: &ValExpr) -> &Span {
        val.span()
    }

    fn with_span(val: ValExpr, span: Span) -> ValExpr {
        val.with_span(span)
    }

    fn place_local(obj: ObjId) -> Place {
        Place::local(obj)
    }

    fn place_proto_param() -> Place {
        unreachable!("prototype parameters are out of scope in function bodies")
    }

    fn place_deref(ptr: ValExpr) -> Place {
        Place::deref(ptr)
    }

    fn discard_void_deref(place: Place, span: Span) -> VoidExpr {
        VoidExpr::discard(place.into_deref_ptr(), span)
    }

    fn int_lit(value: i64, ty: IntTy, span: Span) -> ValExpr {
        ValExpr::int_lit(value, ty, span)
    }

    fn load(place: Place, ty: ScalarTy, span: Span) -> ValExpr {
        ValExpr::load(place, ty, span)
    }

    fn addr_of(place: Place, span: Span) -> ValExpr {
        ValExpr::addr_of(place, span)
    }

    fn array_decay(place: Place, span: Span) -> ValExpr {
        ValExpr::array_decay(place, span)
    }

    fn convert(expr: ValExpr, to: ScalarTy, span: Span) -> ValExpr {
        ValExpr::convert(expr, to, span)
    }

    fn int_un(op: IntUnOp, expr: ValExpr, span: Span) -> ValExpr {
        ValExpr::int_un(op, expr, span)
    }

    fn log_not(expr: ValExpr, span: Span) -> ValExpr {
        ValExpr::log_not(expr, span)
    }

    fn int_bin(op: IBinOp, lhs: ValExpr, rhs: ValExpr, span: Span) -> ValExpr {
        ValExpr::int_bin(op, lhs, rhs, span)
    }

    fn cmp(pred: IPred, lhs: ValExpr, rhs: ValExpr, span: Span) -> ValExpr {
        ValExpr::cmp(pred, lhs, rhs, span)
    }

    fn logic(op: LogicOp, lhs: ValExpr, rhs: ValExpr, span: Span) -> ValExpr {
        ValExpr::logic(op, lhs, rhs, span)
    }

    fn ptr_step(
        ptr: ValExpr,
        index: ValExpr,
        dir: PtrStepDir,
        elem_size: i64,
        index_first: bool,
        span: Span,
    ) -> ValExpr {
        ValExpr::ptr_step(ptr, index, dir, elem_size, index_first, span)
    }

    fn ptr_diff(lhs: ValExpr, rhs: ValExpr, elem_size: i64, span: Span) -> ValExpr {
        ValExpr::ptr_diff(lhs, rhs, elem_size, span)
    }

    fn assign(lhs: Place, rhs: ValExpr, span: Span) -> ValExpr {
        ValExpr::assign(lhs, rhs, span)
    }

    fn int_update(
        lhs: Place,
        place_ty: IntTy,
        op: IBinOp,
        comp_ty: IntTy,
        rhs: ValExpr,
        yield_val: UpdateYield,
        span: Span,
    ) -> ValExpr {
        ValExpr::int_update(lhs, place_ty, op, comp_ty, rhs, yield_val, span)
    }

    fn ptr_update(
        lhs: Place,
        dir: PtrStepDir,
        elem_size: i64,
        index: ValExpr,
        yield_val: UpdateYield,
        span: Span,
    ) -> ValExpr {
        ValExpr::ptr_update(lhs, dir, elem_size, index, yield_val, span)
    }

    fn comma(lhs: VoidExpr, rhs: ValExpr, span: Span) -> ValExpr {
        ValExpr::comma(lhs, rhs, span)
    }

    fn cond(cond: ValExpr, then: ValExpr, els: ValExpr, span: Span) -> ValExpr {
        ValExpr::cond(cond, then, els, span)
    }

    fn call_val(callee: FuncId, args: Vec<ValExpr>, ret: ScalarTy, span: Span) -> ValExpr {
        ValExpr::call(callee, args, ret, span)
    }

    fn void_discard(val: ValExpr, span: Span) -> VoidExpr {
        VoidExpr::discard(val, span)
    }

    fn void_cast(inner: VoidExpr, span: Span) -> VoidExpr {
        VoidExpr::cast(inner, span)
    }

    fn void_call(callee: FuncId, args: Vec<ValExpr>, span: Span) -> VoidExpr {
        VoidExpr::call(callee, args, span)
    }

    fn void_comma(lhs: VoidExpr, rhs: VoidExpr, span: Span) -> VoidExpr {
        VoidExpr::comma(lhs, rhs, span)
    }

    fn void_cond(cond: ValExpr, then: VoidExpr, els: VoidExpr, span: Span) -> VoidExpr {
        VoidExpr::cond(cond, then, els, span)
    }
}

struct DryVal {
    ty: ScalarTy,
    span: Span,
}

struct DryRun;

impl ExprSink for DryRun {
    type Place = ();
    type Val = DryVal;
    type Void = ();

    fn val_ty(val: &DryVal) -> ScalarTy {
        val.ty
    }

    fn val_span(val: &DryVal) -> &Span {
        &val.span
    }

    fn with_span(mut val: DryVal, span: Span) -> DryVal {
        val.span = span;
        val
    }

    fn place_local(_obj: ObjId) {}
    fn place_proto_param() {}
    fn place_deref(_ptr: DryVal) {}
    fn discard_void_deref(_place: (), _span: Span) {}

    fn int_lit(_value: i64, ty: IntTy, span: Span) -> DryVal {
        DryVal { ty: ScalarTy::Int(ty), span }
    }

    fn load(_place: (), ty: ScalarTy, span: Span) -> DryVal {
        DryVal { ty, span }
    }

    fn addr_of(_place: (), span: Span) -> DryVal {
        DryVal { ty: ScalarTy::Ptr, span }
    }

    fn array_decay(_place: (), span: Span) -> DryVal {
        DryVal { ty: ScalarTy::Ptr, span }
    }

    fn convert(_expr: DryVal, to: ScalarTy, span: Span) -> DryVal {
        DryVal { ty: to, span }
    }

    fn int_un(_op: IntUnOp, expr: DryVal, span: Span) -> DryVal {
        DryVal { ty: expr.ty, span }
    }

    fn log_not(_expr: DryVal, span: Span) -> DryVal {
        DryVal { ty: ScalarTy::Int(IntTy::Int), span }
    }

    fn int_bin(_op: IBinOp, lhs: DryVal, _rhs: DryVal, span: Span) -> DryVal {
        DryVal { ty: lhs.ty, span }
    }

    fn cmp(_pred: IPred, _lhs: DryVal, _rhs: DryVal, span: Span) -> DryVal {
        DryVal { ty: ScalarTy::Int(IntTy::Int), span }
    }

    fn logic(_op: LogicOp, _lhs: DryVal, _rhs: DryVal, span: Span) -> DryVal {
        DryVal { ty: ScalarTy::Int(IntTy::Int), span }
    }

    fn ptr_step(
        _ptr: DryVal,
        _index: DryVal,
        _dir: PtrStepDir,
        _elem_size: i64,
        _index_first: bool,
        span: Span,
    ) -> DryVal {
        DryVal { ty: ScalarTy::Ptr, span }
    }

    fn ptr_diff(_lhs: DryVal, _rhs: DryVal, _elem_size: i64, span: Span) -> DryVal {
        DryVal { ty: ScalarTy::Int(PTRDIFF), span }
    }

    fn assign(_lhs: (), rhs: DryVal, span: Span) -> DryVal {
        DryVal { ty: rhs.ty, span }
    }

    fn int_update(
        _lhs: (),
        place_ty: IntTy,
        _op: IBinOp,
        _comp_ty: IntTy,
        _rhs: DryVal,
        _yield_val: UpdateYield,
        span: Span,
    ) -> DryVal {
        DryVal { ty: ScalarTy::Int(place_ty), span }
    }

    fn ptr_update(
        _lhs: (),
        _dir: PtrStepDir,
        _elem_size: i64,
        _index: DryVal,
        _yield_val: UpdateYield,
        span: Span,
    ) -> DryVal {
        DryVal { ty: ScalarTy::Ptr, span }
    }

    fn comma(_lhs: (), rhs: DryVal, span: Span) -> DryVal {
        DryVal { ty: rhs.ty, span }
    }

    fn cond(_cond: DryVal, then: DryVal, _els: DryVal, span: Span) -> DryVal {
        DryVal { ty: then.ty, span }
    }

    fn call_val(_callee: FuncId, _args: Vec<DryVal>, ret: ScalarTy, span: Span) -> DryVal {
        DryVal { ty: ret, span }
    }

    fn void_discard(_val: DryVal, _span: Span) {}
    fn void_cast(_inner: (), _span: Span) {}
    fn void_call(_callee: FuncId, _args: Vec<DryVal>, _span: Span) {}
    fn void_comma(_lhs: (), _rhs: (), _span: Span) {}
    fn void_cond(_cond: DryVal, _then: (), _els: (), _span: Span) {}
}

// ----- sema working values: each type fact stored once ---------------------

// Extra C-level pointer metadata not carried by `ScalarTy::Ptr`: the pointee
// `CType` and whether this value is `(void *) 0` (N3220 6.3.2.3p3).
struct PtrMeta {
    pointee: CType,
    is_void_ptr_npc: bool,
    // `nullptr` rides the `void *` NPC path (pointee `void`) but keeps this
    // flag: `nullptr_t` converts like a null pointer constant, yet is not a
    // pointer type, so arithmetic, ordered comparison, dereference, and
    // conversion to a non-`bool` integer type all reject it.
    is_nullptr: bool,
}

enum ValTy<'a> {
    Int(IntTy),
    Ptr(&'a CType),
}

// A checked scalar value paired only with pointer-pointee metadata (present iff
// `S::val_ty(&val) == ScalarTy::Ptr`); integer types live solely in `val`.
struct CheckedVal<S: ExprSink> {
    val: S::Val,
    ptr: Option<PtrMeta>,
    // top-level qualifiers of this value's type (a cast may produce them;
    // lvalue conversion drops them, so ordinary loads have none)
    quals: Quals,
    const_val: ConstVal,
}

impl<S: ExprSink> CheckedVal<S> {
    fn int(val: S::Val, const_val: ConstVal) -> Self {
        debug_assert!(S::val_ty(&val).int().is_some());
        Self { val, ptr: None, quals: Quals::NONE, const_val }
    }

    fn ptr(val: S::Val, pointee: CType, is_void_ptr_npc: bool) -> Self {
        debug_assert_eq!(S::val_ty(&val), ScalarTy::Ptr);
        debug_assert!(!is_void_ptr_npc || pointee == CType::Void);
        Self {
            val,
            ptr: Some(PtrMeta { pointee, is_void_ptr_npc, is_nullptr: false }),
            quals: Quals::NONE,
            const_val: ConstVal::NotIce,
        }
    }

    // The `nullptr` constant: a known zero, so `!nullptr` folds as an integer
    // constant expression (6.6) while `nullptr` itself stays pointer-typed and
    // fails every integer-typed ICE context on its type.
    fn nullptr(val: S::Val) -> Self {
        debug_assert_eq!(S::val_ty(&val), ScalarTy::Ptr);
        Self {
            val,
            ptr: Some(PtrMeta { pointee: CType::Void, is_void_ptr_npc: false, is_nullptr: true }),
            quals: Quals::NONE,
            const_val: ConstVal::Known(0),
        }
    }

    fn from_scalar(val: S::Val, ty: CType, const_val: ConstVal) -> Self {
        let quals = ty.quals();
        match ty.without_top_quals() {
            CType::Int(_) => Self { val, ptr: None, quals, const_val },
            CType::Ptr(pointee) => Self {
                val,
                ptr: Some(PtrMeta { pointee: *pointee, is_void_ptr_npc: false, is_nullptr: false }),
                quals,
                const_val,
            },
            other => unreachable!("from_scalar takes a scalar type, not `{other}`"),
        }
    }

    fn with_void_ptr_npc(mut self, npc: bool) -> Self {
        if let Some(meta) = &mut self.ptr {
            meta.is_void_ptr_npc = npc;
        }
        self
    }

    fn scalar_ty(&self) -> ScalarTy {
        S::val_ty(&self.val)
    }

    fn span(&self) -> &Span {
        S::val_span(&self.val)
    }

    fn val_ty(&self) -> ValTy<'_> {
        match (self.scalar_ty(), &self.ptr) {
            (ScalarTy::Int(i), None) => ValTy::Int(i),
            (ScalarTy::Ptr, Some(p)) => ValTy::Ptr(&p.pointee),
            _ => unreachable!("CheckedVal pointer metadata matches ScalarTy"),
        }
    }

    fn to_ctype(&self) -> CType {
        if self.is_nullptr() {
            return CType::Nullptr;
        }
        let base = match self.val_ty() {
            ValTy::Int(i) => CType::Int(i),
            ValTy::Ptr(p) => CType::Ptr(Box::new(p.clone())),
        };
        CType::qualified(self.quals, base)
    }

    fn is_nullptr(&self) -> bool {
        matches!(&self.ptr, Some(p) if p.is_nullptr)
    }

    fn is_void_ptr(&self) -> bool {
        matches!(&self.ptr, Some(p) if *p.pointee.unqual_top() == CType::Void)
    }

    /// A null pointer constant (N3220 6.3.2.3p3, 6.4.4.6): an integer
    /// constant expression with value 0, one cast to `void *`, or `nullptr`.
    fn is_npc(&self) -> bool {
        matches!(&self.ptr, Some(p) if p.is_void_ptr_npc || p.is_nullptr)
            || (self.scalar_ty().int().is_some() && self.const_val.is_zero())
    }

    fn into_ptr(self) -> std::result::Result<(S::Val, CType), CType> {
        match self.ptr {
            Some(p) => Ok((self.val, p.pointee)),
            None => Err(self.to_ctype()),
        }
    }
}

// Type of an lvalue before lvalue conversion or array decay (N3220 6.3.2.1).
enum PlaceTy {
    Scalar(CType),
    Array { elem: Box<CType>, len: Option<u64> },
    Void,
}

impl PlaceTy {
    fn from_object(ty: &CType) -> Self {
        match ty.unqual_top() {
            CType::Array(elem, len) => Self::Array { elem: elem.clone(), len: *len },
            CType::Void => Self::Void,
            _ => Self::Scalar(ty.clone()),
        }
    }

    fn from_pointee(ty: CType) -> Self {
        match ty.unqual_top() {
            CType::Void => Self::Void,
            CType::Array(elem, len) => Self::Array { elem: elem.clone(), len: *len },
            CType::Int(_) | CType::Ptr(_) => Self::Scalar(ty),
            CType::Float | CType::Double | CType::Func(_) | CType::Nullptr => {
                unreachable!("validated pointers only point to void, arrays, or supported scalars")
            }
            CType::Qual(..) => unreachable!("unqual_top peels the wrapper"),
        }
    }

    fn into_ctype(self) -> CType {
        match self {
            Self::Scalar(s) => s,
            Self::Array { elem, len } => CType::Array(elem, len),
            Self::Void => CType::Void,
        }
    }
}

struct CheckedPlace<S: ExprSink> {
    place: S::Place,
    ty: PlaceTy,
    span: Span,
    // the named object this place designates was declared `register`
    // (6.7.2p5): its address may not be taken, and a `register` array
    // may not decay (6.3.2.1p3). Dereferenced places are never register.
    register: bool,
}

struct CheckedVoid<S: ExprSink> {
    expr: S::Void,
    const_void: ConstVoid,
}

enum CheckedOptVal<S: ExprSink> {
    Val(CheckedVal<S>),
    Void(CheckedVoid<S>),
}

enum ExtItem {
    Func(FuncHeader, Span),
    Obj(InitDeclarator),
}

enum CastTarget {
    Void,
    Scalar(CType),
}

struct ProtoParam {
    decl: DeclId,
    ty: ScalarTy,
}

pub struct Sema {
    info: ProgramInfo,
    scopes: OrdinaryScopes,
    // External-linkage function entities across the translation unit
    // (N3220 6.2.2p5, 6.2.7p2): every declaration of a name denotes one
    // `FuncId`, even across disjoint block scopes.
    extern_funcs: HashMap<String, FuncId>,
    // Enclosing loops and switches for the statement being checked, innermost
    // last; resolves `break`, `continue`, `case`, and `default`.
    cf: Vec<CfEntry>,
    next_loop: usize,
    next_switch: usize,
    // Label name space for the current function (6.2.1p3, 6.2.3), gathered
    // before the body walk so forward `goto`s resolve.
    labels: HashMap<String, LabelId>,
    // Qualified object and prototype-parameter types (6.7.4), kept beside
    // the erased types in `info` so the checked program never carries them.
    qual_objs: HashMap<ObjId, CType>,
    qual_decls: HashMap<DeclId, CType>,
    // The qualified composite type of each known function entity (6.2.7p4).
    qual_funcs: HashMap<FuncId, QFuncTy>,
    // Objects and prototype parameters declared `register` (6.7.2): the
    // fact is per declaration, so a definition's own `register` parameters
    // are recorded here when promoted to objects (6.9.2p6).
    register_objs: HashSet<ObjId>,
    register_decls: HashSet<DeclId>,
}

impl Default for Sema {
    fn default() -> Self {
        Self {
            info: ProgramInfo::default(),
            scopes: OrdinaryScopes::new(),
            extern_funcs: HashMap::new(),
            cf: Vec::new(),
            next_loop: 0,
            next_switch: 0,
            labels: HashMap::new(),
            qual_objs: HashMap::new(),
            qual_decls: HashMap::new(),
            qual_funcs: HashMap::new(),
            register_objs: HashSet::new(),
            register_decls: HashSet::new(),
        }
    }
}

impl Sema {
    pub fn new() -> Self {
        Self::default()
    }

    // N3220 6.2.7p4: each body sees the composite of declarations visible
    // at that point, not declarations later in the translation unit.
    pub fn analyze(mut self, unit: TranslationUnit) -> Result<Program> {
        let mut funcs = Vec::new();
        for decl in unit.decls {
            let span = decl.span;
            match decl.kind {
                ExtDeclKind::StaticAssert { expr, message } => {
                    self.check_static_assert(expr, message, &span)?;
                }
                ExtDeclKind::Decl(items) => {
                    for item in items {
                        // Function declarators are validated in `declare_func`;
                        // objects are validated here, at file scope.
                        if !matches!(item.ty.derived.first(), Some(Derived::Func { .. })) {
                            check_storage_class(item.storage, StorageCtx::File, false, &item.span)?;
                        }
                        match split_func_declarator(item)? {
                            ExtItem::Func(header, header_span) => {
                                self.declare_func(header, false, true, &header_span)?;
                            }
                            ExtItem::Obj(item) => {
                                return Err(item.span.into_error(anyhow!(
                                    "file-scope variable declarations are not yet supported (TBD)"
                                )));
                            }
                        }
                    }
                }
                ExtDeclKind::FuncDef { header, body } => {
                    let (id, visible_ty, proto_params) =
                        self.declare_func(header, true, true, &span)?;
                    let (params, checked_body, body_span) =
                        self.check_func_body(id, visible_ty.ret.as_ref(), &proto_params, body)?;
                    funcs.push(checked::Function::new(id, params, checked_body, body_span));
                }
            }
        }
        Ok(Program::new(self.info, funcs))
    }

    fn in_scope<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.scopes.push();
        let res = f(self);
        self.scopes.pop();
        res
    }

    fn next_loop_id(&mut self) -> LoopId {
        let id = LoopId::from_index(self.next_loop);
        self.next_loop += 1;
        id
    }

    fn next_switch_id(&mut self) -> SwitchId {
        let id = SwitchId::from_index(self.next_switch);
        self.next_switch += 1;
        id
    }

    fn check_func_body(
        &mut self,
        func: FuncId,
        ret: Option<&CType>,
        proto_params: &[ProtoParam],
        body: Stmt,
    ) -> Result<(Vec<checked::Param>, Vec<checked::Stmt>, Span)> {
        // Parameters share the body's outermost scope (6.2.1p4), so its items
        // are checked in this scope rather than entering another.
        self.in_scope(|this| {
            let params = this.promote_def_params(func, proto_params);
            this.cf.clear();
            this.next_loop = 0;
            this.next_switch = 0;
            this.labels.clear();
            this.collect_labels(&body, func)?;
            let body_span = body.span;
            let StmtKind::Compound(stmts) = body.kind else {
                unreachable!("a function body is a compound statement");
            };
            let mut checked = Vec::with_capacity(stmts.len());
            for stmt in stmts {
                checked.push(this.check_stmt(stmt, func, ret)?);
            }
            Ok((params, checked, body_span))
        })
    }

    // ----- signature collection & type resolution --------------------------

    // Single owner for function declarations and definitions at both file and
    // block scope (N3220 6.2.2p5, 6.2.7p2, 6.2.7p4, 6.9.2).
    //
    // Returns `(func_id, visible_ty, proto_params)`:
    // - `visible_ty` is the composite of this declaration with any visible
    //   prior declaration of the same entity (6.2.7p4); its return type
    //   governs `return` in a definition (6.8.6.4p3) and its signature governs
    //   calls in the declaring scope.
    // - `proto_params` keep each parameter's own declared (adjusted) type
    //   because parameters have no linkage (6.2.2p6).
    fn declare_func(
        &mut self,
        header: FuncHeader,
        defined: bool,
        file_scope: bool,
        span: &Span,
    ) -> Result<(FuncId, QFuncTy, Vec<ProtoParam>)> {
        check_storage_class(
            header.storage,
            if file_scope {
                StorageCtx::File
            } else {
                StorageCtx::Block
            },
            true,
            span,
        )?;
        let ret = self.resolve_type(header.ret, span)?;
        if matches!(ret.unqual_top(), CType::Array(..)) {
            return Err(span.clone().into_error(anyhow!(
                "`{}` declared as a function returning an array",
                header.name
            )));
        }
        if matches!(ret.unqual_top(), CType::Func(_)) {
            return Err(span.clone().into_error(anyhow!(
                "`{}` declared as a function returning a function",
                header.name
            )));
        }
        let (param_tys, proto_params) = self.resolve_func_params(header.params)?;
        check_function_pointer(&ret, span)?;
        let ret_scalar = resolve_return_type(ret, span)?;
        let ty = QFuncTy { ret: ret_scalar, params: param_tys, varargs: header.varargs };

        let name = header.name;
        // 5.1.2.3.2 constrains the definition; gcc accepts a mismatched
        // declaration alone, and a later definition must agree with it anyway
        if name == "main" && defined {
            check_main_signature(&erase_func_ty(&ty), header.varargs, span)?;
        }
        if matches!(
            self.scopes.lookup_current(&name),
            Some(ScopeEntry::Obj(_) | ScopeEntry::ProtoParam(_))
        ) {
            return Err(span
                .clone()
                .into_error(anyhow!("conflicting declaration of `{name}`")));
        }

        let (func_id, visible_ty) = match self.extern_funcs.get(&name).copied() {
            None => {
                let (_, func_id) =
                    self.info
                        .insert_func(name.clone(), erase_func_ty(&ty), defined, span.clone());
                self.extern_funcs.insert(name.clone(), func_id);
                self.qual_funcs.insert(func_id, ty.clone());
                (func_id, ty)
            }
            Some(func_id) => {
                let prev = self.qual_funcs[&func_id].clone();
                let Some(entity_comp) = prev.composite(&ty) else {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("conflicting declaration of `{name}`")));
                };
                self.qual_funcs.insert(func_id, entity_comp.clone());
                let prev = self.info.func_mut(func_id);
                prev.set_ty(erase_func_ty(&entity_comp));
                if defined {
                    if prev.defined() {
                        return Err(span.clone().into_error(anyhow!("redefinition of `{name}`")));
                    }
                    prev.mark_defined();
                }
                // Composite only with a lexically visible prior declaration of
                // the same function (6.2.7p4).
                let visible_ty = match self.scopes.lookup(&name) {
                    Some(ScopeEntry::Func { id, ty: prev_vis }) if *id == func_id => prev_vis
                        .composite(&ty)
                        .expect("visible declaration is compatible with entity composite"),
                    _ => ty,
                };
                (func_id, visible_ty)
            }
        };
        self.scopes.bind_func(name, func_id, visible_ty.clone());
        Ok((func_id, visible_ty, proto_params))
    }

    // Promote the definition's prototype parameters into storage-bearing
    // parameters and bind named ones in the outermost scope (6.2.1p4, 6.9.2p6).
    fn promote_def_params(
        &mut self,
        func: FuncId,
        proto_params: &[ProtoParam],
    ) -> Vec<checked::Param> {
        let mut params = Vec::with_capacity(proto_params.len());
        for (index, p) in proto_params.iter().enumerate() {
            let obj = self.info.promote_param(p.decl, func, index);
            if self.register_decls.contains(&p.decl) {
                self.register_objs.insert(obj);
            }
            self.qual_objs.insert(obj, self.qual_decls[&p.decl].clone());
            if let Some(name) = self.info.objs()[obj].name() {
                self.scopes.bind(name.to_owned(), ScopeEntry::Obj(obj));
            }
            params.push(checked::Param::new(obj, p.ty));
        }
        params
    }

    // N3220 6.7.6: construct a `CType` from parsed specifiers and derivations.
    // Callers impose context-specific constraints (complete object, scalar,
    // return type, cast target) through the typed validators below.
    fn resolve_type(&mut self, parsed: ParsedType, span: &Span) -> Result<CType> {
        let mut ty = parsed.base;
        for d in parsed.derived.into_iter().rev() {
            ty = match d {
                Derived::Ptr(quals) => CType::qualified(quals, CType::Ptr(Box::new(ty))),
                Derived::Array(dim) => self.array_of(ty, dim)?,
                Derived::Func { params, varargs, span } => {
                    if matches!(ty.unqual_top(), CType::Array(..) | CType::Func(_)) {
                        return Err(
                            span.into_error(anyhow!("function returning an array or function"))
                        );
                    }
                    let (param_tys, _) = self.resolve_func_params(params)?;
                    CType::Func(Box::new(FuncTy { ret: ty, params: param_tys, varargs }))
                }
            };
        }
        check_restrict(&ty, span)?;
        Ok(ty)
    }

    // Validate a local object declaration's type once into its qualified
    // sema type and the complete erased `ObjectTy` for the checked program
    // (N3220 6.7p7).
    fn resolve_complete_object(
        &mut self,
        parsed: ParsedType,
        name: &str,
        span: &Span,
    ) -> Result<(CType, ObjectTy)> {
        let ty = self.resolve_type(parsed, span)?;
        check_function_pointer(&ty, span)?;
        match ty.unqual_top().clone() {
            CType::Array(_, None) => Err(span
                .clone()
                .into_error(anyhow!("array size missing in `{name}`"))),
            CType::Void => Err(span
                .clone()
                .into_error(anyhow!("variable `{name}` declared `void`"))),
            CType::Array(elem, Some(len)) => {
                if !supported_object(&elem) {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("`{ty}` locals are not yet supported (TBD)")));
                }
                let Some(layout) = ty.layout() else {
                    unreachable!("array_of validates complete element layout");
                };
                Ok((
                    ty,
                    ObjectTy::Array { elem: Box::new(elem.erase_quals()), len, layout },
                ))
            }
            _ => match into_supported_scalar(ty.clone()) {
                Ok(scalar) => Ok((ty, ObjectTy::Scalar(erase_scalar(&scalar)))),
                Err(ty) => Err(span
                    .clone()
                    .into_error(anyhow!("`{ty}` locals are not yet supported (TBD)"))),
            },
        }
    }

    fn array_of(&mut self, elem: CType, dim: ArrayDim) -> Result<CType> {
        let span = dim.span;
        let err = |msg: &str| span.clone().into_error(anyhow!("{msg}"));
        if *elem.unqual_top() == CType::Void {
            return Err(err("declaration of an array of `void`"));
        }
        let Some(layout) = elem.layout() else {
            return Err(err("array type has incomplete element type"));
        };
        let n = self.array_size(dim.size)?;
        if let Some(n) = n
            && !layout
                .size
                .checked_mul(n)
                .is_some_and(|s| s <= MAX_OBJECT_SIZE)
        {
            return Err(err("size of array is too large"));
        }
        Ok(CType::Array(Box::new(elem), n))
    }

    fn resolve_func_params(
        &mut self,
        params: Vec<ast::Param>,
    ) -> Result<(Vec<CType>, Vec<ProtoParam>)> {
        self.in_scope(|this| {
            let mut param_tys = Vec::with_capacity(params.len());
            let mut proto_params = Vec::with_capacity(params.len());
            for p in params {
                check_storage_class(p.storage, StorageCtx::Param, false, &p.span)?;
                let register = p.storage == Some(StorageClass::Register);
                let raw_ty = this.resolve_type(p.ty, &p.span)?;
                // Parameter adjustment (N3220 6.7.6.3p7–p8).
                let ty = match raw_ty.unqual_top().clone() {
                    CType::Array(elem, _) => CType::Ptr(elem),
                    CType::Func(_) => CType::Ptr(Box::new(raw_ty.clone())),
                    _ => raw_ty.clone(),
                };
                if *ty.unqual_top() == CType::Void {
                    return Err(p.span.into_error(anyhow!("parameter has `void` type")));
                }
                check_function_pointer(&ty, &p.span)?;
                let scalar_cty = match into_supported_scalar(ty.clone()) {
                    Ok(s) => s,
                    Err(ty) => {
                        return Err(p
                            .span
                            .into_error(anyhow!("`{ty}` parameters are not yet supported (TBD)")));
                    }
                };
                let scalar = scalar_ty_of(&scalar_cty);
                // Top-level qualifiers on a parameter do not affect function
                // type compatibility (6.7.7.4p14): the adjusted type used for
                // compatibility and calls drops them, while `scalar_cty`
                // keeps them for the definition's own parameter object.
                let compat_ty = scalar_cty.without_top_quals();
                // One prototype scope per parameter list (6.2.1p4), where a
                // name is declared once (6.7p3). Unnamed parameters still
                // receive an identity and argument slot (6.9.1p6).
                if let Some(ref name) = p.name
                    && this.scopes.lookup_current(name).is_some()
                {
                    return Err(p
                        .span
                        .into_error(anyhow!("redeclaration of parameter `{name}`")));
                }
                let decl =
                    this.info
                        .insert_proto_param(p.name.clone(), erase_scalar(&scalar_cty), p.span);
                if register {
                    this.register_decls.insert(decl);
                }
                this.qual_decls.insert(decl, scalar_cty);
                if let Some(name) = p.name {
                    this.scopes.bind(name, ScopeEntry::ProtoParam(decl));
                }
                param_tys.push(compat_ty);
                proto_params.push(ProtoParam { decl, ty: scalar });
            }
            Ok((param_tys, proto_params))
        })
    }

    // `_Static_assert` (N3220 6.7.12): the expression must be an integer
    // constant expression, folded by a dry run as in `array_size`/`case`.
    fn check_static_assert(
        &mut self,
        expr: Expr,
        message: Option<String>,
        span: &Span,
    ) -> Result<()> {
        let checked = self.check_val::<DryRun>(expr)?;
        if checked.scalar_ty().int().is_none() {
            return Err(span.clone().into_error(anyhow!(
                "expression in static assertion has non-integer type `{}`",
                checked.to_ctype()
            )));
        }
        match checked.const_val.into_ice()? {
            Some(v) if v != 0 => Ok(()),
            Some(_) => Err(span.clone().into_error(anyhow!(
                "{}",
                match &message {
                    Some(msg) => format!("static assertion failed: \"{msg}\""),
                    None => "static assertion failed".to_string(),
                }
            ))),
            None => Err(span.clone().into_error(anyhow!(
                "expression in static assertion is not an integer constant expression"
            ))),
        }
    }

    // N3220 6.7.6.2: an omitted bound is incomplete, not a zero bound.
    fn array_size(&mut self, size: Option<Expr>) -> Result<Option<u64>> {
        let Some(size) = size else {
            return Ok(None);
        };
        let checked = self.check_val::<DryRun>(size)?;
        let span = checked.span().clone();
        let err = |msg: &str| span.clone().into_error(anyhow!("{msg}"));
        let Some(ity) = checked.scalar_ty().int() else {
            return Err(err(&format!(
                "size of array has non-integer type `{}`",
                checked.to_ctype()
            )));
        };
        match checked.const_val.into_ice()? {
            Some(n) if ity.is_signed() && n < 0 => Err(err("size of array is negative")),
            Some(0) => Err(err("zero-length arrays are not yet supported (TBD)")),
            // canonical, so an unsigned size reads back as `u64`
            Some(n) => Ok(Some(n as u64)),
            None => Err(err("array size is not an integer constant expression \
                 (variable-length arrays are TBD)")),
        }
    }

    // ----- label gathering & statements ------------------------------------

    /// Gather every named label in a function body (function scope, not block
    /// scope — 6.2.1p3), assigning each its `LabelId` and diagnosing
    /// redefinitions. Run before the body walk so forward `goto`s resolve.
    fn collect_labels(&mut self, stmt: &Stmt, func: FuncId) -> Result<()> {
        match &stmt.kind {
            StmtKind::Label { kind, body } => {
                if let ast::LabelKind::Named(name) = kind {
                    if self.labels.contains_key(name) {
                        return Err(stmt
                            .span
                            .clone()
                            .into_error(anyhow!("redefinition of label `{name}`")));
                    }
                    let id = self
                        .info
                        .insert_label(name.clone(), func, stmt.span.clone());
                    self.labels.insert(name.clone(), id);
                }
                if let Some(body) = body {
                    self.collect_labels(body, func)?;
                }
                Ok(())
            }
            StmtKind::Compound(stmts) => {
                for s in stmts {
                    self.collect_labels(s, func)?;
                }
                Ok(())
            }
            StmtKind::If { then, els, .. } => {
                self.collect_labels(then, func)?;
                if let Some(els) = els {
                    self.collect_labels(els, func)?;
                }
                Ok(())
            }
            StmtKind::While { body, .. }
            | StmtKind::DoWhile { body, .. }
            | StmtKind::Switch { body, .. } => self.collect_labels(body, func),
            StmtKind::For { init, body, .. } => {
                if let Some(init) = init {
                    self.collect_labels(init, func)?;
                }
                self.collect_labels(body, func)
            }
            _ => Ok(()),
        }
    }

    fn declare_locals(
        &mut self,
        func: FuncId,
        declarators: Vec<InitDeclarator>,
    ) -> Result<Vec<LocalDecl>> {
        let mut out = Vec::with_capacity(declarators.len());
        for item in declarators {
            match split_func_declarator(item)? {
                ExtItem::Func(header, span) => {
                    self.declare_func(header, false, false, &span)?;
                }
                ExtItem::Obj(item) => {
                    out.push(self.declare_local(func, item)?);
                }
            }
        }
        Ok(out)
    }

    fn declare_local(&mut self, func: FuncId, item: InitDeclarator) -> Result<LocalDecl> {
        check_storage_class(item.storage, StorageCtx::Block, false, &item.span)?;
        let register = item.storage == Some(StorageClass::Register);
        let name = item.name;
        let (qual_ty, obj_ty) = self.resolve_complete_object(item.ty, &name, &item.span)?;
        if matches!(obj_ty, ObjectTy::Array { .. }) && item.init.is_some() {
            return Err(item
                .span
                .into_error(anyhow!("array initializers are not yet supported (TBD)")));
        }
        if self.scopes.lookup_current(&name).is_some() {
            return Err(item.span.into_error(anyhow!("redeclaration of `{name}`")));
        }
        // The name enters scope after its declarator and before its initializer
        // (6.2.1p7), so `int x = x;` resolves to this declaration.
        let obj = self
            .info
            .insert_local(func, name.clone(), obj_ty.clone(), item.span.clone());
        if register {
            self.register_objs.insert(obj);
        }
        self.qual_objs.insert(obj, qual_ty.clone());
        self.scopes.bind(name, ScopeEntry::Obj(obj));

        match obj_ty {
            ObjectTy::Array { layout, .. } => Ok(LocalDecl::array(obj, layout, item.span)),
            ObjectTy::Scalar(scalar) => {
                let init = match item.init {
                    Some(init) => {
                        let v = self.check_val::<Emit>(init)?;
                        // initialization converts as assignment does (6.7.10p12)
                        Some(convert_assign(&qual_ty, v)?.val)
                    }
                    None => None,
                };
                Ok(LocalDecl::scalar(obj, scalar.scalar_ty(), init, item.span))
            }
        }
    }

    fn current_switch_mut(&mut self) -> Option<&mut SwitchAcc> {
        self.cf.iter_mut().rev().find_map(|entry| match entry {
            CfEntry::Switch(acc) => Some(acc),
            CfEntry::Loop(_) => None,
        })
    }

    fn check_label(&mut self, kind: ast::LabelKind, span: &Span) -> Result<LabelKind> {
        match kind {
            ast::LabelKind::Case(value) => {
                let Some(switch_ty) = self.current_switch_mut().map(|acc| acc.ty) else {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("`case` label not within a switch")));
                };
                // The label converts to the promoted controlling type, the
                // type it dispatches in (6.8.4.2p5), and must be an integer
                // constant expression (p3).
                let checked = self.check_val::<DryRun>(value)?;
                let span = checked.span().clone();
                if checked.scalar_ty().int().is_none() {
                    return Err(span
                        .into_error(anyhow!("case label is not an integer constant expression")));
                }
                let from_ty = checked.scalar_ty();
                let converted = checked.const_val.convert(from_ty, ScalarTy::Int(switch_ty));
                let Some(v) = converted.into_ice()? else {
                    return Err(span
                        .into_error(anyhow!("case label is not an integer constant expression")));
                };
                let acc = self.current_switch_mut().unwrap();
                // labels are distinct after that conversion (p3)
                if !acc.values.insert(v) {
                    return Err(span.into_error(anyhow!("duplicate case value `{v}`")));
                }
                Ok(LabelKind::Case(v))
            }
            ast::LabelKind::Default => {
                let Some(acc) = self.current_switch_mut() else {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("`default` label not within a switch")));
                };
                if acc.has_default {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("multiple `default` labels in one switch")));
                }
                acc.has_default = true;
                Ok(LabelKind::Default)
            }
            ast::LabelKind::Named(name) => Ok(LabelKind::Named(self.labels[&name])),
        }
    }

    fn check_stmt(
        &mut self,
        stmt: Stmt,
        func: FuncId,
        ret: Option<&CType>,
    ) -> Result<checked::Stmt> {
        let span = stmt.span;
        match stmt.kind {
            StmtKind::Compound(stmts) => {
                // a block opens a scope; its declarations vanish at the `}`
                let checked = self.in_scope(|this| {
                    stmts
                        .into_iter()
                        .map(|s| this.check_stmt(s, func, ret))
                        .collect::<Result<Vec<_>>>()
                })?;
                Ok(checked::Stmt::compound(checked, span))
            }
            StmtKind::StaticAssert { expr, message } => {
                self.check_static_assert(expr, message, &span)?;
                Ok(checked::Stmt::empty(span))
            }
            StmtKind::Decl(decls) => {
                let locals = self.declare_locals(func, decls)?;
                if locals.is_empty() {
                    Ok(checked::Stmt::empty(span))
                } else {
                    Ok(checked::Stmt::decls(locals, span))
                }
            }
            StmtKind::Expr(expr) => Ok(checked::Stmt::expr(
                self.check_void::<Emit>(expr)?.expr,
                span,
            )),
            StmtKind::If { cond, then, els } => {
                let cond = self.check_val::<Emit>(cond)?.val;
                let then = self.check_stmt(*then, func, ret)?;
                let els = match els {
                    Some(e) => Some(self.check_stmt(*e, func, ret)?),
                    None => None,
                };
                Ok(checked::Stmt::if_(cond, then, els, span))
            }
            StmtKind::While { cond, body } => {
                let id = self.next_loop_id();
                let cond = self.check_val::<Emit>(cond)?.val;
                let body = self.check_loop_body(id, *body, func, ret)?;
                Ok(checked::Stmt::while_(id, cond, body, span))
            }
            StmtKind::DoWhile { body, cond } => {
                let id = self.next_loop_id();
                // Body first (it always runs once), then the controlling
                // expression, which lives in the enclosing scope.
                let body = self.check_loop_body(id, *body, func, ret)?;
                let cond = self.check_val::<Emit>(cond)?.val;
                Ok(checked::Stmt::do_while(id, body, cond, span))
            }
            StmtKind::For { init, cond, step, body } => {
                self.check_for(init, cond, step, *body, func, ret, span)
            }
            StmtKind::Switch { disc, body } => self.check_switch(disc, *body, func, ret, span),
            StmtKind::Break => {
                let target = match self.cf.last() {
                    Some(CfEntry::Loop(id)) => BreakTarget::Loop(*id),
                    Some(CfEntry::Switch(sw)) => BreakTarget::Switch(sw.id),
                    None => {
                        return Err(
                            span.into_error(anyhow!("`break` is not inside a loop or switch"))
                        );
                    }
                };
                Ok(checked::Stmt::break_(target, span))
            }
            StmtKind::Continue => {
                let Some(target) = self.cf.iter().rev().find_map(|e| match e {
                    CfEntry::Loop(id) => Some(*id),
                    CfEntry::Switch(_) => None,
                }) else {
                    return Err(span.into_error(anyhow!("`continue` is not inside a loop")));
                };
                Ok(checked::Stmt::continue_(target, span))
            }
            StmtKind::Goto { label } => {
                let Some(&id) = self.labels.get(&label) else {
                    return Err(span.into_error(anyhow!("use of undeclared label `{label}`")));
                };
                Ok(checked::Stmt::goto(id, span))
            }
            StmtKind::Label { kind, body } => {
                let kind = self.check_label(kind, &span)?;
                let body = match body {
                    Some(b) => Some(self.check_stmt(*b, func, ret)?),
                    None => None,
                };
                Ok(checked::Stmt::label(kind, body, span))
            }
            StmtKind::Return(expr) => self.check_return(expr, ret, span),
            StmtKind::Empty => Ok(checked::Stmt::empty(span)),
        }
    }

    fn check_loop_body(
        &mut self,
        id: LoopId,
        body: Stmt,
        func: FuncId,
        ret: Option<&CType>,
    ) -> Result<checked::Stmt> {
        self.cf.push(CfEntry::Loop(id));
        let res = self.check_stmt(body, func, ret);
        self.cf.pop();
        res
    }

    #[allow(clippy::too_many_arguments)]
    fn check_for(
        &mut self,
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Stmt,
        func: FuncId,
        ret: Option<&CType>,
        span: Span,
    ) -> Result<checked::Stmt> {
        let id = self.next_loop_id();
        // The for clause opens a scope enclosing cond, step, and body
        // (6.8.5.3); the body's own block still nests inside it.
        self.in_scope(|this| {
            let init = match init {
                Some(init) => match init.kind {
                    StmtKind::StaticAssert { expr, message } => {
                        this.check_static_assert(expr, message, &init.span)?;
                        None
                    }
                    StmtKind::Decl(decls) => {
                        let locals = this.declare_locals(func, decls)?;
                        if locals.is_empty() {
                            None
                        } else {
                            Some(ForInit::Decls(locals))
                        }
                    }
                    StmtKind::Expr(expr) => {
                        Some(ForInit::Expr(this.check_void::<Emit>(expr)?.expr))
                    }
                    _ => unreachable!(
                        "parser builds only decl, expr, or static_assert for `for` init"
                    ),
                },
                None => None,
            };
            let cond = match cond {
                Some(c) => Some(this.check_val::<Emit>(c)?.val),
                None => None,
            };
            let step = match step {
                Some(s) => Some(this.check_void::<Emit>(s)?.expr),
                None => None,
            };
            let body = this.check_loop_body(id, body, func, ret)?;
            Ok(checked::Stmt::for_(id, init, cond, step, body, span))
        })
    }

    fn check_switch(
        &mut self,
        disc: Expr,
        body: Stmt,
        func: FuncId,
        ret: Option<&CType>,
        span: Span,
    ) -> Result<checked::Stmt> {
        // The controlling expression must have integer type (6.8.4.2p1);
        // `case`/`default` inside register against this switch.
        let checked = self.check_val::<Emit>(disc)?;
        let Some(ity) = checked.scalar_ty().int() else {
            return Err(checked
                .span()
                .clone()
                .into_error(anyhow!("switch quantity is not an integer")));
        };
        // it undergoes the integer promotions (6.8.4.2p5)
        let promoted = ity.promote();
        let disc = convert_val(checked, CType::Int(promoted)).val;
        let id = self.next_switch_id();
        self.cf.push(CfEntry::Switch(SwitchAcc {
            id,
            ty: promoted,
            values: HashSet::new(),
            has_default: false,
        }));
        let body = self.check_stmt(body, func, ret);
        self.cf.pop();
        Ok(checked::Stmt::switch(id, disc, body?, span))
    }

    fn check_return(
        &mut self,
        expr: Option<Expr>,
        ret: Option<&CType>,
        span: Span,
    ) -> Result<checked::Stmt> {
        match (expr, ret) {
            (Some(expr), None) => {
                // ISO C forbids it outright (6.8.6.4p1); GNU C accepts a `void` operand
                let expr_span = expr.span.clone();
                let msg = match self.check_maybe_void::<Emit>(expr)? {
                    CheckedOptVal::Void(_) => {
                        "`return` of a `void` expression is not yet supported (TBD)"
                    }
                    CheckedOptVal::Val(_) => "`return` with a value in a function returning `void`",
                };
                Err(expr_span.into_error(anyhow!("{msg}")))
            }
            (Some(expr), Some(ret)) => {
                let checked = self.check_val::<Emit>(expr)?;
                // converts to the return type as if by assignment (6.8.6.4p3)
                Ok(checked::Stmt::ret(
                    Some(convert_assign(ret, checked)?.val),
                    span,
                ))
            }
            (None, None) => Ok(checked::Stmt::ret(None, span)),
            (None, Some(ret)) => Err(span.into_error(anyhow!(
                "`return;` with no value in a function returning `{ret}`",
            ))),
        }
    }

    // ----- expressions & value categories ----------------------------------

    /// Check an expression whose scalar value is used (N3220 6.3.2.2).
    fn check_val<S: ExprSink>(&mut self, expr: Expr) -> Result<CheckedVal<S>> {
        let span = expr.span.clone();
        match self.check_maybe_void::<S>(expr)? {
            CheckedOptVal::Val(v) => Ok(v),
            CheckedOptVal::Void(_) => {
                Err(span.into_error(anyhow!("void value not ignored as it ought to be")))
            }
        }
    }

    /// Check an expression evaluated strictly for its side effects (N3220 6.3.2.2).
    fn check_void<S: ExprSink>(&mut self, expr: Expr) -> Result<CheckedVoid<S>> {
        match self.check_maybe_void::<S>(expr)? {
            CheckedOptVal::Void(v) => Ok(v),
            CheckedOptVal::Val(v) => {
                let const_void = if v.const_val.is_ice_syntax() {
                    ConstVoid::Valid
                } else {
                    ConstVoid::NotIce
                };
                let span = v.span().clone();
                Ok(CheckedVoid { expr: S::void_discard(v.val, span), const_void })
            }
        }
    }

    /// Check an expression that must designate an lvalue (N3220 6.3.2.1): the
    /// operand of `&`, `=`, `op=`, or `++`/`--`. Does not perform lvalue
    /// conversion or array decay. Function designators are not lvalues
    /// (6.3.2.1p1), though `&` accepts them (6.5.4.2p1).
    fn check_place<S: ExprSink>(
        &mut self,
        expr: Expr,
        non_lvalue_msg: &str,
        outer_span: &Span,
        allow_func: bool,
    ) -> Result<CheckedPlace<S>> {
        let span = expr.span;
        match expr.kind {
            ExprKind::Ident { name } => match self.scopes.lookup(&name) {
                Some(ScopeEntry::Func { .. }) if !allow_func => {
                    Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}")))
                }
                _ => self.check_ident::<S>(&name, span),
            },
            ExprKind::Deref { expr: inner } => self.check_deref::<S>(*inner, span),
            _ => Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}"))),
        }
    }

    fn check_ident<S: ExprSink>(&self, ident: &str, span: Span) -> Result<CheckedPlace<S>> {
        let Some(entry) = self.scopes.lookup(ident) else {
            return Err(span.into_error(anyhow!("use of undeclared identifier `{ident}`")));
        };
        match *entry {
            ScopeEntry::Func { .. } => {
                Err(span.into_error(anyhow!("function designators are not yet supported (TBD)")))
            }
            ScopeEntry::Obj(obj_id) => {
                let ty = PlaceTy::from_object(&self.qual_objs[&obj_id]);
                let register = self.register_objs.contains(&obj_id);
                Ok(CheckedPlace { place: S::place_local(obj_id), ty, span, register })
            }
            ScopeEntry::ProtoParam(decl_id) => {
                let register = self.register_decls.contains(&decl_id);
                Ok(CheckedPlace {
                    place: S::place_proto_param(),
                    ty: PlaceTy::Scalar(self.qual_decls[&decl_id].clone()),
                    span,
                    register,
                })
            }
        }
    }

    fn check_deref<S: ExprSink>(&mut self, inner: Expr, span: Span) -> Result<CheckedPlace<S>> {
        // `*a` on an array is `*&a[0]`: the operand has decayed
        let ptr = self.check_val::<S>(inner)?;
        // `nullptr_t` is not a pointer type, so `*nullptr` is invalid (6.5.3.2)
        if ptr.is_nullptr() {
            return Err(span.into_error(anyhow!(
                "invalid type argument of unary `*` (have `{}`)",
                ptr.to_ctype()
            )));
        }
        match ptr.into_ptr() {
            // `*v` of a `void *` is a `void` designator (6.5.3.2p4),
            // good only to be discarded or have its address taken
            Ok((ptr_val, pointee)) => Ok(CheckedPlace {
                place: S::place_deref(ptr_val),
                ty: PlaceTy::from_pointee(pointee),
                span,
                register: false,
            }),
            Err(other) => Err(span.into_error(anyhow!(
                "invalid type argument of unary `*` (have `{other}`)"
            ))),
        }
    }

    /// Check an expression that may yield either a scalar value or `void`
    /// (N3220 6.3.2.2). Lvalues undergo explicit lvalue conversion or array
    /// decay (6.3.2.1p2–p3) in one place here.
    fn check_maybe_void<S: ExprSink>(&mut self, expr: Expr) -> Result<CheckedOptVal<S>> {
        let span = expr.span;
        match expr.kind {
            ExprKind::Nullptr => {
                let val = S::convert(S::int_lit(0, IntTy::Int, span.clone()), ScalarTy::Ptr, span);
                Ok(CheckedOptVal::Val(CheckedVal::nullptr(val)))
            }
            ExprKind::IntLit { value, ty } => {
                let v = value as i64;
                Ok(CheckedOptVal::Val(CheckedVal::int(
                    S::int_lit(v, ty, span),
                    ConstVal::Known(v),
                )))
            }
            ExprKind::Ident { name } => Ok(rvalue_conversion::<S>(self.check_ident(&name, span)?)?),
            ExprKind::Deref { expr: inner } => {
                Ok(rvalue_conversion::<S>(self.check_deref(*inner, span)?)?)
            }
            ExprKind::AddrOf { expr: inner } => {
                // `&` needs an lvalue or function designator (6.5.4.2p1). `&*p`
                // cancels without an access (p3); an array operand keeps its type.
                let target = self.check_place::<S>(
                    *inner,
                    "lvalue required as unary `&` operand",
                    &span,
                    true,
                )?;
                if target.register {
                    return Err(
                        span.into_error(anyhow!("address of a `register` object requested"))
                    );
                }
                let pointee = target.ty.into_ctype();
                let val = S::addr_of(target.place, span);
                Ok(CheckedOptVal::Val(CheckedVal::ptr(val, pointee, false)))
            }
            ExprKind::Call { callee, args } => self.check_call::<S>(&callee, args, span),
            ExprKind::Cond { cond, then, els } => self.check_cond::<S>(*cond, *then, *els, span),
            ExprKind::Comma { lhs, rhs } => {
                // `lhs` is evaluated and discarded; the result is `rhs` (6.5.17)
                let lhs = self.check_void::<S>(*lhs)?;
                match self.check_maybe_void::<S>(*rhs)? {
                    CheckedOptVal::Void(rhs) => {
                        let const_void = match (lhs.const_void, rhs.const_void) {
                            (ConstVoid::Valid, ConstVoid::Valid) => ConstVoid::Valid,
                            _ => ConstVoid::NotIce,
                        };
                        Ok(CheckedOptVal::Void(CheckedVoid {
                            expr: S::void_comma(lhs.expr, rhs.expr, span),
                            const_void,
                        }))
                    }
                    CheckedOptVal::Val(rhs) => {
                        let const_val = ConstVal::comma(lhs.const_void, rhs.const_val);
                        let ptr = rhs.ptr;
                        let quals = rhs.quals;
                        let val = S::comma(lhs.expr, rhs.val, span);
                        Ok(CheckedOptVal::Val(CheckedVal {
                            val,
                            ptr,
                            quals,
                            const_val,
                        }))
                    }
                }
            }
            ExprKind::Assign { lhs, rhs } => {
                let target = self.check_place::<S>(
                    *lhs,
                    "left operand of `=` is not assignable",
                    &span,
                    false,
                )?;
                let rhs = self.check_val::<S>(*rhs)?;
                let place_ty = check_modifiable(&target)?;
                let rhs = convert_assign(&place_ty, rhs)?;
                let val = S::assign(target.place, rhs.val, span);
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    place_ty,
                    ConstVal::NotIce,
                )))
            }
            ExprKind::CompoundAssign { op, lhs, rhs } => {
                self.check_compound_assign::<S>(op, *lhs, *rhs, span)
            }
            ExprKind::IncDec { pre, inc, expr: inner } => {
                self.check_inc_dec::<S>(pre, inc, *inner, span)
            }
            ExprKind::Unary { op, expr: inner } => self.check_unary::<S>(op, *inner, span),
            ExprKind::Cast { ty, expr: inner } => self.check_cast::<S>(ty, *inner, span),
            ExprKind::Binary { op, lhs, rhs } => self.check_binary::<S>(op, *lhs, *rhs, span),
            ExprKind::SizeofExpr { expr: inner } => self.check_sizeof_expr::<S>(*inner, span),
            ExprKind::SizeofType { ty } => self.check_sizeof_or_alignof_type::<S>(ty, false, span),
            ExprKind::Alignof { ty } => self.check_sizeof_or_alignof_type::<S>(ty, true, span),
        }
    }

    // Type an unevaluated `sizeof` operand without emitting checked IR or
    // performing lvalue conversion / array decay (N3220 6.3.2.1p3–p4, 6.5.4.5).
    fn type_uneval_operand(&mut self, expr: Expr) -> Result<CType> {
        let span = expr.span;
        match expr.kind {
            ExprKind::Ident { name } => match self.scopes.lookup(&name) {
                None => Err(span.into_error(anyhow!("use of undeclared identifier `{name}`"))),
                Some(ScopeEntry::Func { ty, .. }) => Ok(CType::Func(Box::new(FuncTy {
                    ret: ty.ret.clone().unwrap_or(CType::Void),
                    params: ty.params.clone(),
                    varargs: ty.varargs,
                }))),
                Some(ScopeEntry::Obj(obj_id)) => Ok(self.qual_objs[obj_id].clone()),
                Some(ScopeEntry::ProtoParam(decl_id)) => Ok(self.qual_decls[decl_id].clone()),
            },
            ExprKind::Deref { expr: inner } => {
                Ok(self.check_deref::<DryRun>(*inner, span)?.ty.into_ctype())
            }
            _ => match self.check_maybe_void::<DryRun>(Expr { kind: expr.kind, span })? {
                CheckedOptVal::Val(v) => Ok(v.to_ctype()),
                CheckedOptVal::Void(_) => Ok(CType::Void),
            },
        }
    }

    fn check_sizeof_expr<S: ExprSink>(
        &mut self,
        inner: Expr,
        span: Span,
    ) -> Result<CheckedOptVal<S>> {
        let ty = self.type_uneval_operand(inner)?;
        let layout = require_layout(&ty, "sizeof", &span)?;
        let value = layout.size as i64;
        Ok(CheckedOptVal::Val(CheckedVal::int(
            S::int_lit(value, SIZE_T, span),
            ConstVal::Known(value),
        )))
    }

    fn check_sizeof_or_alignof_type<S: ExprSink>(
        &mut self,
        parsed: ParsedType,
        align: bool,
        span: Span,
    ) -> Result<CheckedOptVal<S>> {
        let op = if align { "alignof" } else { "sizeof" };
        let ty = self.resolve_type(parsed, &span)?;
        if matches!(ty.unqual_top(), CType::Func(_)) {
            return Err(
                span.into_error(anyhow!("invalid application of `{op}` to a function type"))
            );
        }
        check_function_pointer(&ty, &span)?;
        let layout = require_layout(&ty, op, &span)?;
        let value = if align { layout.align } else { layout.size } as i64;
        Ok(CheckedOptVal::Val(CheckedVal::int(
            S::int_lit(value, SIZE_T, span),
            ConstVal::Known(value),
        )))
    }

    fn check_call<S: ExprSink>(
        &mut self,
        name: &str,
        args: Vec<Expr>,
        span: Span,
    ) -> Result<CheckedOptVal<S>> {
        let (func_id, param_tys, varargs, ret) = match self.scopes.lookup(name) {
            Some(ScopeEntry::Func { id, ty }) => {
                (*id, ty.params.clone(), ty.varargs, ty.ret.clone())
            }
            Some(ScopeEntry::Obj(_) | ScopeEntry::ProtoParam(_)) => {
                return Err(span.into_error(anyhow!("called object `{name}` is not a function")));
            }
            None => {
                return Err(span.into_error(anyhow!("call to undeclared function `{name}`")));
            }
        };
        if args.len() < param_tys.len() || (!varargs && args.len() > param_tys.len()) {
            return Err(span.into_error(anyhow!(
                "`{name}` takes {} argument(s), but {} given",
                param_tys.len(),
                args.len()
            )));
        }
        let mut checked_args = Vec::with_capacity(args.len());
        for (arg, pty) in args.into_iter().zip(&param_tys) {
            let v = self.check_val::<S>(arg)?;
            // each argument converts to its parameter's type as if by assignment (6.5.2.2p4)
            checked_args.push(convert_assign(pty, v)?.val);
        }
        match ret {
            None => Ok(CheckedOptVal::Void(CheckedVoid {
                expr: S::void_call(func_id, checked_args, span),
                const_void: ConstVoid::NotIce,
            })),
            Some(ret) => {
                let val = S::call_val(func_id, checked_args, scalar_ty_of(&ret), span);
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    ret,
                    ConstVal::NotIce,
                )))
            }
        }
    }

    fn check_cond<S: ExprSink>(
        &mut self,
        cond: Expr,
        then: Expr,
        els: Expr,
        span: Span,
    ) -> Result<CheckedOptVal<S>> {
        let cond = self.check_val::<S>(cond)?;
        let then = self.check_maybe_void::<S>(then)?;
        let els = self.check_maybe_void::<S>(els)?;
        match (then, els) {
            (CheckedOptVal::Void(t), CheckedOptVal::Void(e)) => {
                Ok(CheckedOptVal::Void(CheckedVoid {
                    expr: S::void_cond(cond.val, t.expr, e.expr, span),
                    const_void: ConstVoid::NotIce,
                }))
            }
            (CheckedOptVal::Void(_), CheckedOptVal::Val(v)) => Err(span.into_error(anyhow!(
                "type mismatch in conditional expression (`void` vs `{}`)",
                v.to_ctype()
            ))),
            (CheckedOptVal::Val(t), CheckedOptVal::Void(_)) => Err(span.into_error(anyhow!(
                "type mismatch in conditional expression (`{}` vs `void`)",
                t.to_ctype()
            ))),
            (CheckedOptVal::Val(t), CheckedOptVal::Val(v)) => {
                // Pointer arms take the composite pointer type, a null pointer
                // constant absorbed into the other, or `void *` (6.5.15p6);
                // arithmetic arms balance under UAC (p5).
                let result_ty = match (t.val_ty(), v.val_ty()) {
                    (ValTy::Int(lt), ValTy::Int(rt)) => CType::Int(IntTy::usual_arith(lt, rt)),
                    (ValTy::Ptr(lp), ValTy::Ptr(rp)) => {
                        if let Some(common) = lp.common(rp) {
                            CType::Ptr(Box::new(common))
                        } else if t.is_npc() {
                            CType::Ptr(Box::new(rp.clone()))
                        } else if v.is_npc() {
                            CType::Ptr(Box::new(lp.clone()))
                        } else if t.is_void_ptr() || v.is_void_ptr() {
                            let quals = lp.quals() | rp.quals();
                            CType::Ptr(Box::new(CType::qualified(quals, CType::Void)))
                        } else {
                            return Err(span.into_error(anyhow!(
                                "type mismatch in conditional expression (`{}` vs `{}`)",
                                t.to_ctype(),
                                v.to_ctype()
                            )));
                        }
                    }
                    // `nullptr_t` pairs only with a pointer type, never an integer arm (6.5.15p6)
                    (ValTy::Ptr(_), ValTy::Int(_)) if t.is_nullptr() => {
                        return Err(span.into_error(anyhow!(
                            "type mismatch in conditional expression (`{}` vs `{}`)",
                            t.to_ctype(),
                            v.to_ctype()
                        )));
                    }
                    (ValTy::Int(_), ValTy::Ptr(_)) if v.is_nullptr() => {
                        return Err(span.into_error(anyhow!(
                            "type mismatch in conditional expression (`{}` vs `{}`)",
                            t.to_ctype(),
                            v.to_ctype()
                        )));
                    }
                    (ValTy::Ptr(lp), ValTy::Int(_)) if v.is_npc() => {
                        CType::Ptr(Box::new(lp.clone()))
                    }
                    (ValTy::Int(_), ValTy::Ptr(rp)) if t.is_npc() => {
                        CType::Ptr(Box::new(rp.clone()))
                    }
                    _ => {
                        return Err(span.into_error(anyhow!(
                            "type mismatch in conditional expression (`{}` vs `{}`)",
                            t.to_ctype(),
                            v.to_ctype()
                        )));
                    }
                };
                let t = convert_val(t, result_ty.clone());
                let v = convert_val(v, result_ty.clone());
                let const_val = cond.const_val.cond(t.const_val, v.const_val);
                let val = S::cond(cond.val, t.val, v.val, span);
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val, result_ty, const_val,
                )))
            }
        }
    }

    fn check_compound_assign<S: ExprSink>(
        &mut self,
        op: BinOp,
        lhs: Expr,
        rhs: Expr,
        span: Span,
    ) -> Result<CheckedOptVal<S>> {
        let target = self.check_place::<S>(
            lhs,
            "left operand of compound assignment is not assignable",
            &span,
            false,
        )?;
        let rhs = self.check_val::<S>(rhs)?;
        self.build_update(target, op, rhs, UpdateYield::New, span)
    }

    fn check_inc_dec<S: ExprSink>(
        &mut self,
        pre: bool,
        inc: bool,
        inner: Expr,
        span: Span,
    ) -> Result<CheckedOptVal<S>> {
        let target = self.check_place::<S>(
            inner,
            "operand of `++`/`--` is not a modifiable lvalue",
            &span,
            false,
        )?;
        let op = if inc { BinOp::Add } else { BinOp::Sub };
        let one = CheckedVal::int(S::int_lit(1, IntTy::Int, span.clone()), ConstVal::Known(1));
        let yield_val = if pre {
            UpdateYield::New
        } else {
            UpdateYield::Old
        };
        self.build_update(target, op, one, yield_val, span)
    }

    // Single owner for read-modify-write updates (`op=`, `++`, `--`; N3220
    // 6.5.2.4, 6.5.3.1, 6.5.16.2).
    fn build_update<S: ExprSink>(
        &mut self,
        target: CheckedPlace<S>,
        op: BinOp,
        rhs: CheckedVal<S>,
        yield_val: UpdateYield,
        span: Span,
    ) -> Result<CheckedOptVal<S>> {
        let place_ty = check_modifiable(&target)?;
        match (place_ty.unqual_top(), rhs.val_ty()) {
            (CType::Ptr(pointee), ValTy::Int(_)) if matches!(op, BinOp::Add | BinOp::Sub) => {
                let elem_size = resolve_ptr_step(pointee, &span)?;
                let dir = if op == BinOp::Add {
                    PtrStepDir::Add
                } else {
                    PtrStepDir::Sub
                };
                let val = S::ptr_update(target.place, dir, elem_size, rhs.val, yield_val, span);
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    place_ty,
                    ConstVal::NotIce,
                )))
            }
            (CType::Int(l_ity), ValTy::Int(r_ity)) => {
                let (ibin, comp_ty, rhs_ty) = resolve_int_op(op, *l_ity, r_ity);
                let rhs = convert_val(rhs, CType::Int(rhs_ty));
                let val = S::int_update(
                    target.place,
                    *l_ity,
                    ibin,
                    comp_ty,
                    rhs.val,
                    yield_val,
                    span,
                );
                Ok(CheckedOptVal::Val(CheckedVal::int(val, ConstVal::NotIce)))
            }
            _ => Err(span.into_error(anyhow!(
                "invalid operands to `{op}=` (`{place_ty}` and `{}`)",
                rhs.to_ctype()
            ))),
        }
    }

    fn check_unary<S: ExprSink>(
        &mut self,
        op: UnOp,
        inner: Expr,
        span: Span,
    ) -> Result<CheckedOptVal<S>> {
        let operand = self.check_val::<S>(inner)?;
        match op {
            // `+x`/`-x`/`~x` need arithmetic/integer operands and yield the promoted type (6.5.4.3).
            UnOp::Plus | UnOp::Neg | UnOp::BitNot => {
                let Some(ity) = operand.scalar_ty().int() else {
                    let msg = match op {
                        UnOp::Plus => format!(
                            "unary `+` requires an arithmetic operand (have `{}`)",
                            operand.to_ctype()
                        ),
                        UnOp::Neg | UnOp::BitNot => {
                            format!(
                                "wrong type argument (`{}`) to unary `-`/`~`",
                                operand.to_ctype()
                            )
                        }
                        UnOp::Not => unreachable!(),
                    };
                    return Err(span.into_error(anyhow!("{msg}")));
                };
                let promoted = ity.promote();
                let operand = convert_val(operand, CType::Int(promoted));
                let (val, const_val) = match op {
                    UnOp::Plus => (S::with_span(operand.val, span), operand.const_val),
                    UnOp::Neg => {
                        let c = operand.const_val.int_un(IntUnOp::Neg, promoted, &span);
                        (S::int_un(IntUnOp::Neg, operand.val, span), c)
                    }
                    UnOp::BitNot => {
                        let c = operand.const_val.int_un(IntUnOp::BitNot, promoted, &span);
                        (S::int_un(IntUnOp::BitNot, operand.val, span), c)
                    }
                    UnOp::Not => unreachable!(),
                };
                Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)))
            }
            // `!` accepts any scalar (a pointer tests against null) and yields a 0/1 `int`
            UnOp::Not => {
                let const_val = operand.const_val.log_not();
                let val = S::log_not(operand.val, span);
                Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)))
            }
        }
    }

    fn check_cast<S: ExprSink>(
        &mut self,
        parsed: ParsedType,
        inner: Expr,
        span: Span,
    ) -> Result<CheckedOptVal<S>> {
        let ty = self.resolve_type(parsed, &span)?;
        if matches!(ty.unqual_top(), CType::Func(_)) {
            return Err(span.into_error(anyhow!("cast specifies function type")));
        }
        check_function_pointer(&ty, &span)?;
        // a cast to `void` discards its operand's value, if any (6.3.2.2)
        if *ty.unqual_top() == CType::Void {
            let inner = self.check_void::<S>(inner)?;
            return Ok(CheckedOptVal::Void(CheckedVoid {
                expr: S::void_cast(inner.expr, span),
                const_void: ConstVoid::NotIce,
            }));
        }
        let operand = self.check_val::<S>(inner)?;
        // `nullptr` casts to a pointer type or `bool`, never to another integer (6.3.1.2)
        if operand.is_nullptr()
            && let CType::Int(to) = ty
            && to != IntTy::Bool
        {
            return Err(span.into_error(anyhow!("cannot convert `nullptr` to `{to}`")));
        }
        let CastTarget::Scalar(target) = resolve_cast_target(ty, &span)? else {
            unreachable!("void cast handled above");
        };
        let from_ty = operand.scalar_ty();
        let is_void_ptr_npc = matches!(target.unqual_top(), CType::Ptr(inner) if *inner.unqual_top() == CType::Void)
            && from_ty.int().is_some()
            && operand.const_val.is_zero();
        let target_sty = scalar_ty_of(&target);
        let const_val = operand.const_val.convert(from_ty, target_sty);
        let val = S::convert(operand.val, target_sty, span);
        // a cast converts without qualification constraints (6.5.4p4): the
        // target's qualifiers, added or dropped, are the result's
        let checked =
            CheckedVal::from_scalar(val, target, const_val).with_void_ptr_npc(is_void_ptr_npc);
        Ok(CheckedOptVal::Val(checked))
    }

    fn check_binary<S: ExprSink>(
        &mut self,
        op: BinOp,
        lhs: Expr,
        rhs: Expr,
        span: Span,
    ) -> Result<CheckedOptVal<S>> {
        let l = self.check_val::<S>(lhs)?;
        let r = self.check_val::<S>(rhs)?;

        if matches!(op, BinOp::LogAnd | BinOp::LogOr) {
            let logic = if op == BinOp::LogAnd {
                LogicOp::And
            } else {
                LogicOp::Or
            };
            let const_val = l.const_val.logic(r.const_val, logic);
            let val = S::logic(logic, l.val, r.val, span);
            return Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)));
        }

        let (l_ity, r_ity) = match (l.val_ty(), r.val_ty()) {
            (ValTy::Int(lt), ValTy::Int(rt)) => (lt, rt),
            _ => return self.check_ptr_binary(op, l, r, span),
        };

        if is_comparison(op) {
            let common = IntTy::usual_arith(l_ity, r_ity);
            let pred = resolve_cmp_pred(op, common.is_signed());
            let l = convert_val(l, CType::Int(common));
            let r = convert_val(r, CType::Int(common));
            let const_val = l.const_val.cmp(r.const_val, pred);
            let val = S::cmp(pred, l.val, r.val, span);
            return Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)));
        }

        let (ibin, comp_ty, rhs_ty) = resolve_int_op(op, l_ity, r_ity);
        let l = convert_val(l, CType::Int(comp_ty));
        let r = convert_val(r, CType::Int(rhs_ty));
        let const_val = l
            .const_val
            .int_bin(r.const_val, ibin, comp_ty, rhs_ty, &span);
        let val = S::int_bin(ibin, l.val, r.val, span);
        Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)))
    }

    fn check_ptr_binary<S: ExprSink>(
        &mut self,
        op: BinOp,
        l: CheckedVal<S>,
        r: CheckedVal<S>,
        span: Span,
    ) -> Result<CheckedOptVal<S>> {
        if is_comparison(op) {
            let (lhs, rhs) = match (op, l.val_ty(), r.val_ty()) {
                (BinOp::Eq | BinOp::Ne, ValTy::Ptr(lp), ValTy::Ptr(rp))
                    if lp.compatible_ignoring_quals(rp) || l.is_void_ptr() || r.is_void_ptr() =>
                {
                    (l.val, r.val)
                }
                (BinOp::Eq | BinOp::Ne, ValTy::Int(_), ValTy::Ptr(rp)) if l.is_npc() => {
                    let rp = rp.clone();
                    (convert_val(l, CType::Ptr(Box::new(rp))).val, r.val)
                }
                (BinOp::Eq | BinOp::Ne, ValTy::Ptr(lp), ValTy::Int(_)) if r.is_npc() => {
                    let lp = lp.clone();
                    (l.val, convert_val(r, CType::Ptr(Box::new(lp))).val)
                }
                // ordered comparison needs two genuine pointers (6.5.8p4); `nullptr_t` is not one
                (BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge, ValTy::Ptr(lp), ValTy::Ptr(rp))
                    if lp.compatible_ignoring_quals(rp) && !l.is_nullptr() && !r.is_nullptr() =>
                {
                    (l.val, r.val)
                }
                _ => {
                    return Err(span.into_error(anyhow!(
                        "comparison of incompatible types `{}` and `{}`",
                        l.to_ctype(),
                        r.to_ctype()
                    )));
                }
            };
            // Pointers compare as unsigned addresses (6.5.8, 6.5.9).
            let pred = resolve_cmp_pred(op, false);
            let val = S::cmp(pred, lhs, rhs, span);
            return Ok(CheckedOptVal::Val(CheckedVal::int(val, ConstVal::NotIce)));
        }

        // `nullptr_t` takes no arithmetic operator (6.5.5–6.5.7)
        if l.is_nullptr() || r.is_nullptr() {
            return Err(span.into_error(anyhow!(
                "invalid operands to binary `{op}` (`{}` and `{}`)",
                l.to_ctype(),
                r.to_ctype()
            )));
        }
        match (op, l.val_ty(), r.val_ty()) {
            (BinOp::Add, ValTy::Ptr(lp), ValTy::Int(_)) => {
                let elem_size = resolve_ptr_step(lp, &span)?;
                let (ptr, pointee) = l.into_ptr().ok().unwrap();
                let val = S::ptr_step(ptr, r.val, PtrStepDir::Add, elem_size, false, span);
                Ok(CheckedOptVal::Val(CheckedVal::ptr(val, pointee, false)))
            }
            (BinOp::Add, ValTy::Int(_), ValTy::Ptr(rp)) => {
                let elem_size = resolve_ptr_step(rp, &span)?;
                let (ptr, pointee) = r.into_ptr().ok().unwrap();
                let val = S::ptr_step(ptr, l.val, PtrStepDir::Add, elem_size, true, span);
                Ok(CheckedOptVal::Val(CheckedVal::ptr(val, pointee, false)))
            }
            (BinOp::Sub, ValTy::Ptr(lp), ValTy::Int(_)) => {
                let elem_size = resolve_ptr_step(lp, &span)?;
                let (ptr, pointee) = l.into_ptr().ok().unwrap();
                let val = S::ptr_step(ptr, r.val, PtrStepDir::Sub, elem_size, false, span);
                Ok(CheckedOptVal::Val(CheckedVal::ptr(val, pointee, false)))
            }
            (BinOp::Sub, ValTy::Ptr(lp), ValTy::Ptr(rp)) if lp.compatible_ignoring_quals(rp) => {
                // Both sides must point to complete types even when compatible
                // (e.g. `int (*)[3]` minus `int (*)[]`).
                let elem_size = resolve_ptr_step(lp, &span)?;
                resolve_ptr_step(rp, &span)?;
                let val = S::ptr_diff(l.val, r.val, elem_size, span);
                Ok(CheckedOptVal::Val(CheckedVal::int(val, ConstVal::NotIce)))
            }
            _ => Err(span.into_error(anyhow!(
                "invalid operands to binary `{op}` (`{}` and `{}`)",
                l.to_ctype(),
                r.to_ctype()
            ))),
        }
    }
}

// ----- semantic rules: single authoritative owners -------------------------

// Where a declaration carrying a storage-class specifier sits (N3220
// 6.7.2): the constraints differ per context, but the decision is one place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StorageCtx {
    File,
    Block,
    Param,
}

fn check_storage_class(
    storage: Option<StorageClass>,
    ctx: StorageCtx,
    is_function: bool,
    span: &Span,
) -> Result<()> {
    let Some(class) = storage else {
        return Ok(());
    };
    let err = |msg: String| Err(span.clone().into_error(anyhow!("{msg}")));
    if ctx == StorageCtx::Param {
        return if class == StorageClass::Register {
            Ok(())
        } else {
            err(format!(
                "storage class `{}` is not allowed on a parameter",
                class.name()
            ))
        };
    }
    match class {
        StorageClass::Auto | StorageClass::Register => {
            if ctx == StorageCtx::File {
                err(format!(
                    "`{}` storage class is not allowed at file scope",
                    class.name()
                ))
            } else if is_function {
                err(format!(
                    "storage class `{}` is not allowed on a function declaration",
                    class.name()
                ))
            } else {
                Ok(())
            }
        }
        StorageClass::Extern if is_function => Ok(()),
        // `static`/`extern`/`thread_local` objects need global data emission;
        // `static` functions, `typedef`, and `constexpr` are likewise later
        // items — all rejected here as TBD rather than silently accepted.
        _ => err(format!(
            "`{}` declarations are not yet supported (TBD)",
            class.name()
        )),
    }
}

/// Extract a function header from a declarator whose outermost derivation is a
/// function, rejecting initializers on functions (N3220 6.7.10p2).
fn split_func_declarator(mut item: InitDeclarator) -> Result<ExtItem> {
    if !matches!(item.ty.derived.first(), Some(Derived::Func { .. })) {
        return Ok(ExtItem::Obj(item));
    }
    if item.init.is_some() {
        return Err(item.span.into_error(anyhow!(
            "function `{}` cannot have an initializer",
            item.name
        )));
    }
    let Derived::Func { params, varargs, .. } = item.ty.derived.remove(0) else {
        unreachable!("just matched");
    };
    Ok(ExtItem::Func(
        FuncHeader {
            ret: item.ty,
            name: item.name,
            params,
            varargs,
            storage: item.storage,
        },
        item.span,
    ))
}

// The hosted startup function (N3220 5.1.2.3.2): `int` return, and no
// parameters, or `int` plus `char **` (plus an optional third `char **`).
fn check_main_signature(ty: &CheckedFuncTy, varargs: bool, span: &Span) -> Result<()> {
    let err = |msg: String| span.clone().into_error(anyhow!("{msg}"));
    if ty.ret() != Some(&ScalarCType::Int(IntTy::Int)) {
        return Err(err("return type of `main` is not `int`".into()));
    }
    let params = ty.params();
    let char_ptr_ptr = ScalarCType::Ptr(Box::new(CType::Ptr(Box::new(CType::Int(IntTy::Char)))));
    if let Some(first) = params.first()
        && *first != ScalarCType::Int(IntTy::Int)
    {
        return Err(err("first argument of `main` should be `int`".into()));
    }
    if varargs || !matches!(params.len(), 0 | 2 | 3) {
        return Err(err("`main` takes only zero, two, or three arguments".into()));
    }
    if let Some(second) = params.get(1)
        && *second != char_ptr_ptr
    {
        return Err(err("second argument of `main` should be `char **`".into()));
    }
    if let Some(third) = params.get(2)
        && *third != char_ptr_ptr
    {
        return Err(err("third argument of `main` should be `char **`".into()));
    }
    Ok(())
}

fn resolve_return_type(ty: CType, span: &Span) -> Result<Option<CType>> {
    if *ty.unqual_top() == CType::Void {
        return Ok(None);
    }
    match into_supported_scalar(ty) {
        // top-level qualifiers on the return type do not affect the
        // function type either (6.7.7.4p14 has the parameter case)
        Ok(scalar) => Ok(Some(scalar.without_top_quals())),
        Err(ty) => Err(span
            .clone()
            .into_error(anyhow!("`{ty}` functions are not yet supported (TBD)"))),
    }
}

fn resolve_cast_target(ty: CType, span: &Span) -> Result<CastTarget> {
    if *ty.unqual_top() == CType::Void {
        return Ok(CastTarget::Void);
    }
    if matches!(ty.unqual_top(), CType::Array(..)) {
        return Err(span
            .clone()
            .into_error(anyhow!("cast specifies array type `{ty}`")));
    }
    match into_supported_scalar(ty) {
        Ok(scalar) => Ok(CastTarget::Scalar(scalar)),
        Err(ty) => Err(span
            .clone()
            .into_error(anyhow!("cast to `{ty}` is not yet supported (TBD)"))),
    }
}

/// Explicit value-category conversion of an lvalue (N3220 6.3.2.1):
/// scalar lvalues undergo lvalue conversion (`Load`), arrays decay to a
/// pointer to their first element (`ArrayDecay`), and `*v` of a `void *`
/// evaluates only the pointer (`Discard`). Lvalue conversion drops the
/// lvalue type's top-level qualifiers (6.3.2.1p2), while a pointee's
/// qualifiers (`const int *`) survive in the resulting pointer type.
fn rvalue_conversion<S: ExprSink>(target: CheckedPlace<S>) -> Result<CheckedOptVal<S>> {
    let span = target.span;
    match target.ty {
        PlaceTy::Void => Ok(CheckedOptVal::Void(CheckedVoid {
            expr: S::discard_void_deref(target.place, span),
            const_void: ConstVoid::NotIce,
        })),
        PlaceTy::Array { .. } if target.register => {
            Err(span.into_error(anyhow!("cannot decay a `register` array to a pointer")))
        }
        PlaceTy::Array { elem, .. } => {
            let val = S::array_decay(target.place, span);
            Ok(CheckedOptVal::Val(CheckedVal::ptr(val, *elem, false)))
        }
        PlaceTy::Scalar(scalar) => {
            let val = S::load(target.place, scalar_ty_of(&scalar), span);
            Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                val,
                scalar.without_top_quals(),
                ConstVal::NotIce,
            )))
        }
    }
}

/// Convert a checked scalar value to `to`, inserting an explicit `Convert` node
/// whenever its `ScalarTy` changes.
fn convert_val<S: ExprSink>(src: CheckedVal<S>, to: CType) -> CheckedVal<S> {
    let from_sty = src.scalar_ty();
    let to_sty = scalar_ty_of(&to);
    let const_val = src.const_val.convert(from_sty, to_sty);
    let val = if from_sty == to_sty {
        src.val
    } else {
        let span = S::val_span(&src.val).clone();
        S::convert(src.val, to_sty, span)
    };
    CheckedVal::from_scalar(val, to, const_val)
}

/// Can a pointer to `src` be assigned to a pointer to `dst` (N3220 6.5.16.1p2)?
/// Qualifiers may be added at the pointed-to level — `int *` assigns to
/// `const int *` and to `const void *` — but deeper levels must match
/// exactly, so `int **` does not assign to `const int **`.
fn pointee_assignable(dst: &CType, src: &CType, add_quals: bool) -> bool {
    let (dq, sq) = (dst.quals(), src.quals());
    if add_quals {
        if !sq.is_subset_of(dq) {
            return false;
        }
    } else if dq != sq {
        return false;
    }
    match (dst.unqual_top(), src.unqual_top()) {
        // a `void` pointee matches any object type, but only at the level
        // being assigned: `int **` does not assign to `void **`.
        (CType::Void, _) | (_, CType::Void) if add_quals => true,
        (CType::Void, CType::Void) => true,
        (CType::Ptr(a), CType::Ptr(b)) => pointee_assignable(a, b, false),
        (CType::Array(a, n), CType::Array(b, m)) => {
            (n.is_none() || m.is_none() || n == m) && pointee_assignable(a, b, add_quals)
        }
        (CType::Int(a), CType::Int(b)) => a == b,
        (CType::Func(a), CType::Func(b)) => {
            a.ret.erase_quals() == b.ret.erase_quals()
                && a.params.iter().map(CType::erase_quals).collect::<Vec<_>>()
                    == b.params.iter().map(CType::erase_quals).collect::<Vec<_>>()
                && a.varargs == b.varargs
        }
        _ => false,
    }
}

/// The simple-assignment constraint and conversion (N3220 6.5.16.1p1), shared
/// by `=`, initializers, `return`, and call arguments. Erroring (not warning)
/// on pointer mismatches matches GCC 14+, where C23 hardened these.
fn convert_assign<S: ExprSink>(dst: &CType, src: CheckedVal<S>) -> Result<CheckedVal<S>> {
    let ok = match (dst.unqual_top(), src.val_ty()) {
        (CType::Ptr(dp), ValTy::Ptr(sp)) => pointee_assignable(dp, sp, true),
        // a null pointer constant converts to any pointer type (6.3.2.3p3)
        (CType::Ptr(_), ValTy::Int(_)) => src.is_npc(),
        // a pointer assigns to `bool` (the `!= 0` test) but no other integer
        (CType::Int(IntTy::Bool), ValTy::Ptr(_)) => true,
        (CType::Int(_), ValTy::Ptr(_)) => false,
        (CType::Int(_), ValTy::Int(_)) => true,
        _ => false,
    };
    if !ok {
        return Err(src.span().clone().into_error(anyhow!(
            "incompatible types assigning `{}` to `{}`",
            src.to_ctype(),
            dst
        )));
    }
    Ok(convert_val(src, dst.clone()))
}

/// Resolve an integer arithmetic, bitwise, or shift operator once for both
/// binary expressions and compound/inc-dec updates (N3220 6.3.1.8, 6.5.7p3).
/// Returns `(resolved_op, computation_ty, rhs_target_ty)`.
fn resolve_int_op(op: BinOp, l: IntTy, r: IntTy) -> (IBinOp, IntTy, IntTy) {
    let (comp_ty, rhs_ty) = match op {
        BinOp::Shl | BinOp::Shr => (l.promote(), r.promote()),
        _ => {
            let common = IntTy::usual_arith(l, r);
            (common, common)
        }
    };
    let signed = comp_ty.is_signed();
    let ibin = match op {
        BinOp::Add => IBinOp::Add,
        BinOp::Sub => IBinOp::Sub,
        BinOp::Mul => IBinOp::Mul,
        BinOp::Div if signed => IBinOp::SDiv,
        BinOp::Div => IBinOp::UDiv,
        BinOp::Rem if signed => IBinOp::SRem,
        BinOp::Rem => IBinOp::URem,
        BinOp::BitAnd => IBinOp::And,
        BinOp::BitOr => IBinOp::Or,
        BinOp::BitXor => IBinOp::Xor,
        BinOp::Shl => IBinOp::Shl,
        BinOp::Shr if signed => IBinOp::AShr,
        BinOp::Shr => IBinOp::LShr,
        _ => unreachable!("non-arithmetic op `{op}` passed to resolve_int_op"),
    };
    (ibin, comp_ty, rhs_ty)
}

fn is_comparison(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge | BinOp::Eq | BinOp::Ne
    )
}

fn resolve_cmp_pred(op: BinOp, signed: bool) -> IPred {
    match op {
        BinOp::Lt if signed => IPred::SLt,
        BinOp::Lt => IPred::ULt,
        BinOp::Gt if signed => IPred::SGt,
        BinOp::Gt => IPred::UGt,
        BinOp::Le if signed => IPred::SLe,
        BinOp::Le => IPred::ULe,
        BinOp::Ge if signed => IPred::SGe,
        BinOp::Ge => IPred::UGe,
        BinOp::Eq => IPred::Eq,
        BinOp::Ne => IPred::Ne,
        _ => unreachable!("non-comparison op `{op}` passed to resolve_cmp_pred"),
    }
}

/// Check `sizeof`/`alignof` operand constraints (N3220 6.5.4.5p1): reject
/// function types and incomplete types (`void`, unknown-bound arrays).
fn require_layout(ty: &CType, op: &str, span: &Span) -> Result<Layout> {
    if matches!(ty, CType::Func(_)) {
        return Err(span
            .clone()
            .into_error(anyhow!("invalid application of `{op}` to a function type")));
    }
    let Some(layout) = ty.layout() else {
        return Err(span.clone().into_error(anyhow!(
            "invalid application of `{op}` to incomplete type `{ty}`"
        )));
    };
    Ok(layout)
}

/// Check that a pointer's pointee is a complete object type (N3220 6.5.6p2)
/// and return its element stride in bytes. Shared by `+`, `-`, `+=`, `-=`,
/// `++`, `--`.
fn resolve_ptr_step(pointee: &CType, span: &Span) -> Result<i64> {
    if *pointee == CType::Void {
        return Err(span
            .clone()
            .into_error(anyhow!("arithmetic on `void *` is not yet supported (TBD)")));
    }
    let Some(layout) = pointee.layout() else {
        return Err(span
            .clone()
            .into_error(anyhow!("arithmetic on pointer to incomplete type")));
    };
    Ok(layout.size as i64)
}

// Function types are represented for declarator constraints and compatibility;
// calling through their pointers remains outside the supported subset.
fn check_function_pointer(ty: &CType, span: &Span) -> Result<()> {
    match ty.unqual_top() {
        CType::Func(_) => Err(span
            .clone()
            .into_error(anyhow!("function pointers are not yet supported (TBD)"))),
        CType::Ptr(inner) | CType::Array(inner, _) => check_function_pointer(inner, span),
        _ => Ok(()),
    }
}

/// The constraint of 6.7.4.2p2: `restrict` qualifies only a pointer to an
/// object type (the `void *` case GCC also accepts), never the type in a
/// declaration specifier run (`restrict int`) and never a function pointer.
fn check_restrict(ty: &CType, span: &Span) -> Result<()> {
    if ty.quals().contains(Quals::RESTRICT) {
        let ok = matches!(ty.unqual_top(), CType::Ptr(inner) if inner.is_object() || *inner.unqual_top() == CType::Void);
        if !ok {
            return Err(span.clone().into_error(anyhow!(
                "invalid use of `restrict` (only a pointer to an object type)"
            )));
        }
    }
    match ty.unqual_top() {
        CType::Ptr(inner) | CType::Array(inner, _) => check_restrict(inner, span),
        CType::Func(sig) => {
            check_restrict(&sig.ret, span)?;
            sig.params.iter().try_for_each(|p| check_restrict(p, span))
        }
        _ => Ok(()),
    }
}

/// The machine scalar type of a qualified sema scalar type.
fn scalar_ty_of(ty: &CType) -> ScalarTy {
    match ty.unqual_top() {
        CType::Int(i) => ScalarTy::Int(*i),
        CType::Ptr(_) => ScalarTy::Ptr,
        other => unreachable!("scalar_ty_of takes a scalar type, not `{other}`"),
    }
}

// Qualifiers are erased here, the one point where qualified sema types
// become checked types: they have no code generation effect in this
// spill-everything backend (volatile included), so nothing downstream of
// the checked program needs them.
fn erase_scalar(ty: &CType) -> ScalarCType {
    match ty.erase_quals().unqual_top().clone() {
        CType::Int(i) => ScalarCType::Int(i),
        CType::Ptr(inner) => ScalarCType::Ptr(inner),
        other => unreachable!("erase_scalar takes a scalar type, not `{other}`"),
    }
}

fn erase_func_ty(ty: &QFuncTy) -> CheckedFuncTy {
    let ret = ty.ret.as_ref().map(erase_scalar);
    let params = ty.params.iter().map(erase_scalar).collect();
    CheckedFuncTy::new(ret, params, ty.varargs)
}

/// Validate a `CType` as a scalar in the currently supported subset: integer
/// types (`bool`..`long long`, both signednesses) and pointers to `void` or
/// any supported object.
fn into_supported_scalar(ty: CType) -> std::result::Result<CType, CType> {
    match ty.unqual_top() {
        CType::Int(_) => Ok(ty),
        CType::Ptr(inner) if *inner.unqual_top() == CType::Void || supported_object(inner) => {
            Ok(ty)
        }
        _ => Err(ty),
    }
}

/// A supported scalar, or an array (of any rank) of one.
fn supported_object(ty: &CType) -> bool {
    match ty.unqual_top() {
        CType::Array(elem, _) => supported_object(elem),
        CType::Ptr(inner) => *inner.unqual_top() == CType::Void || supported_object(inner),
        CType::Int(_) => true,
        _ => false,
    }
}

/// An lvalue of array type is not *modifiable* (N3220 6.3.2.1p1), so it cannot
/// be assigned, compound-assigned, or stepped; `*v` of a `void *` designates
/// no object at all.
fn check_modifiable<S: ExprSink>(lv: &CheckedPlace<S>) -> Result<CType> {
    match &lv.ty {
        PlaceTy::Array { elem, len } => {
            let ty = CType::Array(elem.clone(), *len);
            Err(lv
                .span
                .clone()
                .into_error(anyhow!("array type `{ty}` is not assignable")))
        }
        PlaceTy::Void => Err(lv
            .span
            .clone()
            .into_error(anyhow!("invalid use of void expression"))),
        // a modifiable lvalue is neither an array nor const-qualified (6.3.2.1p1)
        PlaceTy::Scalar(scalar) if scalar.quals().contains(Quals::CONST) => Err(lv
            .span
            .clone()
            .into_error(anyhow!("assignment of read-only lvalue of type `{scalar}`"))),
        PlaceTy::Scalar(scalar) => Ok(scalar.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Conv;
    use crate::checked::{
        DeclKind, LocalKind, ObjKind, PlaceKind, UpdateOp, ValExprKind, VoidExprKind,
    };
    use crate::types::CastKind;
    use crate::{ast::Parser, diagnostic::SourceManager, lexer::Lexer};

    fn analyze(source: &str) -> Result<Program> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT_FILE: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "chellsey-sema-{}-{}.c",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, source).unwrap();
        let sources = SourceManager::new();
        let tokens = Lexer::new(&sources).lex(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let unit = Parser::new(tokens).parse().unwrap();
        Sema::new().analyze(unit)
    }

    #[test]
    fn redeclared_function_shares_one_func_and_decl_id() {
        let program = analyze(
            "int (*f(int (*p)[3]))[];
             int (*f(int (*p)[]))[3] { return p; }
             int main(void) { int a[3]; a[0] = 7; return (*f(&a))[0]; }",
        )
        .unwrap();

        assert_eq!(program.funcs().len(), 2);
        assert_eq!(program.info().funcs().len(), 2);
        let f_def = &program.funcs()[0];
        let f_id = f_def.id();

        let sig = &program.info().funcs()[f_id];
        assert!(sig.defined());
        assert_eq!(sig.name(), "f");
        assert_eq!(
            *program.info().decls()[sig.decl()].kind(),
            DeclKind::Func(f_id)
        );
        let expected_arr_ptr =
            ScalarCType::Ptr(Box::new(CType::Array(Box::new(CType::INT), Some(3))));
        assert_eq!(sig.ty().ret(), Some(&expected_arr_ptr));
        assert_eq!(sig.ty().params(), &[expected_arr_ptr]);

        // Prototype and definition parameters are distinct declarations; only
        // the definition's parameter receives an `ObjId`.
        let def_p = f_def.params()[0].obj();
        let proto_p = program
            .info()
            .decls()
            .iter()
            .find_map(|(id, info)| matches!(info.kind(), DeclKind::ProtoParam { .. }).then_some(id))
            .expect("prototype parameter recorded");
        assert_ne!(proto_p, program.info().objs()[def_p].decl());
        assert_eq!(
            program.info().objs()[def_p].kind(),
            ObjKind::Param { func: f_id, index: 0 }
        );

        // The call inside `main` resolves to that same `FuncId`, with explicit
        // `Load`, `PtrStep`, and `ArrayDecay` nodes.
        let main_def = &program.funcs()[1];
        let checked::StmtKind::Return(Some(ret_expr)) = main_def.body()[2].kind() else {
            panic!("expected return");
        };
        let ValExprKind::Load(place) = ret_expr.kind() else {
            panic!("expected subscript load");
        };
        let PlaceKind::Deref(step) = place.kind() else {
            panic!("expected subscript deref");
        };
        let ValExprKind::PtrStep { ptr: decay, elem_size: 4, .. } = step.kind() else {
            panic!("expected pointer step with int stride");
        };
        let ValExprKind::ArrayDecay(decay_place) = decay.kind() else {
            panic!("expected explicit array decay");
        };
        let PlaceKind::Deref(call) = decay_place.kind() else {
            panic!("expected deref in array decay");
        };
        let ValExprKind::Call { callee, .. } = call.kind() else {
            panic!("expected call");
        };
        assert_eq!(*callee, f_id);
    }

    #[test]
    fn self_initializer_resolves_to_inner_decl_per_6_2_1_p7() {
        let program = analyze(
            "int main(void) {
                 int x = 1;
                 {
                     int x = x;
                 }
                 return x;
             }",
        )
        .unwrap();

        let body = program.funcs()[0].body();
        let checked::StmtKind::Decls(outer_decls) = body[0].kind() else {
            panic!("expected outer decl");
        };
        let outer_x = outer_decls[0].obj();

        let checked::StmtKind::Compound(inner_stmts) = body[1].kind() else {
            panic!("expected inner block");
        };
        let checked::StmtKind::Decls(inner_decls) = inner_stmts[0].kind() else {
            panic!("expected inner decl");
        };
        let inner_x = inner_decls[0].obj();
        assert_ne!(outer_x, inner_x);

        let LocalKind::Scalar { init: Some(init), .. } = inner_decls[0].kind() else {
            panic!("expected scalar initializer");
        };
        let ValExprKind::Load(init_place) = init.kind() else {
            panic!("expected local load in initializer");
        };
        let PlaceKind::Local(init_ref) = init_place.kind() else {
            panic!("expected local place");
        };
        assert_eq!(*init_ref, inner_x);

        let checked::StmtKind::Return(Some(ret_expr)) = body[2].kind() else {
            panic!("expected return");
        };
        let ValExprKind::Load(ret_place) = ret_expr.kind() else {
            panic!("expected local load in return");
        };
        let PlaceKind::Local(ret_ref) = ret_place.kind() else {
            panic!("expected local place");
        };
        assert_eq!(*ret_ref, outer_x);
        assert_eq!(program.info().objs()[outer_x].name(), Some("x"));
        assert_eq!(program.info().objs()[inner_x].name(), Some("x"));
    }

    #[test]
    fn unnamed_parameter_has_distinct_decl_id_and_no_name() {
        let program = analyze("int f(int, int x) { return x; }").unwrap();
        let f_def = &program.funcs()[0];
        let f_id = f_def.id();
        let p0 = f_def.params()[0].obj();
        let p1 = f_def.params()[1].obj();
        assert_ne!(p0, p1);
        assert_eq!(program.info().objs()[p0].name(), None);
        assert_eq!(program.info().objs()[p1].name(), Some("x"));
        assert_eq!(
            program.info().objs()[p0].kind(),
            ObjKind::Param { func: f_id, index: 0 }
        );
        assert_eq!(
            program.info().objs()[p1].kind(),
            ObjKind::Param { func: f_id, index: 1 }
        );

        let checked::StmtKind::Return(Some(ret_expr)) = f_def.body()[0].kind() else {
            panic!("expected return");
        };
        let ValExprKind::Load(place) = ret_expr.kind() else {
            panic!("expected local load");
        };
        let PlaceKind::Local(id) = place.kind() else {
            panic!("expected local place");
        };
        assert_eq!(*id, p1);
    }

    #[test]
    fn labels_and_ordinary_identifiers_occupy_separate_namespaces() {
        let program = analyze(
            "int f(int f) {
                 goto f;
             f:
                 return f;
             }",
        )
        .unwrap();

        let f_def = &program.funcs()[0];
        let f_id = f_def.id();
        let param_obj = f_def.params()[0].obj();
        let checked::StmtKind::Goto(goto_id) = f_def.body()[0].kind() else {
            panic!("expected goto");
        };
        let checked::StmtKind::Label { kind: LabelKind::Named(label_id), .. } =
            f_def.body()[1].kind()
        else {
            panic!("expected label");
        };
        assert_eq!(goto_id, label_id);
        assert_eq!(program.info().labels()[*label_id].name(), "f");
        assert_eq!(program.info().labels()[*label_id].func(), f_id);

        let checked::StmtKind::Return(Some(ret_expr)) = f_def.body()[2].kind() else {
            panic!("expected return");
        };
        let ValExprKind::Load(place) = ret_expr.kind() else {
            panic!("expected local load");
        };
        let PlaceKind::Local(id) = place.kind() else {
            panic!("expected local place");
        };
        assert_eq!(*id, param_obj);
        assert_ne!(
            program.info().objs()[param_obj].decl(),
            program.info().funcs()[f_id].decl()
        );
    }

    #[test]
    fn undefined_and_duplicate_labels_are_diagnosed() {
        let err = analyze("int main(void) { goto missing; }").unwrap_err();
        assert_eq!(err.to_string(), "use of undeclared label `missing`");

        let err = analyze("int main(void) { L: L: return 0; }").unwrap_err();
        assert_eq!(err.to_string(), "redefinition of label `L`");
    }

    #[test]
    fn break_and_continue_target_resolved_loop_and_switch_ids() {
        let program = analyze(
            "int main(void) {
                 int x = 0;
                 while (x < 10) {
                     switch (x) {
                         case 0: continue;
                         case 1: break;
                     }
                     break;
                 }
                 return x;
             }",
        )
        .unwrap();

        let body = program.funcs()[0].body();
        let checked::StmtKind::While { id: loop_id, body: while_body, .. } = body[1].kind() else {
            panic!("expected while");
        };
        let checked::StmtKind::Compound(while_stmts) = while_body.kind() else {
            panic!("expected while block");
        };
        let checked::StmtKind::Switch { id: switch_id, body: sw_body, .. } = while_stmts[0].kind()
        else {
            panic!("expected switch");
        };
        let checked::StmtKind::Compound(sw_stmts) = sw_body.kind() else {
            panic!("expected switch block");
        };
        assert!(matches!(sw_stmts[1].kind(), checked::StmtKind::Continue(id) if id == loop_id));
        assert!(matches!(
            sw_stmts[3].kind(),
            checked::StmtKind::Break(BreakTarget::Switch(id)) if id == switch_id
        ));
        assert!(matches!(
            while_stmts[1].kind(),
            checked::StmtKind::Break(BreakTarget::Loop(id)) if id == loop_id
        ));
    }

    #[test]
    fn checked_operators_and_updates_resolve_signedness_conversions_and_strides() {
        let program = analyze(
            "int f(unsigned int u, short *p, short s) {
                 unsigned int q = u / 3;
                 s += 1;
                 p++;
                 return q < 10u;
             }",
        )
        .unwrap();

        let body = program.funcs()[0].body();
        // `u / 3`: resolved to UDiv in UInt with rhs converted to UInt.
        let checked::StmtKind::Decls(decls) = body[0].kind() else {
            panic!("expected decl");
        };
        let LocalKind::Scalar { init: Some(div), .. } = decls[0].kind() else {
            panic!("expected init");
        };
        assert_eq!(div.ty(), ScalarTy::Int(IntTy::UInt));
        assert!(matches!(
            div.kind(),
            ValExprKind::IntBin { op: IBinOp::UDiv, .. }
        ));

        // `s += 1`: unified Update with computation in Int and narrowing back to Short.
        let checked::StmtKind::Expr(void_expr) = body[1].kind() else {
            panic!("expected expr stmt");
        };
        let VoidExprKind::Discard(upd) = void_expr.kind() else {
            panic!("expected discarded update");
        };
        assert_eq!(upd.ty(), ScalarTy::Int(IntTy::Short));
        assert!(matches!(
            upd.kind(),
            ValExprKind::Update {
                op: UpdateOp::Int { op: IBinOp::Add, comp_ty: IntTy::Int, .. },
                yield_val: UpdateYield::New,
                ..
            }
        ));
        assert_eq!(
            ScalarTy::Int(IntTy::Int).conversion(upd.ty()),
            Conv::Wrap(CastKind::Sext16)
        );

        // `p++`: unified Update with pointer stride 2 (sizeof(short)) and UpdateYield::Old.
        let checked::StmtKind::Expr(void_expr) = body[2].kind() else {
            panic!("expected expr stmt");
        };
        let VoidExprKind::Discard(inc) = void_expr.kind() else {
            panic!("expected discarded inc");
        };
        assert!(matches!(
            inc.kind(),
            ValExprKind::Update {
                op: UpdateOp::PtrStep { dir: PtrStepDir::Add, elem_size: 2, .. },
                yield_val: UpdateYield::Old,
                ..
            }
        ));

        // `q < 10u`: unsigned comparison predicate ULt.
        let checked::StmtKind::Return(Some(cmp)) = body[3].kind() else {
            panic!("expected return");
        };
        let ValExprKind::Cmp { pred: IPred::ULt, lhs, .. } = cmp.kind() else {
            panic!("expected ULt cmp");
        };
        assert_eq!(lhs.ty(), ScalarTy::Int(IntTy::UInt));
    }

    #[test]
    fn addr_of_and_array_decay_remain_distinct_on_array_places() {
        let program = analyze(
            "int main(void) {
                 int a[3];
                 int *p = a;
                 int (*q)[3] = &a;
                 return p == *q;
             }",
        )
        .unwrap();

        let body = program.funcs()[0].body();
        let checked::StmtKind::Decls(p_decl) = body[1].kind() else {
            panic!("expected p decl");
        };
        let LocalKind::Scalar { init: Some(p_init), .. } = p_decl[0].kind() else {
            panic!("expected p init");
        };
        assert!(matches!(
            p_init.kind(),
            ValExprKind::ArrayDecay(place) if matches!(place.kind(), PlaceKind::Local(_))
        ));

        let checked::StmtKind::Decls(q_decl) = body[2].kind() else {
            panic!("expected q decl");
        };
        let LocalKind::Scalar { init: Some(q_init), .. } = q_decl[0].kind() else {
            panic!("expected q init");
        };
        assert!(matches!(
            q_init.kind(),
            ValExprKind::AddrOf(place) if matches!(place.kind(), PlaceKind::Local(_))
        ));
    }

    #[test]
    fn void_expressions_and_folded_case_labels_use_dedicated_checked_forms() {
        let program = analyze(
            "void noop(void) {}
             int main(void) {
                 int x = 0;
                 void *v = &x;
                 *v;
                 (void)noop();
                 void *p = &*v;
                 switch ((short)x) {
                     case 4294967296L + 5: return p != 0;
                 }
                 return 0;
             }",
        )
        .unwrap();

        let body = program.funcs()[1].body();
        // `*v;` evaluates only the pointer and discards it.
        let checked::StmtKind::Expr(v_stmt) = body[2].kind() else {
            panic!("expected expr stmt");
        };
        assert!(matches!(
            v_stmt.kind(),
            VoidExprKind::Discard(val)
                if matches!(val.kind(), ValExprKind::Load(place) if matches!(place.kind(), PlaceKind::Local(_)))
        ));
        // `(void)noop();` wraps a `VoidExprKind::Call` in `VoidExprKind::Cast`.
        let checked::StmtKind::Expr(cast_stmt) = body[3].kind() else {
            panic!("expected expr stmt");
        };
        assert!(matches!(
            cast_stmt.kind(),
            VoidExprKind::Cast(inner) if matches!(inner.kind(), VoidExprKind::Call { .. })
        ));
        // `&*v` keeps `AddrOf(Place::Deref(_))` without a load.
        let checked::StmtKind::Decls(p_decl) = body[4].kind() else {
            panic!("expected p decl");
        };
        let LocalKind::Scalar { init: Some(p_init), .. } = p_decl[0].kind() else {
            panic!("expected p init");
        };
        assert!(matches!(
            p_init.kind(),
            ValExprKind::AddrOf(place) if matches!(place.kind(), PlaceKind::Deref(_))
        ));

        // Switch discriminant is promoted to `Int` and the case label is pre-folded to 5.
        let checked::StmtKind::Switch { disc, body: sw_body, .. } = body[5].kind() else {
            panic!("expected switch");
        };
        assert_eq!(disc.ty(), ScalarTy::Int(IntTy::Int));
        let checked::StmtKind::Compound(sw_stmts) = sw_body.kind() else {
            panic!("expected switch block");
        };
        assert!(matches!(
            sw_stmts[0].kind(),
            checked::StmtKind::Label { kind: LabelKind::Case(5), .. }
        ));
    }

    #[test]
    fn unary_plus_promotes_narrow_integers_and_preserves_wider_types() {
        let program = analyze(
            "int main(void) {
                 char c = 1;
                 unsigned char uc = 2;
                 short s = 3;
                 unsigned short us = 4;
                 bool b = true;
                 unsigned int u = 5u;
                 long l = 6L;
                 +c;
                 +uc;
                 +s;
                 +us;
                 +b;
                 +u;
                 +l;
                 return 0;
             }",
        )
        .unwrap();

        let body = program.funcs()[0].body();
        let expected = [
            (7, IntTy::Int, true),
            (8, IntTy::Int, true),
            (9, IntTy::Int, true),
            (10, IntTy::Int, true),
            (11, IntTy::Int, true),
            (12, IntTy::UInt, false),
            (13, IntTy::Long, false),
        ];
        for (idx, ty, converted) in expected {
            let checked::StmtKind::Expr(void_expr) = body[idx].kind() else {
                panic!("expected expr stmt at {idx}");
            };
            let VoidExprKind::Discard(expr) = void_expr.kind() else {
                panic!("expected discarded unary plus at stmt {idx}");
            };
            assert_eq!(expr.ty(), ScalarTy::Int(ty));
            assert_eq!(
                matches!(expr.kind(), ValExprKind::Convert(inner) if inner.ty().conversion(expr.ty()) == Conv::Keep),
                converted
            );
        }
    }

    #[test]
    fn block_scope_function_decls_share_func_id_without_leaking_visibility() {
        let program = analyze(
            "int (*g(void))[];
             void f(void) {
                 int (*g(void))[3];
                 int (*p)[3] = g();
                 (void)p;
             }
             int main(void) {
                 int (*q)[4] = g();
                 return q != 0;
             }
             int (*g(void))[] { return 0; }",
        )
        .unwrap();

        assert_eq!(program.info().funcs().len(), 3);
        let g_id = program
            .info()
            .funcs()
            .iter()
            .find_map(|(id, sig)| (sig.name() == "g").then_some(id))
            .unwrap();
        assert!(program.info().funcs()[g_id].defined());

        // Both calls (inside `f` via block-scope decl and inside `main` via
        // file-scope decl) resolve to the same `FuncId`.
        let f_body = program.funcs()[0].body();
        let checked::StmtKind::Decls(p_decl) = f_body[1].kind() else {
            panic!("expected p decl");
        };
        let LocalKind::Scalar { init: Some(p_init), .. } = p_decl[0].kind() else {
            panic!("expected p init");
        };
        assert!(matches!(p_init.kind(), ValExprKind::Call { callee, .. } if *callee == g_id));

        let main_body = program.funcs()[1].body();
        let checked::StmtKind::Decls(q_decl) = main_body[0].kind() else {
            panic!("expected q decl");
        };
        let LocalKind::Scalar { init: Some(q_init), .. } = q_decl[0].kind() else {
            panic!("expected q init");
        };
        assert!(matches!(q_init.kind(), ValExprKind::Call { callee, .. } if *callee == g_id));

        // Out-of-scope block declaration is not visible after its block closes.
        let err = analyze("int main(void) { { int h(void); } return h(); }").unwrap_err();
        assert_eq!(err.to_string(), "call to undeclared function `h`");

        // Incompatible declarations across disjoint blocks still conflict (6.2.7p2).
        let err = analyze(
            "void a(void) { int (*h(void))[3]; }
             void b(void) { int (*h(void))[4]; }",
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "conflicting declaration of `h`");
    }

    #[test]
    fn definition_uses_composite_return_and_keeps_own_param_types() {
        let program = analyze(
            "int (*f(int (*p)[4]))[3];
             int (*f(int (*p)[]))[] {
                 int (*q)[5] = p;
                 (void)q;
                 return 0;
             }",
        )
        .unwrap();

        let f_def = &program.funcs()[0];
        let p_obj = f_def.params()[0].obj();
        // Parameter keeps its own declared `int (*)[]` (no linkage, 6.2.2p6).
        assert_eq!(
            program.info().objs()[p_obj].ty().to_ctype(),
            CType::Ptr(Box::new(CType::Array(Box::new(CType::INT), None)))
        );
        // Function entity carries the composite `int (*)[3]` return and `int (*)[4]` param.
        let arr3 = ScalarCType::Ptr(Box::new(CType::Array(Box::new(CType::INT), Some(3))));
        let arr4 = ScalarCType::Ptr(Box::new(CType::Array(Box::new(CType::INT), Some(4))));
        assert_eq!(program.info().funcs()[f_def.id()].ty().ret(), Some(&arr3));
        assert_eq!(program.info().funcs()[f_def.id()].ty().params(), &[arr4]);

        // Returning `int (*)[4]` violates the composite `int (*)[3]` return type.
        let err = analyze(
            "int (*f(void))[3];
             int (*f(void))[] { int a[4]; return &a; }",
        )
        .unwrap_err();
        assert!(err.to_string().contains("incompatible"));

        // Recursive call uses the composite `int (*)[4]` parameter type.
        let err = analyze(
            "int (*f(int (*p)[4]))[3];
             int (*f(int (*p)[]))[] { int a[3]; return f(&a); }",
        )
        .unwrap_err();
        assert!(err.to_string().contains("incompatible"));
    }

    #[test]
    fn register_address_and_array_decay_are_rejected_per_declaration() {
        // `&x` on a register object, local or parameter (6.5.4.2p1).
        for source in [
            "int main(void) { register int x = 1; return *&x; }",
            "int f(register int x) { return *&x; } int main(void) { return f(1); }",
            "int main(void) { register int a[3]; int (*p)[3] = &a; return 0; }",
        ] {
            let err = analyze(source).unwrap_err();
            assert_eq!(err.to_string(), "address of a `register` object requested");
        }
        // Decay of a register array (6.3.2.1p3), but `sizeof` is unevaluated.
        let err = analyze("int main(void) { register int a[3]; return a[0]; }").unwrap_err();
        assert_eq!(
            err.to_string(),
            "cannot decay a `register` array to a pointer"
        );
        analyze("int main(void) { register int a[3]; return (int)sizeof a; }").unwrap();
        // Register-ness is per declaration: only the definition's own
        // parameters carry it into the body (6.9.2p6).
        analyze(
            "int f(register int x); int f(int x) { return *&x; } int main(void) { return f(1); }",
        )
        .unwrap();
        let err = analyze(
            "int f(int x); int f(register int x) { return *&x; } int main(void) { return f(1); }",
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "address of a `register` object requested");
        // A register array parameter adjusts to a pointer (6.7.6.3p7):
        // dereferencing it is fine, taking its address is not.
        analyze(
            "int f(register int a[3]) { return a[0]; } int main(void) { int a[3]; return f(a); }",
        )
        .unwrap();
    }

    #[test]
    fn sizeof_and_alignof_emit_only_size_t_constants_without_operand_ir() {
        let program = analyze(
            "int boom(int x) { return x; }
             int main(void) {
                 int i = 0;
                 int a[3];
                 sizeof(i++);
                 sizeof(boom(i));
                 sizeof(1 / 0);
                 sizeof a;
                 alignof(long);
                 return sizeof(int) - 5 > 0;
             }",
        )
        .unwrap();

        let body = program.funcs()[1].body();
        let expected_lits = [(2, 4i64), (3, 4), (4, 4), (5, 12), (6, 8)];
        for (idx, val) in expected_lits {
            let checked::StmtKind::Expr(void_expr) = body[idx].kind() else {
                panic!("expected expr stmt at {idx}");
            };
            let VoidExprKind::Discard(expr) = void_expr.kind() else {
                panic!("expected discard at {idx}");
            };
            assert_eq!(expr.ty(), ScalarTy::Int(SIZE_T));
            assert!(matches!(expr.kind(), ValExprKind::IntLit(v) if *v == val));
        }

        // `sizeof(int) - 5 > 0`: compares as unsigned `size_t` (`ULong`).
        let checked::StmtKind::Return(Some(ret_expr)) = body[7].kind() else {
            panic!("expected return");
        };
        let ValExprKind::Cmp { pred: IPred::UGt, lhs, rhs } = ret_expr.kind() else {
            panic!("expected unsigned greater-than comparison");
        };
        assert_eq!(lhs.ty(), ScalarTy::Int(SIZE_T));
        assert_eq!(rhs.ty(), ScalarTy::Int(SIZE_T));
    }
}
