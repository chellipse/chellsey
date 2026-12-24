use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::rc::Rc;

use anyhow::anyhow;

use crate::ast::{
    self, AlignSpec, AlignSpecKind, ArrayDim, BinOp, CType, Derived, Designator, Enum, EnumDef,
    EnumRef, EnumSpec, Enumerator, Expr, ExprKind, ExtDeclKind, FuncHeader, FuncSpecs, FuncTy,
    GenericAssoc, GenericCtrl, INT128_T, InitDeclarator, InitItem, Initializer, IntTy, Layout,
    MAX_OBJECT_SIZE, Member, MemberDecl, NULLPTR_T, OffsetofStep, PTRDIFF, ParsedBase, ParsedType,
    Quals, Record, RecordDef, RecordKind, RecordRef, RecordSpec, SIZE_T, Stmt, StmtKind,
    StorageClass, StorageSpecs, TranslationUnit, UINT128_T, UnOp, VA_LIST,
};
use crate::checked::{
    self, AggExpr, AggExprKind, ArrayInit, AtomicDesired, AtomicFetchOp, BitOp, BreakTarget,
    CallArg, Callee, CheckedFuncTy, ComplexKind, ComplexOperand, FmtArchetype, ForInit, FormatAttr,
    InitValue, IntUnOp, LabelKind, LocalDecl, LogicOp, ObjectTy, OverflowTarget, ParamTy, Place,
    PlaceKind, Program, ProgramInfo, PtrStepDir, ScalarCType, ScalarTy, StaticObj, UpdateYield,
    ValExpr, ValExprKind, ValueTy, VoidExpr, complex_layout,
};
use crate::diagnostic::{DiagOptions, Error, Span, Warning};
use crate::lexer::LocationBuiltin;
use crate::types::{
    AtomicOrder, BitField, DataChunk, DataReloc, DeclId, F80, FBinOp, FPred, FuncId, FxHashMap,
    FxHashSet, GlobalId, GlobalInit, IBinOp, IPred, Id, IdTable, LabelId, LangMode, Linkage,
    LoopId, ObjId, OverflowOp, RelocTarget, Std, StrEnc, SwitchId,
};

type Result<T> = std::result::Result<T, Error>;

// The constant value of a `constexpr` scalar object recorded at its
// declaration, for folding uses in constant expressions.
#[derive(Clone, Copy)]
enum CxConst {
    Int(i128, IntTy),
    Null,
}

// One binding in a lexical ordinary-identifier scope (N3220 6.2.3). Functions
// carry the composite type visible in that scope (6.2.7p4), keeping block-scope
// refinements from leaking past their block while sharing one `FuncId`.
#[derive(Clone)]
enum ScopeEntry {
    Obj(ObjId),
    ProtoParam(DeclId),
    Func { id: FuncId, ty: QFuncTy },
    // A typedef name and the (already resolved) type it denotes (6.7.2).
    Typedef(CType),
    // An enumerator constant (6.7.2.2): its mathematical value and the
    // integer type it has in this scope; `deprecated` carries an
    // `__attribute__((deprecated))` (with its message, if any).
    Enum { value: i128, ty: IntTy, deprecated: Option<Option<String>> },
    // an object of static storage duration, with the type visible here
    Static { id: GlobalId, ty: CType },
    // Underspecified `auto` object while checking its own initializer (6.7.10).
    AutoSelf,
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
    // false for `()` before C23 and for old-style definitions: calls through
    // such a type pass default-promoted arguments unchecked (6.5.2.2p6)
    prototyped: bool,
    // an old-style (K&R) definition is in this entity's history: `params`
    // are its declared types (or a prototype composited with them), and the
    // entity signature carries their promoted forms (see `erase_func_ty`)
    kr: bool,
}

// The type a value of `ty` has after the default argument promotions
// (6.3.1.1p2, 6.5.2.2p7): integer promotions, `float` to `double`;
// enumerations, `long double`, pointers and aggregates pass unchanged
// (an enumeration's value travels as its underlying type, which arrival
// erasure already gives it).
fn promoted_param_ty(ty: &CType) -> CType {
    match ty.unqual_top() {
        CType::Int(i) => CType::Int(i.promote()),
        CType::Float => CType::Double,
        _ => ty.clone(),
    }
}

impl QFuncTy {
    // The function type a designator of this entity has (6.3.2.1p4): what
    // `sizeof` rejects and function-to-pointer conversion points to.
    fn func_ty(&self) -> FuncTy {
        FuncTy {
            ret: self.ret.clone().unwrap_or(CType::Void),
            params: self.params.clone(),
            varargs: self.varargs,
            prototyped: self.prototyped,
        }
    }

    // The composite type of two declarations of one function (6.2.7p3).
    // `self_defined`/`other_defined` matter only against a `()` definition:
    // it fixes the parameter count at zero, so it composes only with `(void)`
    // (and another `()`), never with a parameter list. A `()` that is not a
    // definition composes with a prototype whose parameter types the default
    // promotions leave unchanged (6.7.6.3p15); a K&R definition composes with
    // a prototype by the order-dependent rule at the mixed branch below. The
    // prototype, where one side has it,
    // is the composite (but an old-style definition in the history stays
    // marked, so the entity keeps receiving promoted arrivals).
    fn composite(&self, self_defined: bool, other: &Self, other_defined: bool) -> Option<Self> {
        let ret = match (&self.ret, &other.ret) {
            (None, None) => None,
            (Some(a), Some(b)) => Some(a.composite(b)?),
            _ => return None,
        };
        let make = |params: Vec<CType>, varargs: bool, prototyped: bool, kr: bool| Self {
            ret: ret.clone(),
            params,
            varargs,
            prototyped,
            kr,
        };
        if self.varargs != other.varargs && self.prototyped && other.prototyped {
            return None;
        }
        match (self.prototyped, other.prototyped) {
            (true, true) => {
                if self.params.len() != other.params.len() {
                    return None;
                }
                let params = self
                    .params
                    .iter()
                    .zip(&other.params)
                    .map(|(a, b)| a.composite(b))
                    .collect::<Option<Vec<_>>>()?;
                Some(make(params, self.varargs, true, self.kr || other.kr))
            }
            (false, false) => match (self.kr, other.kr) {
                (false, false) => Some(make(Vec::new(), false, false, false)),
                (true, false) => Some(make(self.params.clone(), false, false, true)),
                (false, true) => Some(make(other.params.clone(), false, false, true)),
                (true, true) => {
                    if self.params.len() != other.params.len() {
                        return None;
                    }
                    let params = self
                        .params
                        .iter()
                        .zip(&other.params)
                        .map(|(a, b)| a.composite(b))
                        .collect::<Option<Vec<_>>>()?;
                    Some(make(params, false, false, true))
                }
            },
            _ => {
                // `kr_is_new`: the prototype is the older declaration and the
                // K&R definition the newer one. The two orders differ in gcc
                // and clang: a definition declared against an existing
                // prototype may match it by the declared type or its promoted
                // form, but a prototype declared after the definition must
                // match the promoted form exactly. A variadic prototype
                // likewise composes only when it came first.
                let (proto, unproto, unproto_defined, kr_is_new) = if self.prototyped {
                    (self, other, other_defined, true)
                } else {
                    (other, self, self_defined, false)
                };
                if unproto.kr && !proto.kr {
                    if (!kr_is_new && proto.varargs) || proto.params.len() != unproto.params.len() {
                        return None;
                    }
                    let ok = proto.params.iter().zip(&unproto.params).all(|(p, d)| {
                        promoted_param_ty(d).composite(p).is_some()
                            || (kr_is_new && d.composite(p).is_some())
                    });
                    // When the prototype is the older declaration
                    // (kr_is_new), the composite is a plain prototype:
                    // calls convert to its parameter types and the
                    // definition receives those arrivals, so no
                    // promotion is applied at either end. When the
                    // K&R definition is older, the prototype had to
                    // match the promoted forms, and arrivals stay
                    // promoted.
                    ok.then(|| make(proto.params.clone(), proto.varargs, true, !kr_is_new))
                } else if proto.params.is_empty() && !proto.varargs {
                    Some(make(Vec::new(), false, true, proto.kr))
                } else if unproto_defined || proto.varargs {
                    None
                } else if proto.params.iter().all(|p| promoted_param_ty(p) == *p) {
                    Some(make(proto.params.clone(), proto.varargs, true, proto.kr))
                } else {
                    None
                }
            }
        }
    }
}

// Lexical scope stack for C's ordinary identifier name space (N3220 6.2.3):
// scope 0 is file scope and persists across the translation unit; prototype,
// function-body, block, and `for`-clause scopes nest above it (6.2.1).
struct OrdinaryScopes {
    scopes: Vec<FxHashMap<String, ScopeEntry>>,
    // Parallel stack: `deprecated` messages for typedef names bound in
    // each scope (a typedef binding's `ScopeEntry::Typedef` carries only
    // the type). Presence of the name means deprecated.
    deprecated_typedefs: Vec<FxHashMap<String, Option<String>>>,
    // Parallel stack: `format` attributes for function-pointer typedef
    // names bound in each scope.
    format_typedefs: Vec<FxHashMap<String, FormatAttr>>,
}

impl Default for OrdinaryScopes {
    fn default() -> Self {
        // gcc's predeclared `__builtin_va_list`: SysV's `__va_list_tag[1]`
        let va_list = CType::Array(Box::new(CType::VaListTag), Some(1));
        let builtins = FxHashMap::from_iter([
            (VA_LIST.to_owned(), ScopeEntry::Typedef(va_list)),
            (NULLPTR_T.to_owned(), ScopeEntry::Typedef(CType::Nullptr)),
            (
                INT128_T.to_owned(),
                ScopeEntry::Typedef(CType::Int(IntTy::Int128)),
            ),
            (
                UINT128_T.to_owned(),
                ScopeEntry::Typedef(CType::Int(IntTy::UInt128)),
            ),
        ]);
        Self {
            scopes: vec![builtins],
            deprecated_typedefs: vec![FxHashMap::default()],
            format_typedefs: vec![FxHashMap::default()],
        }
    }
}

impl OrdinaryScopes {
    fn push(&mut self) {
        self.scopes.push(FxHashMap::default());
        self.deprecated_typedefs.push(FxHashMap::default());
        self.format_typedefs.push(FxHashMap::default());
    }

    fn pop(&mut self) {
        debug_assert!(self.scopes.len() > 1, "cannot pop file scope");
        self.scopes.pop();
        self.deprecated_typedefs.pop();
        self.format_typedefs.pop();
    }

    fn bind_format_typedef(&mut self, name: &str, attr: FormatAttr) {
        self.format_typedefs
            .last_mut()
            .unwrap()
            .insert(name.to_owned(), attr);
    }

    fn format_typedef(&self, name: &str) -> Option<FormatAttr> {
        self.format_typedefs
            .iter()
            .rev()
            .find_map(|s| s.get(name).copied())
    }

    fn bind_deprecated_typedef(&mut self, name: &str, msg: Option<String>) {
        self.deprecated_typedefs
            .last_mut()
            .unwrap()
            .insert(name.to_owned(), msg);
    }

    fn deprecated_typedef(&self, name: &str) -> Option<&Option<String>> {
        self.deprecated_typedefs
            .iter()
            .rev()
            .find_map(|s| s.get(name))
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

    // Overwrite a binding made moments ago in this same scope: an enum
    // definition first binds its enumerators with their in-braces types,
    // then settles them to their outside types once the enum completes.
    fn replace(&mut self, name: String, entry: ScopeEntry) {
        let prev = self.scopes.last_mut().unwrap().insert(name, entry);
        debug_assert!(prev.is_some(), "caller bound placeholder before replacing");
    }

    fn bind_func(&mut self, name: String, id: FuncId, ty: QFuncTy) {
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name, ScopeEntry::Func { id, ty });
    }

    // Like `bind_func`: a redeclaration of the same entity in one scope
    // replaces the binding with the refined (composite) type.
    fn bind_static(&mut self, name: String, id: GlobalId, ty: CType) {
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name, ScopeEntry::Static { id, ty });
    }
}

// One binding in the tag name space (N3220 6.2.3): struct and union tags
// (enum tags join them in the same name space).
#[derive(Clone)]
enum TagEntry {
    Record(RecordRef),
    Enum(EnumRef),
}

// One enumerator after evaluation: its name in the ordinary name space
// and its mathematical value (outside the 64-bit canonical form, so an
// `unsigned long long` maximum stays positive).
struct EvalEnum {
    name: String,
    value: i128,
    u128_high: bool,
}

// Lexical scopes of the tag name space, pushed and popped with the
// ordinary scopes (6.2.1p4): scope 0 is file scope.
struct TagScopes {
    scopes: Vec<FxHashMap<String, TagEntry>>,
}

impl Default for TagScopes {
    fn default() -> Self {
        Self { scopes: vec![FxHashMap::default()] }
    }
}

impl TagScopes {
    fn lookup(&self, tag: &str) -> Option<&TagEntry> {
        self.scopes.iter().rev().find_map(|s| s.get(tag))
    }

    fn lookup_current(&self, tag: &str) -> Option<&TagEntry> {
        self.scopes.last().unwrap().get(tag)
    }

    fn bind(&mut self, tag: String, entry: TagEntry) {
        self.scopes.last_mut().unwrap().insert(tag, entry);
    }
}

// Enclosing structured control-flow construct for `break`, `continue`, `case`,
// and `default` resolution (N3220 6.8.4.2, 6.8.6.2, 6.8.6.3).
enum CfEntry {
    Loop(LoopId),
    Switch(SwitchAcc),
    StmtExpr,
}

// Per-switch accumulator: its id, promoted controlling type, converted case
// values seen so far (for duplicate detection), and whether `default` appeared.
struct SwitchAcc {
    id: SwitchId,
    ty: IntTy,
    // a wide (>32) narrow bit-field discriminant type: case labels
    // convert to it (wrap at its width) before dispatch
    narrow: Option<NarrowBits>,
    // order-preserving u128 keys (signed values flip bit 127)
    ranges: BTreeMap<u128, u128>,
    has_default: bool,
    // the variably modified identifiers in scope at the `switch`
    vm_depth: usize,
}

fn switch_order_key(v: i128, ty: IntTy) -> u128 {
    if ty.is_signed() {
        (v as u128) ^ (1u128 << 127)
    } else {
        v as u128
    }
}

fn insert_case_range(
    acc: &mut SwitchAcc,
    lo_raw: i128,
    hi_raw: i128,
    lo: u128,
    hi: u128,
    span: &Span,
) -> Result<()> {
    let overlaps_prev = acc
        .ranges
        .range(..=lo)
        .next_back()
        .is_some_and(|(_, &prev_hi)| prev_hi >= lo);
    let overlaps_next = acc
        .ranges
        .range(lo..)
        .next()
        .is_some_and(|(&next_lo, _)| next_lo <= hi);
    if overlaps_prev || overlaps_next {
        return Err(if lo == hi {
            span.clone()
                .into_error(anyhow!("duplicate case value `{lo_raw}`"))
        } else {
            span.clone().into_error(anyhow!(
                "duplicate (or overlapping) case range `{lo_raw} ... {hi_raw}`"
            ))
        });
    }
    acc.ranges.insert(lo, hi);
    Ok(())
}

// ----- integer constant expression folding (N3220 6.6) ---------------------

// Folded ICE state carried alongside every checked expression so runtime
// expressions, array bounds, and `case` labels share one folding rule without
// walking the checked tree a second time. Stored in canonical 128-bit form
// (signed types sign-extended, unsigned types zero-extended).
enum ConstVal {
    Known(i128),
    Ub(Error),
    UntakenOnly,
    NotIce,
}

fn convert_int_const(v: i128, from: ScalarTy, to: IntTy) -> i128 {
    if to == IntTy::Bool {
        return i128::from(v != 0);
    }
    // GCC x86-64 sign-extends 64-bit pointers when casting to 128-bit integers.
    if from == ScalarTy::Ptr && to.bits() == 128 {
        return to.wrap_const(i128::from(v as i64));
    }
    to.wrap_const(v)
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

    // The truth value when this is a known constant, for dead-code
    // recognition (`if (0)`, `0 && ...`): `None` when not known.
    fn truth(&self) -> Option<bool> {
        match self {
            Self::Known(v) => Some(*v != 0),
            _ => None,
        }
    }

    fn into_ice(self) -> Result<Option<i128>> {
        match self {
            Self::Known(v) => Ok(Some(v)),
            Self::Ub(err) => Err(err),
            Self::UntakenOnly | Self::NotIce => Ok(None),
        }
    }

    fn convert(self, from: ScalarTy, to: ScalarTy) -> Self {
        let Some(to_int) = to.int() else {
            return Self::NotIce;
        };
        match self {
            Self::Known(v) => Self::Known(convert_int_const(v, from, to_int)),
            other => other,
        }
    }

    fn int_un(self, op: IntUnOp, ty: IntTy, span: &Span) -> Self {
        let Self::Known(v) = self else {
            return self;
        };
        match op {
            IntUnOp::Neg if ty.is_signed() => exact_int_opt(v.checked_neg(), ty, span),
            IntUnOp::Neg => Self::Known(ty.wrap_const((v as u128).wrapping_neg() as i128)),
            IntUnOp::BitNot => Self::Known(ty.wrap_const(!v)),
        }
    }

    fn log_not(self) -> Self {
        match self {
            Self::Known(v) => Self::Known(i128::from(v == 0)),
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
        Self::Known(i128::from(pred.eval_128(a, b)))
    }

    fn int_bin(self, rhs: Self, op: IBinOp, ty: IntTy, rhs_ty: IntTy, span: &Span) -> Self {
        let (a, b) = match (self, rhs) {
            (Self::NotIce, _) | (_, Self::NotIce) => return Self::NotIce,
            (Self::UntakenOnly, _) | (_, Self::UntakenOnly) => return Self::UntakenOnly,
            (Self::Ub(e), _) | (_, Self::Ub(e)) => return Self::Ub(e),
            (Self::Known(a), Self::Known(b)) => (a, b),
        };
        let wrap = |v: i128| ty.wrap_const(v);
        let ub = |msg: String| Self::Ub(span.clone().into_error(anyhow!("{msg}")));
        match op {
            IBinOp::Shl | IBinOp::AShr | IBinOp::LShr => {
                if (rhs_ty.is_signed() && b < 0) || (b as u128) >= u128::from(ty.precision()) {
                    return ub(format!("shift count `{b}` is out of range for `{ty}`"));
                }
                let shift = b as u32;
                match op {
                    // gcc folds a signed left shift whose result overflows
                    // (or whose operand is negative) by wrapping, even
                    // under -pedantic-errors, unlike add/mul overflow
                    IBinOp::Shl => Self::Known(wrap(a.wrapping_shl(shift))),
                    IBinOp::AShr => Self::Known(a >> shift),
                    IBinOp::LShr => Self::Known(((a as u128) >> shift) as i128),
                    _ => unreachable!(),
                }
            }
            IBinOp::SDiv | IBinOp::UDiv | IBinOp::SRem | IBinOp::URem if b == 0 => {
                ub("division by zero".into())
            }
            // `a % b` is undefined exactly when `a / b` overflows (6.5.5p6)
            IBinOp::SDiv | IBinOp::SRem => {
                let q = a.checked_div(b);
                if let Self::Ub(err) = exact_int_opt(q, ty, span) {
                    return Self::Ub(err);
                }
                Self::Known(if op == IBinOp::SDiv {
                    q.unwrap()
                } else {
                    a % b
                })
            }
            IBinOp::UDiv => Self::Known(wrap(((a as u128) / (b as u128)) as i128)),
            IBinOp::URem => Self::Known(wrap(((a as u128) % (b as u128)) as i128)),
            IBinOp::Add if ty.is_signed() => exact_int_opt(a.checked_add(b), ty, span),
            IBinOp::Sub if ty.is_signed() => exact_int_opt(a.checked_sub(b), ty, span),
            IBinOp::Mul if ty.is_signed() => exact_int_opt(a.checked_mul(b), ty, span),
            IBinOp::Add => Self::Known(wrap((a as u128).wrapping_add(b as u128) as i128)),
            IBinOp::Sub => Self::Known(wrap((a as u128).wrapping_sub(b as u128) as i128)),
            IBinOp::Mul => Self::Known(wrap((a as u128).wrapping_mul(b as u128) as i128)),
            IBinOp::And => Self::Known(wrap(a & b)),
            IBinOp::Or => Self::Known(wrap(a | b)),
            IBinOp::Xor => Self::Known(wrap(a ^ b)),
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
                    Self::Known(i128::from(a != 0))
                } else {
                    match rhs {
                        Self::Known(b) => Self::Known(i128::from(b != 0)),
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

// A floating constant cast to an integer type (6.6p6): truncated toward zero
// (6.3.1.4p1), undefined when the result does not fit; to `bool` it is the
// `!= 0` test instead (6.3.1.2).
fn fold_float_cast(value: f64, to: IntTy, span: &Span) -> ConstVal {
    if to == IntTy::Bool {
        return ConstVal::Known(i128::from(value != 0.0));
    }
    if let Some(v) = float_to_int(value, to) {
        return ConstVal::Known(v);
    }
    ConstVal::Ub(span.clone().into_error(anyhow!(
        "floating constant `{value}` is out of range of `{to}`"
    )))
}

// `fold_float_cast` for a `long double` constant, read exactly as `f80`.
fn fold_long_double_cast(value: F80, to: IntTy, span: &Span) -> ConstVal {
    if to == IntTy::Bool {
        return ConstVal::Known(i128::from(!value.is_zero()));
    }
    match value
        .trunc_int128()
        .and_then(|(neg, mag)| to.from_signed_mag(neg, mag))
    {
        Some(v) => ConstVal::Known(v),
        None => ConstVal::Ub(
            span.clone()
                .into_error(anyhow!("`long double` constant is out of range of `{to}`")),
        ),
    }
}

fn exact_int_opt(r: Option<i128>, ty: IntTy, span: &Span) -> ConstVal {
    if let Some(r) = r
        && ty.wrap_const(r) == r
    {
        ConstVal::Known(r)
    } else {
        ConstVal::Ub(span.clone().into_error(anyhow!(
            "integer overflow in constant expression of type `{ty}`"
        )))
    }
}

// The type argument of an overflow predicate contributes only side effects.
fn overflow_type_has_effects(expr: &ValExpr) -> bool {
    fn address_has_effects(place: &Place) -> bool {
        match place.kind() {
            PlaceKind::Local(_) | PlaceKind::Static(_) => false,
            PlaceKind::Deref(ptr) => overflow_type_has_effects(ptr),
            PlaceKind::Member { base, .. } | PlaceKind::BitField { base, .. } => {
                address_has_effects(base)
            }
            PlaceKind::Agg(_) => true,
        }
    }
    match expr.kind() {
        ValExprKind::Load(place) => {
            place.volatile() || place.atomic() || address_has_effects(place)
        }
        ValExprKind::AddrOf(place) | ValExprKind::ArrayDecay(place) => address_has_effects(place),
        ValExprKind::IntLit(_) | ValExprKind::FuncAddr(_) => false,
        ValExprKind::Convert(inner) if !inner.ty().is_float() => overflow_type_has_effects(inner),
        ValExprKind::IntUn { expr, .. } | ValExprKind::LogNot(expr) => {
            overflow_type_has_effects(expr)
        }
        ValExprKind::IntBin { lhs, rhs, .. }
        | ValExprKind::Cmp { lhs, rhs, .. }
        | ValExprKind::Logic { lhs, rhs, .. } => {
            overflow_type_has_effects(lhs) || overflow_type_has_effects(rhs)
        }
        ValExprKind::PtrStep { ptr, index, .. } => {
            overflow_type_has_effects(ptr) || overflow_type_has_effects(index)
        }
        _ => true,
    }
}

// A deferred object-size query can inspect ordinary values and addresses.
// Restrict its operand to expressions that can be discarded without
// executing a call, accessing volatile or indirect memory, or trapping.
fn object_size_operand(expr: &ValExpr) -> bool {
    fn address(place: &Place) -> bool {
        match place.kind() {
            PlaceKind::Local(_) | PlaceKind::Static(_) => true,
            PlaceKind::Deref(ptr) => object_size_operand(ptr),
            PlaceKind::Member { base, .. } => address(base),
            _ => false,
        }
    }
    match expr.kind() {
        ValExprKind::Load(place) => {
            matches!(place.kind(), PlaceKind::Local(_)) && !place.volatile() && !place.atomic()
        }
        ValExprKind::AddrOf(place) | ValExprKind::ArrayDecay(place) => address(place),
        ValExprKind::IntLit(_) => true,
        ValExprKind::Inline(crate::types::InlineOp::ObjectSize { .. }, _) => true,
        ValExprKind::Convert(inner) if !inner.ty().is_float() => object_size_operand(inner),
        ValExprKind::IntUn { expr, .. } | ValExprKind::LogNot(expr) => object_size_operand(expr),
        ValExprKind::IntBin { op, lhs, rhs }
            if !matches!(
                op,
                IBinOp::SDiv | IBinOp::UDiv | IBinOp::SRem | IBinOp::URem
            ) =>
        {
            object_size_operand(lhs) && object_size_operand(rhs)
        }
        ValExprKind::Cmp { lhs, rhs, .. } | ValExprKind::Logic { lhs, rhs, .. } => {
            object_size_operand(lhs) && object_size_operand(rhs)
        }
        ValExprKind::PtrStep { ptr, index, .. } => {
            object_size_operand(ptr) && object_size_operand(index)
        }
        ValExprKind::Cond { cond, then, els } => {
            object_size_operand(cond) && object_size_operand(then) && object_size_operand(els)
        }
        _ => false,
    }
}

// Whether a `__builtin_constant_p` operand may be deferred to the IR
// constant probe (resolved after SCCP in `resolve_object_sizes`): a
// side-effect-free scalar computation over loads and literals, as
// for object-size queries but including globals and floating-point
// operations, and never address forms (`__builtin_constant_p(&x)`
// is 0 in gcc, probe or not — an address SCCP leaves non-constant
// resolves to 0 either way, so excluding them only keeps the probe
// for values that could fold).
fn constant_probeable(expr: &ValExpr) -> bool {
    match expr.kind() {
        ValExprKind::Load(place) => {
            matches!(place.kind(), PlaceKind::Local(_) | PlaceKind::Static(_))
                && !place.volatile()
                && !place.atomic()
        }
        ValExprKind::IntLit(_)
        | ValExprKind::FloatLit(_)
        | ValExprKind::LongDoubleLit(_)
        | ValExprKind::Float128Lit(_)
        | ValExprKind::Float16Lit(_) => true,
        ValExprKind::Convert(inner) => constant_probeable(inner),
        ValExprKind::IntUn { expr, .. }
        | ValExprKind::LogNot(expr)
        | ValExprKind::FloatNeg(expr) => constant_probeable(expr),
        ValExprKind::IntBin { lhs, rhs, .. }
        | ValExprKind::Cmp { lhs, rhs, .. }
        | ValExprKind::Logic { lhs, rhs, .. }
        | ValExprKind::FloatBin { lhs, rhs, .. }
        | ValExprKind::FloatCmp { lhs, rhs, .. } => {
            constant_probeable(lhs) && constant_probeable(rhs)
        }
        ValExprKind::Cond { cond, then, els } => {
            constant_probeable(cond) && constant_probeable(then) && constant_probeable(els)
        }
        _ => false,
    }
}

// The compatible type of an unfixed enumeration (6.7.2.2, gcc's choice):
// the smallest unsigned type holding every value when none is negative,
// else the smallest signed type holding them all. Values needing more
// than 64 bits on either side fall back to `unsigned long long`, whose
// wrap-around is what clang does there (gcc's `__int128` is out of scope).
// The smallest integer type holding a packed enum's values (gcc):
// unsigned when all values are nonnegative, signed otherwise.
fn packed_enum_underlying(values: &[i128], has_u128_high: bool) -> IntTy {
    if has_u128_high {
        return IntTy::UInt128;
    }
    let lo = *values.iter().min().unwrap_or(&0);
    let hi = *values.iter().max().unwrap_or(&0);
    let fits = |t: IntTy| t.fits_signed(lo) && t.fits_signed(hi);
    if lo < 0 {
        [
            IntTy::SChar,
            IntTy::Short,
            IntTy::Int,
            IntTy::Long,
            IntTy::LongLong,
            IntTy::Int128,
        ]
        .into_iter()
        .find(|t| fits(*t))
        .unwrap_or(IntTy::Int128)
    } else {
        [
            IntTy::UChar,
            IntTy::UShort,
            IntTy::UInt,
            IntTy::ULong,
            IntTy::ULongLong,
            IntTy::UInt128,
        ]
        .into_iter()
        .find(|t| fits(*t))
        .unwrap_or(IntTy::UInt128)
    }
}

fn enum_compatible(values: &[i128], has_u128_high: bool) -> IntTy {
    if has_u128_high {
        return IntTy::UInt128;
    }
    let lo = *values.iter().min().unwrap_or(&0);
    let hi = *values.iter().max().unwrap_or(&0);
    let fits = |t: IntTy| t.fits_signed(lo) && t.fits_signed(hi);
    if lo >= 0 {
        [IntTy::UInt, IntTy::ULong, IntTy::ULongLong, IntTy::UInt128]
            .into_iter()
            .find(|t| fits(*t))
            .unwrap_or(IntTy::UInt128)
    } else {
        [IntTy::Int, IntTy::Long, IntTy::LongLong, IntTy::Int128]
            .into_iter()
            .find(|t| fits(*t))
            .unwrap_or(IntTy::Int128)
    }
}

// The type an enumerator has inside its own braces (6.7.2.2): the fixed
// underlying type of its enum, else `int` when its value fits there, else
// the type of its value expression (or its compatible type, for an
// implicit value). Outside the braces `complete_enum` settles every
// enumerator to `int`, the compatible type, or the fixed type.
fn enum_inside_ty(fixed: Option<IntTy>, value: i128, expr_ty: Option<IntTy>) -> IntTy {
    if let Some(f) = fixed {
        return f;
    }
    let is_u128_high = expr_ty == Some(IntTy::UInt128) && value < 0;
    if !is_u128_high && IntTy::Int.fits_signed(value) {
        return IntTy::Int;
    }
    match expr_ty {
        Some(t) => t.promote(),
        None => enum_compatible(&[value], is_u128_high),
    }
}

// ----- expression output sink: emit checked IR or fold/type without IR -----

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
    // `ScalarTy::Float`, `ScalarTy::Double`, or `ScalarTy::LongDouble`
    Float(ScalarTy),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FpClassBuiltin {
    Classify,
    Nan,
    Inf,
    InfSign,
    Finite,
    Normal,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GenericBitBuiltin {
    Clz,
    Ctz,
    Clrsb,
    Ffs,
    Popcount,
    Parity,
    Ceil,
    Floor,
    Width,
    CountZeros,
    FirstLeadingOne,
    FirstLeadingZero,
    FirstTrailingOne,
    FirstTrailingZero,
    Single,
    LeadingOnes,
    TrailingOnes,
    RotateLeft,
    RotateRight,
}

fn generic_bit_builtin(name: &str) -> Option<GenericBitBuiltin> {
    use GenericBitBuiltin::*;
    Some(match name {
        "__builtin_clzg" | "__builtin_stdc_leading_zeros" => Clz,
        "__builtin_ctzg" | "__builtin_stdc_trailing_zeros" => Ctz,
        "__builtin_clrsbg" | "__builtin_clrsb" | "__builtin_clrsbl" | "__builtin_clrsbll" => Clrsb,
        "__builtin_ffsg" => Ffs,
        "__builtin_popcountg" | "__builtin_stdc_count_ones" => Popcount,
        "__builtin_parityg" => Parity,
        "__builtin_stdc_bit_ceil" => Ceil,
        "__builtin_stdc_bit_floor" => Floor,
        "__builtin_stdc_bit_width" => Width,
        "__builtin_stdc_count_zeros" => CountZeros,
        "__builtin_stdc_first_leading_one" => FirstLeadingOne,
        "__builtin_stdc_first_leading_zero" => FirstLeadingZero,
        "__builtin_stdc_first_trailing_one" => FirstTrailingOne,
        "__builtin_stdc_first_trailing_zero" => FirstTrailingZero,
        "__builtin_stdc_has_single_bit" => Single,
        "__builtin_stdc_leading_ones" => LeadingOnes,
        "__builtin_stdc_trailing_ones" => TrailingOnes,
        "__builtin_stdc_rotate_left" => RotateLeft,
        "__builtin_stdc_rotate_right" => RotateRight,
        _ => return None,
    })
}

fn generic_bit_expr(
    op: GenericBitBuiltin,
    x: ValExpr,
    extra: Option<ValExpr>,
    width: u32,
    ret: IntTy,
    stdc: bool,
    span: &Span,
) -> ValExpr {
    use GenericBitBuiltin::*;
    let wide128 = width > 64;
    let wide = width > 32;
    let unsigned = if wide128 {
        IntTy::UInt128
    } else if wide {
        IntTy::ULong
    } else {
        IntTy::UInt
    };
    let mask = (u128::MAX >> (128 - width)) as i128;
    let u = |n| ValExpr::int_lit(n, unsigned, span.clone());
    let i = |n| ValExpr::int_lit(n, IntTy::Int, span.clone());
    let bin = |op, a, b| ValExpr::int_bin(op, a, b, span.clone());
    let x = ValExpr::convert(x, ScalarTy::Int(unsigned), span.clone());
    let x = if width == unsigned.bits() {
        x
    } else {
        bin(IBinOp::And, x, u(mask))
    };
    let cmp = |op, a, b| ValExpr::cmp(op, a, b, span.clone());
    let choose = |test, yes, no| ValExpr::cond(test, yes, no, span.clone());
    let nonzero = |a| cmp(IPred::Ne, a, u(0));
    let complement = |a| bin(IBinOp::Xor, a, u(mask));
    let split128 = |a: ValExpr| {
        let hi = ValExpr::convert(
            bin(IBinOp::LShr, a.clone(), i(64)),
            ScalarTy::Int(IntTy::ULong),
            span.clone(),
        );
        let lo = ValExpr::convert(a, ScalarTy::Int(IntTy::ULong), span.clone());
        (hi, lo)
    };
    let u64_zero = || ValExpr::int_lit(0, IntTy::ULong, span.clone());
    let clz = |a: ValExpr| {
        let count = if wide128 {
            let (hi, lo) = split128(a);
            let hi_nz = cmp(IPred::Ne, hi.clone(), u64_zero());
            let hi_c = ValExpr::bit_op(BitOp::Clz64, hi, IntTy::Int, span.clone());
            let lo_c = bin(
                IBinOp::Add,
                i(64),
                ValExpr::bit_op(BitOp::Clz64, lo, IntTy::Int, span.clone()),
            );
            choose(hi_nz, hi_c, lo_c)
        } else {
            let op = if wide { BitOp::Clz64 } else { BitOp::Clz32 };
            ValExpr::bit_op(op, a, IntTy::Int, span.clone())
        };
        bin(IBinOp::Sub, count, i(i128::from(unsigned.bits() - width)))
    };
    let ctz = |a: ValExpr| {
        if wide128 {
            let (hi, lo) = split128(a);
            let lo_nz = cmp(IPred::Ne, lo.clone(), u64_zero());
            let lo_c = ValExpr::bit_op(BitOp::Ctz64, lo, IntTy::Int, span.clone());
            let hi_c = bin(
                IBinOp::Add,
                i(64),
                ValExpr::bit_op(BitOp::Ctz64, hi, IntTy::Int, span.clone()),
            );
            choose(lo_nz, lo_c, hi_c)
        } else {
            let op = if wide { BitOp::Ctz64 } else { BitOp::Ctz32 };
            ValExpr::bit_op(op, a, IntTy::Int, span.clone())
        }
    };
    let pop = |a: ValExpr| {
        if wide128 {
            let (hi, lo) = split128(a);
            bin(
                IBinOp::Add,
                ValExpr::bit_op(BitOp::Popcount64, hi, IntTy::Int, span.clone()),
                ValExpr::bit_op(BitOp::Popcount64, lo, IntTy::Int, span.clone()),
            )
        } else {
            let op = if wide {
                BitOp::Popcount64
            } else {
                BitOp::Popcount32
            };
            ValExpr::bit_op(op, a, IntTy::Int, span.clone())
        }
    };
    let count = |a: ValExpr, leading: bool, fallback| {
        let found = if leading {
            clz(a.clone())
        } else {
            ctz(a.clone())
        };
        if let Some(fallback) = fallback {
            choose(nonzero(a), found, fallback)
        } else {
            found
        }
    };
    let w = i128::from(width);
    let val = match op {
        Clz | Ctz => count(x, op == Clz, extra.or_else(|| stdc.then(|| i(w)))),
        Clrsb => {
            let sign = u(1i128 << (width - 1));
            let negative = cmp(IPred::UGe, x.clone(), sign);
            let normal = choose(negative, complement(x.clone()), x);
            bin(IBinOp::Sub, count(normal, true, Some(i(w))), i(1))
        }
        Ffs | FirstLeadingOne | FirstLeadingZero | FirstTrailingOne | FirstTrailingZero => {
            let a = if matches!(op, FirstLeadingZero | FirstTrailingZero) {
                complement(x)
            } else {
                x
            };
            let leading = matches!(op, FirstLeadingOne | FirstLeadingZero);
            bin(IBinOp::Add, count(a, leading, Some(i(-1))), i(1))
        }
        Popcount => pop(x),
        Parity => bin(IBinOp::And, pop(x), i(1)),
        CountZeros => bin(IBinOp::Sub, i(w), pop(x)),
        Single => cmp(IPred::Eq, pop(x), i(1)),
        LeadingOnes | TrailingOnes => count(complement(x), op == LeadingOnes, Some(i(w))),
        Width => bin(IBinOp::Sub, i(w), count(x, true, Some(i(w)))),
        Floor => {
            let power = bin(IBinOp::Sub, i(w - 1), clz(x.clone()));
            choose(nonzero(x), bin(IBinOp::Shl, u(1), power), u(0))
        }
        Ceil => {
            let dec = bin(IBinOp::Sub, x.clone(), u(1));
            let power = bin(IBinOp::Sub, i(w), clz(dec));
            choose(
                cmp(IPred::ULe, x, u(1)),
                u(1),
                bin(IBinOp::Shl, u(1), power),
            )
        }
        RotateLeft | RotateRight => {
            let n = ValExpr::convert(extra.unwrap(), ScalarTy::Int(unsigned), span.clone());
            let wrap = |n| {
                if width.is_power_of_two() {
                    bin(IBinOp::And, n, u(w - 1))
                } else {
                    bin(IBinOp::URem, n, u(w))
                }
            };
            let n = wrap(n);
            let other = wrap(bin(IBinOp::Sub, u(w), n.clone()));
            let (left, right) = if op == RotateLeft {
                (n, other)
            } else {
                (other, n)
            };
            let high = bin(IBinOp::Shl, x.clone(), left);
            let low = bin(IBinOp::LShr, x, right);
            bin(IBinOp::And, bin(IBinOp::Or, high, low), u(mask))
        }
    };
    ValExpr::convert(val, ScalarTy::Int(ret), span.clone())
}

fn nan_builtin(name: &str) -> Option<(&'static str, ScalarTy, bool)> {
    use ScalarTy::*;
    Some(match name {
        "__builtin_nan" => ("nan", Double, false),
        "__builtin_nanf" => ("nanf", Float, false),
        "__builtin_nanl" => ("nanl", LongDouble, false),
        "__builtin_nans" => ("__builtin_nans", Double, true),
        "__builtin_nansf" => ("__builtin_nansf", Float, true),
        "__builtin_nansl" => ("__builtin_nansl", LongDouble, true),
        _ => return None,
    })
}

fn fold_nan_builtin(name: &str, args: &[Expr], span: &Span) -> Option<(ValExpr, CType)> {
    let (_, ty, signaling) = nan_builtin(name)?;
    let [Expr { kind: ExprKind::StrLit { value, enc: StrEnc::Plain }, .. }] = args else {
        return None;
    };
    let tag = value.split(|&byte| byte == 0).next()?;
    let tag = std::str::from_utf8(tag)
        .ok()?
        .trim_start_matches(|c: char| c.is_ascii_whitespace());
    let tag = tag.strip_prefix(['+', '-']).unwrap_or(tag);
    let (digits, radix) =
        if let Some(digits) = tag.strip_prefix("0x").or_else(|| tag.strip_prefix("0X")) {
            (digits, 16)
        } else if tag.starts_with('0') {
            (tag, 8)
        } else {
            (tag, 10)
        };
    let payload = digits.chars().try_fold(0u64, |n, ch| {
        Some(
            n.wrapping_mul(u64::from(radix))
                .wrapping_add(u64::from(ch.to_digit(radix)?)),
        )
    })?;
    let mantissa = |quiet_bit| {
        let quiet = 1u64 << quiet_bit;
        let payload = payload & (quiet - 1u64);
        if signaling {
            if payload == 0u64 { quiet >> 1 } else { payload }
        } else {
            payload | quiet
        }
    };
    let val = match ty {
        ScalarTy::LongDouble => ValExpr::long_double_lit(
            F80 { sign_exp: 0x7fff, mant: (1u64 << 63) | mantissa(62) },
            span.clone(),
        ),
        _ => {
            // Binary32 constants are carried in f64 with their payload in
            // the high mantissa bits. Narrowing restores the original bits.
            let bits = if ty == ScalarTy::Float {
                mantissa(22) << 29
            } else {
                mantissa(51)
            };
            ValExpr::float_lit(
                f64::from_bits(0x7ff0_0000_0000_0000u64 | bits),
                ty,
                span.clone(),
            )
        }
    };
    Some((val, float_ctype(ty)))
}

fn padding_object_bits(ty: &CType) -> u128 {
    u128::from(
        ty.layout()
            .expect("padding of a complete fixed-size object")
            .size,
    ) * 8
}

fn padding_validate_type(ty: &CType, span: &Span) -> Result<()> {
    match ty.unqual_top() {
        CType::Array(elem, _) | CType::Vla(elem, _) => padding_validate_type(elem, span)?,
        CType::Record(record) => {
            let def = record.0.def().expect("padding of a complete record");
            if def.flexible {
                let tail = def
                    .members
                    .last()
                    .and_then(|m| m.name.as_deref())
                    .unwrap_or("");
                return Err(span.clone().into_error(anyhow!(
                    "flexible array member `{tail}` does not have well defined padding bits"
                )));
            }
            for field in &def.members {
                padding_validate_type(&field.ty, span)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn padding_has_full_representation(ty: &CType) -> bool {
    match ty.unqual_top() {
        CType::Array(elem, _) | CType::Vla(elem, _) | CType::Complex(elem) => {
            padding_has_full_representation(elem)
        }
        CType::LongDouble | CType::Float64x | CType::Record(_) => false,
        _ => true,
    }
}

// Bits used by any member of a union must survive, even where they are
// padding in a different member. Recurse through the member definitions.
fn padding_live_bits(ty: &CType, base: u128, live: &mut Vec<(u128, u128)>) {
    match ty.unqual_top() {
        CType::Record(record) => {
            let fields = &record.0.def().unwrap().members;
            let width = padding_object_bits(ty);
            // A raw byte member often covers the entire union. In that case
            // sparse value ranges in other members cannot expose padding.
            if record.0.kind == RecordKind::Union
                && fields.iter().any(|field| {
                    field.bits.is_none()
                        && field.offset == 0
                        && padding_has_full_representation(&field.ty)
                        && padding_object_bits(&field.ty) == width
                })
            {
                live.push((base, base + width));
                return;
            }
            for field in fields {
                let start = base + u128::from(field.offset) * 8;
                if let Some(bits) = field.bits {
                    if !field.is_unnamed_bit_field() {
                        let start = start + u128::from(bits.shift);
                        live.push((start, start + u128::from(bits.width)));
                    }
                } else {
                    padding_live_bits(&field.ty, start, live);
                }
            }
        }
        CType::Array(elem, Some(count)) => {
            let stride = padding_object_bits(elem);
            if padding_has_full_representation(elem) {
                live.push((base, base + stride * u128::from(*count)));
            } else {
                let mut unit = Vec::new();
                padding_live_bits(elem, 0, &mut unit);
                if unit.is_empty() {
                    return;
                }
                unit.sort_unstable();
                let mut covered = 0;
                let full = unit.iter().all(|&(lo, hi)| {
                    let joined = lo <= covered;
                    covered = covered.max(hi);
                    joined
                }) && covered == stride;
                if full {
                    live.push((base, base + stride * u128::from(*count)));
                    return;
                }
                for i in 0..*count {
                    let start = base + u128::from(i) * stride;
                    live.extend(unit.iter().map(|&(lo, hi)| (start + lo, start + hi)));
                }
            }
        }
        CType::Complex(real) => {
            padding_live_bits(real, base, live);
            padding_live_bits(real, base + padding_object_bits(real), live);
        }
        // x87's 80-bit value occupies the first ten bytes of a 16-byte object.
        CType::LongDouble | CType::Float64x => live.push((base, base + 80)),
        _ => live.push((base, base + padding_object_bits(ty))),
    }
}

fn padding_address(base: &ValExpr, offset: ValExpr, span: &Span) -> ValExpr {
    if matches!(offset.kind(), ValExprKind::IntLit(0)) {
        return base.clone();
    }
    ValExpr::ptr_step(
        base.clone(),
        offset,
        PtrStepDir::Add,
        1,
        false,
        span.clone(),
    )
}

fn padding_store(addr: ValExpr, mask: u8, volatile: bool, span: &Span) -> checked::Stmt {
    let byte = ScalarTy::Int(IntTy::UChar);
    let mut place = Place::deref(addr);
    place.set_volatile(volatile);
    let keep = ValExpr::int_lit(i128::from(!mask), IntTy::UChar, span.clone());
    let value = if mask == 0xff {
        keep
    } else {
        let old = ValExpr::load(place.clone(), byte, span.clone());
        ValExpr::int_bin(IBinOp::And, old, keep, span.clone())
    };
    let assign = ValExpr::assign(place, value, span.clone());
    checked::Stmt::expr(VoidExpr::discard(assign, span.clone()), span.clone())
}

fn fp_class_builtin(name: &str) -> Option<(FpClassBuiltin, Option<ScalarTy>)> {
    use FpClassBuiltin::*;
    use ScalarTy::*;
    Some(match name {
        "__builtin_isnan" => (Nan, None),
        "__builtin_isnanf" => (Nan, Some(Float)),
        "__builtin_isnanl" => (Nan, Some(LongDouble)),
        "__builtin_isinf" => (Inf, None),
        "__builtin_isinf_sign" => (InfSign, None),
        "__builtin_isinff" => (Inf, Some(Float)),
        "__builtin_isinfl" => (Inf, Some(LongDouble)),
        "__builtin_isfinite" => (Finite, None),
        "__builtin_finite" => (Finite, Some(Double)),
        "__builtin_finitef" => (Finite, Some(Float)),
        "__builtin_finitel" => (Finite, Some(LongDouble)),
        "__builtin_isnormal" => (Normal, None),
        "__builtin_fpclassify" => (Classify, None),
        _ => return None,
    })
}

fn classify_type(ty: &CType, type_name: bool, span: Span) -> CheckedOptVal {
    let code = match ty.unatomic() {
        CType::Nullptr => -1,
        CType::Void => 0,
        CType::Enum(_) if type_name => 3,
        CType::Int(IntTy::Bool) if type_name => 4,
        CType::Int(_) | CType::Enum(_) => 1,
        CType::Ptr(_) => 5,
        CType::Float
        | CType::Double
        | CType::LongDouble
        | CType::Float16
        | CType::Float32
        | CType::Float32x
        | CType::Float64
        | CType::Float64x
        | CType::Float128 => 8,
        CType::Complex(_) => 9,
        CType::Func(_) => 10,
        CType::Record(r) if r.0.kind == RecordKind::Union => 13,
        CType::Record(_) | CType::VaListTag => 12,
        CType::Array(..) | CType::Vla(..) => 14,
        _ => unreachable!("unatomic removes qualifiers and atomic wrappers"),
    };
    CheckedOptVal::Val(CheckedVal::int(
        ValExpr::int_lit(code, IntTy::Int, span),
        ConstVal::Known(code),
    ))
}

// A statically known object for `__builtin_object_size`: the whole
// object's size, the offset of the analyzed place from its start, the
// (start, end) byte range of the innermost subobject the place lies in
// when spelled as one, and the place's type.
struct BosPlace {
    total: u64,
    offset: u64,
    sub: Option<(u64, u64)>,
    ty: CType,
}

enum BosPtr {
    Null,
    Known { place: BosPlace, pointee: CType },
    Unknown,
}

impl BosPtr {
    fn is_known(&self) -> bool {
        matches!(self, BosPtr::Known { .. })
    }
}

// The `_chk` family table: (glibc symbol, plain builtin, index of the
// object-size argument in the chk call, argument indices dropped for
// the plain call, (position, type) of parameters the chk signature
// inserts into the plain signature).
fn chk_spec(
    name: &str,
) -> Option<(
    &'static str,
    &'static str,
    usize,
    &'static [usize],
    Vec<(usize, IntTy)>,
)> {
    let size = IntTy::ULong;
    let flag = IntTy::Int;
    Some(match name {
        "__builtin___memcpy_chk" => ("__memcpy_chk", "__builtin_memcpy", 3, &[3], vec![(3, size)]),
        "__builtin___memmove_chk" => (
            "__memmove_chk",
            "__builtin_memmove",
            3,
            &[3],
            vec![(3, size)],
        ),
        "__builtin___mempcpy_chk" => (
            "__mempcpy_chk",
            "__builtin_mempcpy",
            3,
            &[3],
            vec![(3, size)],
        ),
        "__builtin___memset_chk" => ("__memset_chk", "__builtin_memset", 3, &[3], vec![(3, size)]),
        "__builtin___strcpy_chk" => ("__strcpy_chk", "__builtin_strcpy", 2, &[2], vec![(2, size)]),
        "__builtin___stpcpy_chk" => ("__stpcpy_chk", "__builtin_stpcpy", 2, &[2], vec![(2, size)]),
        "__builtin___strncpy_chk" => (
            "__strncpy_chk",
            "__builtin_strncpy",
            3,
            &[3],
            vec![(3, size)],
        ),
        "__builtin___stpncpy_chk" => (
            "__stpncpy_chk",
            "__builtin_stpncpy",
            3,
            &[3],
            vec![(3, size)],
        ),
        "__builtin___strcat_chk" => ("__strcat_chk", "__builtin_strcat", 2, &[2], vec![(2, size)]),
        "__builtin___strncat_chk" => (
            "__strncat_chk",
            "__builtin_strncat",
            3,
            &[3],
            vec![(3, size)],
        ),
        "__builtin___sprintf_chk" => (
            "__sprintf_chk",
            "__builtin_sprintf",
            2,
            &[1, 2],
            vec![(1, flag), (2, size)],
        ),
        "__builtin___snprintf_chk" => (
            "__snprintf_chk",
            "__builtin_snprintf",
            3,
            &[2, 3],
            vec![(2, flag), (3, size)],
        ),
        "__builtin___vsprintf_chk" => (
            "__vsprintf_chk",
            "__builtin_vsprintf",
            2,
            &[1, 2],
            vec![(1, flag), (2, size)],
        ),
        "__builtin___vsnprintf_chk" => (
            "__vsnprintf_chk",
            "__builtin_vsnprintf",
            3,
            &[2, 3],
            vec![(2, flag), (3, size)],
        ),
        _ => return None,
    })
}

// The `__builtin_object_size` answer for one analysis result and type:
// types 0/2 report the remaining size, 1/3 the subobject size (unknown
// is -1 for 0/1 and 0 for 2/3).
fn bos_bits(info: &BosPtr, otype: u64) -> i64 {
    match info {
        BosPtr::Null | BosPtr::Unknown => {
            if otype >= 2 {
                0
            } else {
                -1
            }
        }
        BosPtr::Known { place, .. } => match otype {
            0 | 2 => place.total.saturating_sub(place.offset) as i64,
            _ => match place.sub {
                Some((_, end)) => end.saturating_sub(place.offset) as i64,
                None => {
                    if otype == 3 {
                        0
                    } else {
                        -1
                    }
                }
            },
        },
    }
}

// A checked scalar value paired only with pointer-pointee metadata (present iff
// `ValExpr::ty(&val) == ScalarTy::Ptr`); integer types live solely in `val`.
struct CheckedVal {
    val: ValExpr,
    ptr: Option<PtrMeta>,
    // top-level qualifiers of this value's type (a cast may produce them;
    // lvalue conversion drops them, so ordinary loads have none)
    quals: Quals,
    const_val: ConstVal,
    // the narrow bit-field type of a bit-field's value (then `val` is that
    // value promoted to `int`): only `_Generic` and `sizeof` tell them apart
    bit_field: Option<NarrowBits>,
}

impl CheckedVal {
    fn int(val: ValExpr, const_val: ConstVal) -> Self {
        debug_assert!(ValExpr::ty(&val).int().is_some());
        Self { val, ptr: None, quals: Quals::NONE, const_val, bit_field: None }
    }

    fn ptr(val: ValExpr, pointee: CType, is_void_ptr_npc: bool) -> Self {
        debug_assert_eq!(ValExpr::ty(&val), ScalarTy::Ptr);
        debug_assert!(!is_void_ptr_npc || pointee == CType::Void);
        Self {
            val,
            ptr: Some(PtrMeta { pointee, is_void_ptr_npc, is_nullptr: false }),
            quals: Quals::NONE,
            const_val: ConstVal::NotIce,
            bit_field: None,
        }
    }

    // The `nullptr` constant: a known zero, so `!nullptr` folds as an integer
    // constant expression (6.6) while `nullptr` itself stays pointer-typed and
    // fails every integer-typed ICE context on its type.
    fn nullptr(val: ValExpr) -> Self {
        debug_assert_eq!(ValExpr::ty(&val), ScalarTy::Ptr);
        Self {
            val,
            ptr: Some(PtrMeta { pointee: CType::Void, is_void_ptr_npc: false, is_nullptr: true }),
            quals: Quals::NONE,
            const_val: ConstVal::Known(0),
            bit_field: None,
        }
    }

    fn from_scalar(val: ValExpr, ty: CType, const_val: ConstVal) -> Self {
        let quals = ty.quals();
        match ty.without_top_quals() {
            CType::Int(_)
            | CType::Enum(_)
            | CType::Float
            | CType::Double
            | CType::LongDouble
            | CType::Float32
            | CType::Float64
            | CType::Float32x
            | CType::Float64x
            | CType::Float128
            | CType::Float16 => Self { val, ptr: None, quals, const_val, bit_field: None },
            CType::Ptr(pointee) => Self {
                val,
                ptr: Some(PtrMeta { pointee: *pointee, is_void_ptr_npc: false, is_nullptr: false }),
                quals,
                const_val,
                bit_field: None,
            },
            CType::Nullptr => Self {
                val,
                ptr: Some(PtrMeta {
                    pointee: CType::Void,
                    is_void_ptr_npc: false,
                    is_nullptr: true,
                }),
                quals,
                const_val,
                bit_field: None,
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
        ValExpr::ty(&self.val)
    }

    fn span(&self) -> &Span {
        ValExpr::span(&self.val)
    }

    fn val_ty(&self) -> ValTy<'_> {
        match (self.scalar_ty(), &self.ptr) {
            (ScalarTy::Int(i), None) => ValTy::Int(i),
            (ScalarTy::Ptr, Some(p)) => ValTy::Ptr(&p.pointee),
            (
                f @ (ScalarTy::Float
                | ScalarTy::Double
                | ScalarTy::LongDouble
                | ScalarTy::Float32
                | ScalarTy::Float64
                | ScalarTy::Float32x
                | ScalarTy::Float64x
                | ScalarTy::Float128
                | ScalarTy::Float16),
                None,
            ) => ValTy::Float(f),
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
            ValTy::Float(f) => float_ctype(f),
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

    fn is_arithmetic(&self) -> bool {
        matches!(self.val_ty(), ValTy::Int(_) | ValTy::Float(_))
    }

    fn into_ptr(self) -> std::result::Result<(ValExpr, CType), CType> {
        match self.ptr {
            Some(p) => Ok((self.val, p.pointee)),
            None => Err(self.to_ctype()),
        }
    }
}

// Type of an lvalue before lvalue conversion or array decay (N3220 6.3.2.1).
// Where an array bound need not be an integer constant expression while a
// declarator is resolved (6.7.6.2p2), and what a variable bound means there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum VlaCtx {
    // file scope, members, static storage, type names: constants only
    #[default]
    Constant,
    // prototype scope: the bound is unevaluated, an unspecified `[*]`
    // (6.7.6.2p5)
    Proto,
    // a block-scope declaration: the bound is evaluated once, when the
    // declaration is reached
    Block,
}

// An array declarator's bound: constant (or omitted), or variable.
enum ArrayLen {
    Fixed(Option<u64>),
    Var(Option<ObjId>),
}

// A function designator rides along as `Func`: not an lvalue (6.3.2.1p1),
// but its place is the dereference of the function's address, so decay,
// `&`, and `*` treat it exactly like the other non-scalar designators.
enum PlaceTy {
    Scalar(CType),
    // a constant-length, incomplete or variable length array type, its
    // qualifiers its element's
    Array(CType),
    Func(FuncTy),
    Void,
    // a structure or union, qualifiers included (complete or not)
    Record(CType),
    // a complex object, qualifiers included: arithmetic, but held in
    // storage like an aggregate
    Complex(CType),
    // a GNU vector object, qualifiers included
    Vector(CType),
}

impl PlaceTy {
    fn from_object(ty: &CType) -> Self {
        match ty.unatomic() {
            array @ (CType::Array(..) | CType::Vla(..)) => Self::Array(array.clone()),
            CType::Void => Self::Void,
            CType::Record(_) | CType::VaListTag => Self::Record(ty.clone()),
            CType::Complex(_) => Self::Complex(ty.clone()),
            CType::Vector(..) => Self::Vector(ty.clone()),
            _ => Self::Scalar(ty.clone()),
        }
    }

    fn from_pointee(ty: CType) -> Self {
        match ty.unatomic() {
            CType::Void => Self::Void,
            array @ (CType::Array(..) | CType::Vla(..)) => Self::Array(array.clone()),
            CType::Record(_) | CType::VaListTag => Self::Record(ty),
            CType::Complex(_) => Self::Complex(ty),
            CType::Vector(..) => Self::Vector(ty),
            CType::Int(_)
            | CType::Enum(_)
            | CType::Ptr(_)
            | CType::Float
            | CType::Double
            | CType::LongDouble
            | CType::Float32
            | CType::Float64
            | CType::Float32x
            | CType::Float64x
            | CType::Float128
            | CType::Float16
            | CType::Nullptr => Self::Scalar(ty),
            CType::Func(sig) => Self::Func((**sig).clone()),
            CType::Qual(..) | CType::Aligned(..) | CType::Atomic(_) => {
                unreachable!("unatomic peels the wrapper")
            }
        }
    }

    // whether an access through a place of this type is a volatile access
    // (6.7.4p8): its lvalue type, or an array's element type, is volatile
    fn volatile(&self) -> bool {
        match self {
            Self::Scalar(ty) | Self::Record(ty) | Self::Complex(ty) | Self::Vector(ty) => {
                is_volatile_object(ty)
            }
            Self::Array(array) => is_volatile_object(array),
            Self::Func(_) | Self::Void => false,
        }
    }

    fn atomic(&self) -> bool {
        matches!(self, Self::Scalar(ty) | Self::Record(ty) | Self::Complex(ty) | Self::Vector(ty) if ty.is_atomic())
    }

    fn into_ctype(self) -> CType {
        match self {
            Self::Scalar(s)
            | Self::Record(s)
            | Self::Complex(s)
            | Self::Array(s)
            | Self::Vector(s) => s,
            Self::Func(sig) => CType::Func(Box::new(sig)),
            Self::Void => CType::Void,
        }
    }
}

struct CheckedPlace {
    place: Place,
    ty: PlaceTy,
    span: Span,
    // statements that initialize this place's storage before it is read,
    // taken, or assigned through: a compound literal's synthetic object
    prelude: Vec<checked::Stmt>,
    // the named object this place designates was declared `register`
    // (6.7.2p5): its address may not be taken, and a `register` array
    // may not decay (6.3.2.1p3). Dereferenced places are never register.
    register: bool,
    // false for a member of a non-lvalue structure (`f().m`, 6.5.3.4p3):
    // it designates storage but may be neither assigned nor addressed
    lvalue: bool,
}

struct CheckedVoid {
    expr: VoidExpr,
    const_void: ConstVoid,
}

// A checked structure or union expression and its unqualified type.
struct CheckedAgg {
    expr: AggExpr,
    ty: CType,
}

enum CheckedOptVal {
    Val(CheckedVal),
    Void(CheckedVoid),
    Agg(CheckedAgg),
}

enum ExtItem {
    Func(FuncHeader, Span),
    Obj(InitDeclarator),
}

enum CastTarget {
    Void,
    Scalar(CType),
}

// Enumerators and tags declared in a parameter list: in a definition they
// belong to the body's outermost scope (6.2.1p4), so `declare_func` hands
// them to `check_func_body`; a plain declaration's are discarded with the
// prototype scope.
struct ProtoEnums {
    enumerators: Vec<(String, ScopeEntry)>,
    tags: Vec<(String, TagEntry)>,
}

struct ProtoParam {
    decl: DeclId,
    // the type the parameter arrives as: the declared type normally, its
    // default-promoted form for an old-style definition
    ty: ParamTy,
    // whether the unadjusted parameter type was variably modified (including
    // an outermost VLA bound that array-to-pointer adjustment drops, 6.9.1p10)
    raw_vm: bool,
    // old-style definitions only: the declared parameter the promoted
    // arrival converts into on entry (its object is a body local; a record
    // arrival is the parameter object itself, records not promoting)
    kr: Option<KrParam>,
}

struct KrParam {
    name: String,
    span: Span,
    declared: CType,
    register: bool,
    record: bool,
}

#[derive(Default)]
pub struct Sema {
    // The last stage that sees the language mode (XC-5): every dialect
    // delta resolves here, never in the checked program.
    mode: LangMode,
    info: ProgramInfo,
    unevaluated: bool,
    // Depth of provably dead code being checked (constant-folded branch
    // arms, code after a terminator with no intervening label, ...):
    // gcc diagnoses `error`/`warning` attributes only in code that
    // survives dead-code elimination, so those diagnostics (only)
    // suppress here; other diagnostics are front-end and still fire.
    dead: usize,
    // A `fallthrough` attribute statement seen as the last statement
    // of a nested block: validation defers to the enclosing block,
    // where the next sibling must be a `case`/`default` label
    // (gcc accepts the bare-block form sqlite uses).
    fallthrough_pending: Option<Span>,
    // Inside a `(void)` cast: a discarded `nodiscard` call there is
    // explicitly silenced, as gcc does.
    nodiscard_suppress: usize,
    scopes: OrdinaryScopes,
    // Function entities across the translation unit by C identifier
    // (N3220 6.2.2p5, 6.2.7p2): every declaration of a name denotes one
    // `FuncId`, even across disjoint block scopes.
    extern_funcs: FxHashMap<String, FuncId>,
    // Enclosing loops and switches for the statement being checked, innermost
    // last; resolves `break`, `continue`, `case`, and `default`.
    cf: Vec<CfEntry>,
    next_loop: usize,
    next_switch: usize,
    // Label name space for the current function (6.2.1p3, 6.2.3), gathered
    // before the body walk so forward `goto`s resolve.
    labels: FxHashMap<String, LabelId>,
    // Statement-expression nesting paths for labels and gotos in the current
    // function, used to reject jumping INTO a GNU statement expression.
    label_se_paths: FxHashMap<String, Vec<u32>>,
    pending_gotos: Vec<(String, Vec<u32>, Span)>,
    // GNU local labels (`__label__`): the block scopes being collected in
    // (serial, names declared in that block), innermost last; the labels
    // themselves keyed by (block serial, name), with the check walk
    // resolving gotos and label definitions through their spans.
    // A trailing `packed` from the declaration being resolved, for the
    // enumeration definition it is about to complete.
    enum_packed_pending: bool,
    local_label_scopes: Vec<(u32, FxHashSet<String>)>,
    next_label_scope: u32,
    local_labels: FxHashMap<(u32, String), LabelId>,
    local_label_se_paths: FxHashMap<(u32, String), Vec<u32>>,
    local_label_decl_spans: FxHashMap<(u32, String), Span>,
    local_label_defined: FxHashSet<(u32, String)>,
    local_label_used: FxHashSet<(u32, String)>,
    // Every label occurrence (definition, `goto`, `&&label`) resolved by
    // `collect_labels` to its `LabelId`, keyed by the occurrence's
    // parser-assigned id — spans repeat within one macro expansion, so
    // they cannot key this map.
    label_resolutions: FxHashMap<u32, LabelId>,
    pending_local_gotos: Vec<((u32, String), Vec<u32>, Span)>,
    se_stack: Vec<u32>,
    next_se: u32,
    // what a non-constant array bound means in the declarator being
    // resolved, and the hidden bound objects its variable bounds created,
    // each to be initialized just before the declaration that formed it
    vla_ctx: VlaCtx,
    vla_bounds: Vec<LocalDecl>,
    // the variably modified identifiers in scope, outermost first: an id
    // per declaration and, for a variable length array object, the object
    // whose storage leaving the scope releases. Labels and gotos keep the
    // ids live at them, so a jump into such a scope is caught (6.8.6.1p1).
    vm_live: Vec<(u32, Option<ObjId>)>,
    cleanup_live: Vec<ObjId>,
    next_vm: u32,
    label_vm: FxHashMap<LabelId, Vec<u32>>,
    pending_vm_gotos: Vec<(LabelId, Vec<u32>, Span)>,
    current_func: Option<(FuncId, Option<CType>)>,
    deallocator_params: FxHashMap<String, FxHashSet<usize>>,
    // Qualified object and prototype-parameter types (6.7.4), kept beside
    // the erased types in `info` so the checked program never carries them.
    qual_objs: FxHashMap<ObjId, CType>,
    qual_decls: FxHashMap<DeclId, CType>,
    // The qualified composite type of each known function entity (6.2.7p4).
    qual_funcs: FxHashMap<FuncId, QFuncTy>,
    // Objects and prototype parameters declared `register` (6.7.2): the
    // fact is per declaration, so a definition's own `register` parameters
    // are recorded here when promoted to objects (6.9.2p6).
    register_objs: FxHashSet<ObjId>,
    register_decls: FxHashSet<DeclId>,
    // `deprecated` messages for objects (locals, promoted parameters)
    // and statics, and for prototype parameters by declaration (copied
    // to the promoted object); presence means deprecated.
    deprecated_objs: FxHashMap<ObjId, Option<String>>,
    deprecated_statics: FxHashMap<GlobalId, Option<String>>,
    deprecated_decls: FxHashMap<DeclId, Option<String>>,
    // Typedef-name uses already warned about, by (source, span start,
    // name): one syntactic use resolves a type several times over.
    deprecated_typedef_warned: FxHashSet<(usize, usize, String)>,
    // Constant values of `constexpr` scalar objects, for folding
    // their uses in integer constant expressions (C23).
    constexpr_objs: FxHashMap<ObjId, CxConst>,
    constexpr_statics: FxHashMap<GlobalId, CxConst>,
    // `format` attributes carried by function-pointer objects/statics.
    format_objs: FxHashMap<ObjId, FormatAttr>,
    format_statics: FxHashMap<GlobalId, FormatAttr>,
    tags: TagScopes,
    // each struct/union specifier's type, by `RecordSpec::id`: the
    // declarators of one declaration share (and define) it once
    record_specs: FxHashMap<u32, RecordRef>,
    // records whose definitions are being checked, innermost last
    defining: Vec<RecordRef>,
    // each enumeration specifier's type, by `EnumSpec::id`
    enum_specs: FxHashMap<u32, EnumRef>,
    // each `_Atomic(type-name)` specifier's resolved type, by `AtomicSpec::id`
    atomic_specs: FxHashMap<u32, CType>,
    // enumerations whose definitions are being checked, innermost last
    defining_enums: Vec<EnumRef>,
    // Object entities with linkage (N3220 6.2.2), internal or external, by
    // name: as for `extern_funcs`, every declaration of the name with
    // linkage denotes the one `GlobalId`, even from disjoint block scopes.
    linked_objs: FxHashMap<String, GlobalId>,
    // The qualified composite type of each linked object entity (6.2.7p2).
    qual_statics: FxHashMap<GlobalId, CType>,
    // The largest `_Alignas` / `aligned` alignment requested for a
    // static-storage object across its declarations.
    static_aligns: FxHashMap<GlobalId, StaticAlignment>,
    // Explicit alignment requested for a local object (`_Alignas` or `aligned`).
    local_aligns: FxHashMap<ObjId, u64>,
    // Entities with a tentative definition (6.9.2p2) and, so far, no
    // definition: each becomes a zero-initialized definition at the end of
    // the translation unit.
    tentative: Vec<GlobalId>,
    // Identical string literals in one translation unit denote one
    // object (6.4.5p7 leaves sharing unspecified; gcc merges them, and
    // the static-initializer folder's pointer differences rely on it).
    string_literals: FxHashMap<(StrEnc, Vec<u8>), GlobalId>,
    // `__func__` and friends (6.4.2.2): one read-only object per
    // (function, spelling), created only on an evaluated use
    func_name_strs: FxHashMap<(FuncId, &'static str), GlobalId>,
    // Statics whose symbol chellsey invents (block-scope statics without an
    // asm label, and string literals): (entity, name stem). Their final
    // symbols are chosen at the end of the translation unit, skipping
    // every user symbol, so an invented `x.0` can never collide with an
    // asm label the user wrote.
    deferred_symbols: Vec<(GlobalId, String)>,
    // Symbols claimed by block-scope statics through an asm label, mapped
    // to the declared name. Those entities are in neither `linked_objs`
    // nor `extern_funcs`, so later declarations check here for a conflict.
    block_asm_symbols: FxHashMap<String, String>,
    // the body being checked belongs to a variadic function (`va_start`)
    variadic_body: bool,
    // checking a static-storage initializer's stores: a compound literal
    // there flattens into the object's image even at block scope, where
    // its own storage would otherwise be automatic (6.7.10p13). Inside
    // braces, gcc also accepts a constant scalar/complex compound literal
    // of a different type and converts it as by assignment.
    static_init: StaticInit,
    in_static_initializer: bool,
    fenv_access: bool,
    checking_constant_p: bool,
    no_builtin: bool,
    common: bool,
    optimize: bool,
    default_visibility: crate::types::Visibility,
    diag: DiagOptions,
    warnings: Vec<Warning>,
    deferred_call_diagnostics: FxHashMap<Span, FxHashMap<String, CallDiagnostic>>,
}

pub enum CallDiagnostic {
    Error(String),
    Warning(String),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum StaticInit {
    #[default]
    None,
    /// Top-level initializer of a static object, outside any `{ ... }`.
    TopLevel,
    /// Inside braces `{ ... }` of a static object's initializer (including
    /// inside a flattened or static compound literal's own braces).
    Braced,
}

enum StaticObjectInit {
    Parsed(Initializer),
    Inferred(GlobalInit),
}

#[derive(Default)]
struct StaticAlignment {
    strict: u64,
    attr: u64,
    natural: bool,
}

impl Sema {
    pub fn new(mode: LangMode) -> Self {
        Self { mode, ..Self::default() }
    }

    pub fn with_diag(mut self, diag: DiagOptions) -> Self {
        self.diag = diag;
        self
    }

    pub fn with_optimization(mut self, optimize: bool) -> Self {
        self.optimize = optimize;
        self
    }

    pub fn with_default_visibility(mut self, visibility: crate::types::Visibility) -> Self {
        self.default_visibility = visibility;
        self
    }

    pub fn with_no_builtin(mut self, no_builtin: bool) -> Self {
        self.no_builtin = no_builtin;
        self
    }

    pub fn with_common(mut self, common: bool) -> Self {
        self.common = common;
        self
    }

    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    pub fn take_warnings(&mut self) -> Vec<Warning> {
        std::mem::take(&mut self.warnings)
    }

    pub fn take_deferred_call_diagnostics(
        &mut self,
    ) -> FxHashMap<Span, FxHashMap<String, CallDiagnostic>> {
        std::mem::take(&mut self.deferred_call_diagnostics)
    }

    pub fn warn(&mut self, span: Span, message: impl Into<String>) {
        self.warnings.push(Warning {
            span,
            message: message.into(),
            pedantic: false,
            always: false,
        });
    }

    pub fn warn_pedantic(&mut self, span: Span, message: impl Into<String>) {
        if self.diag.pedantic_enabled(self.mode.gnu) {
            self.warnings.push(Warning {
                span,
                message: message.into(),
                pedantic: true,
                always: false,
            });
        }
    }

    pub fn warn_always(&mut self, span: Span, message: impl Into<String>) {
        self.warnings.push(Warning {
            span,
            message: message.into(),
            pedantic: false,
            always: true,
        });
    }

    // N3220 6.2.7p4: each body sees the composite of declarations visible
    // at that point, not declarations later in the translation unit.
    pub fn analyze(&mut self, unit: TranslationUnit) -> Result<Program> {
        let mut funcs = Vec::new();
        let mut file_asm = Vec::new();
        for decl in unit.decls {
            let span = decl.span;
            match decl.kind {
                ExtDeclKind::FileAsm { template } => {
                    file_asm.push(crate::types::FileAsm { template, span });
                }
                ExtDeclKind::StaticAssert { expr, message } => {
                    self.check_static_assert(expr, message, &span)?;
                }
                ExtDeclKind::AttrDecl(attrs) => {
                    self.check_attrs(&attrs)?;
                    self.reject_aligned_attrs(&attrs)?;
                    check_no_fallthrough(&attrs)?;
                }
                ExtDeclKind::TagDecl(spec, attrs) => {
                    self.check_attrs(&attrs)?;
                    self.reject_mode_attrs(&attrs)?;
                    let extra_align = self.resolve_aligned_attrs(&attrs)?;
                    self.resolve_record(&spec, true, extra_align)?;
                }
                ExtDeclKind::EnumDecl(spec, attrs) => {
                    self.check_attrs(&attrs)?;
                    self.reject_aligned_attrs(&attrs)?;
                    self.enum_packed_pending = packed_attr(&attrs);
                    let enumeration = self.resolve_enum(&spec, true);
                    self.enum_packed_pending = false;
                    let enumeration = enumeration?;
                    self.apply_mode_attrs(CType::Enum(enumeration), &attrs)?;
                }
                ExtDeclKind::Decl(mut items, aligns) => {
                    if items
                        .first()
                        .is_some_and(|i| matches!(i.ty.base, ParsedBase::Auto(_)))
                    {
                        if self.mode.std < Std::C23 {
                            return Err(items[0]
                                .span
                                .clone()
                                .into_error(anyhow!("`auto` type inference requires C23")));
                        }
                        if items.len() > 1 {
                            return Err(items[1].span.clone().into_error(anyhow!(
                                "`auto` declaration must have a single declarator"
                            )));
                        }
                        if !items[0].ty.derived.is_empty() {
                            return Err(items[0].span.clone().into_error(anyhow!(
                                "`auto` declarator must be a plain identifier"
                            )));
                        }
                        if items[0].init.is_none() {
                            return Err(items[0].span.clone().into_error(anyhow!(
                                "`auto` declaration requires an initializer"
                            )));
                        }
                    }
                    let (has_alignas, explicit_align) = self.resolve_align_specs(aligns)?;
                    self.resolve_decl_typeof(&mut items, VlaCtx::Constant)?;
                    for item in items {
                        if item.storage.class == Some(StorageClass::Typedef) {
                            if has_alignas {
                                return Err(item.span.into_error(anyhow!(
                                    "alignment specifier is not allowed on a typedef"
                                )));
                            }
                            self.declare_typedef(item)?;
                            continue;
                        }
                        // `F f;` for a function typedef `F` declares a function
                        // (6.7.2p3) though its declarator derives nothing.
                        let func_header = self.base_func_header(&item);
                        // Function declarators are validated in `declare_func`;
                        // objects are validated here, at file scope.
                        if func_header.is_none()
                            && !matches!(item.ty.derived.first(), Some(Derived::Func { .. }))
                        {
                            check_storage_class(item.storage, StorageCtx::File, false, &item.span)?;
                            check_func_specs(
                                item.func_specs,
                                "variable",
                                Some(&item.name),
                                &item.span,
                            )?;
                        }
                        if let Some(header) = func_header {
                            if has_alignas {
                                return Err(item.span.into_error(anyhow!(
                                    "alignment specifier is not allowed on a function declaration"
                                )));
                            }
                            if item.init.is_some() {
                                return Err(item.span.clone().into_error(anyhow!(
                                    "function `{}` cannot have an initializer",
                                    item.name
                                )));
                            }
                            let span = item.span.clone();
                            self.declare_func(header, false, true, &span)?;
                            continue;
                        }
                        match split_func_declarator(item)? {
                            ExtItem::Func(header, header_span) => {
                                if has_alignas {
                                    return Err(header_span.into_error(anyhow!(
                                        "alignment specifier is not allowed on a function declaration"
                                    )));
                                }
                                self.declare_func(header, false, true, &header_span)?;
                            }
                            ExtItem::Obj(item) => {
                                self.declare_static(item, true, explicit_align.clone())?;
                            }
                        }
                    }
                }
                ExtDeclKind::FuncDef { header, body, fenv_access } => {
                    if header.storage.class == Some(StorageClass::Typedef) {
                        return Err(
                            span.into_error(anyhow!("a `typedef` cannot define a function"))
                        );
                    }
                    // a variably modified parameter's bounds are evaluated
                    // on entry, from the declarators resolved once more
                    let declared = header.params.clone();
                    let prior_body = self
                        .extern_funcs
                        .get(&header.name)
                        .is_some_and(|&id| self.info.funcs()[id].defined());
                    let (id, visible_ty, proto_params, proto_enums) =
                        self.declare_func(header, true, true, &span)?;
                    // A GNU extern inline body may be superseded by a
                    // definition in this TU. Keep one body for the inliner.
                    if prior_body {
                        funcs.retain(|f: &checked::Function| f.id() != id);
                    }
                    let (params, checked_body, body_span) = self.check_func_body(
                        id,
                        visible_ty.ret.as_ref(),
                        (&proto_params, declared),
                        &proto_enums,
                        body,
                        fenv_access,
                    )?;
                    funcs.push(checked::Function::new(id, params, checked_body, body_span));
                }
            }
        }
        self.finish_tentative()?;
        self.check_ifunc_resolvers()?;
        for f in self.info.funcs().values() {
            Self::check_symver_definition(
                &f.emission,
                f.linkage(),
                (f.defined() && f.inline_kind() != crate::types::InlineKind::InlineOnly)
                    || f.emission.alias.is_some(),
                f.span(),
            )?;
        }
        for o in self.info.statics().values() {
            Self::check_symver_definition(
                &o.emission,
                o.linkage(),
                o.init().is_some() || o.emission.alias.is_some(),
                o.span(),
            )?;
        }
        for (&id, qfunc) in &self.qual_funcs {
            self.info.func_mut(id).set_ty(erase_func_ty(qfunc));
        }
        self.assign_deferred_symbols()?;
        Ok(Program::new(
            std::mem::take(&mut self.info),
            funcs,
            file_asm,
        ))
    }

    fn check_ifunc_resolvers(&mut self) -> Result<()> {
        let mut resolvers = Vec::new();
        for (id, func) in self.info.funcs().iter() {
            if !func.emission.ifunc {
                continue;
            }
            let name = func
                .emission
                .alias
                .as_deref()
                .expect("ifunc has a resolver");
            let target = self.info.funcs().iter().find(|(_, f)| {
                f.symbol() == name
                    && f.defined()
                    && f.inline_kind() != crate::types::InlineKind::InlineOnly
            });
            let Some((target_id, target)) = target else {
                return Err(func.span().clone().into_error(anyhow!(
                    "`{}` aliased to undefined resolver `{name}`",
                    func.name()
                )));
            };
            let Some(ptr) = self.qual_funcs[&target_id]
                .ret
                .as_ref()
                .and_then(CType::pointee)
            else {
                return Err(target.span().clone().into_error(anyhow!(
                    "ifunc resolver for `{}` must return a function pointer",
                    func.name()
                )));
            };
            let expected = CType::Func(Box::new(self.qual_funcs[&id].func_ty()));
            if *ptr.unqual_top() != CType::Void && !ptr.unqual_top().compatible(&expected) {
                resolvers.push((target.span().clone(), func.name().to_owned()));
            }
        }
        for (span, name) in resolvers {
            self.warn(
                span,
                format!("ifunc resolver for `{name}` returns an incompatible pointer type"),
            );
        }
        Ok(())
    }

    // N3220 6.9.2p2: a tentatively defined entity still undefined at the end
    // of the translation unit is defined as if by `= {0}` with its composite
    // type — an unknown-bound array thereby gets one element (EXAMPLE 2).
    // A structure type must be complete by then (6.9.2p2 needs its size).
    fn finish_tentative(&mut self) -> Result<()> {
        for id in std::mem::take(&mut self.tentative) {
            let obj = &self.info.statics()[id];
            if obj.init().is_some() || obj.emission.alias.is_some() {
                continue;
            }
            let ty = match self.qual_statics[&id].unqual_top() {
                CType::Array(elem, None) => CType::Array(elem.clone(), Some(1)),
                _ => self.qual_statics[&id].clone(),
            };
            let Some(layout) = ty.layout() else {
                let obj = &self.info.statics()[id];
                return Err(obj.span().clone().into_error(anyhow!(
                    "storage size of `{}` isn't known",
                    obj.name().unwrap_or_default()
                )));
            };
            let obj_span = self.info.statics()[id].span().clone();
            let layout = self.aligned_layout(id, layout, &obj_span)?;
            let array = matches!(ty.unqual_top(), CType::Array(..));
            let common = obj.linkage() == Linkage::External
                && !obj.weak()
                && obj.emission.section.is_none()
                && !obj.emission.retain
                && obj.emission.common.unwrap_or(self.common);
            self.info.set_static_layout(id, Some(layout), array);
            self.info.define_static(
                id,
                if common {
                    GlobalInit::Common
                } else {
                    GlobalInit::Zero
                },
            );
        }
        Ok(())
    }

    // Give every invented symbol the first free `stem.N` name now that all
    // user symbols in the translation unit are known (gcc mangles a static
    // local `x` as `x.0`, `x.1`, ... in just this way). Any duplicate that
    // survives — a user asm label naming another entity's symbol, which
    // the interleaved declaration checks could not all see in time — is a
    // clean error here rather than an invalid-HIR internal error later.
    fn assign_deferred_symbols(&mut self) -> Result<()> {
        let deferred: FxHashSet<GlobalId> =
            self.deferred_symbols.iter().map(|(id, _)| *id).collect();
        let mut taken: FxHashSet<String> = FxHashSet::default();
        for func in self.info.funcs().values() {
            taken.insert(func.symbol().to_owned());
        }
        for (id, obj) in self.info.statics().iter() {
            if !deferred.contains(&id) {
                taken.insert(obj.symbol().to_owned());
            }
        }
        for (id, stem) in std::mem::take(&mut self.deferred_symbols) {
            let mut n = 0u64;
            loop {
                let candidate = format!("{stem}.{n}");
                if taken.insert(candidate.clone()) {
                    self.info.rename_static(id, candidate);
                    break;
                }
                n += 1;
            }
        }
        let mut seen: FxHashSet<&str> = FxHashSet::default();
        let mut definitions = FxHashSet::default();
        for func in self.info.funcs().values() {
            seen.insert(func.symbol());
            if func.defined() && !definitions.insert(func.symbol()) {
                return Err(func
                    .span()
                    .clone()
                    .into_error(anyhow!("redefinition of symbol `{}`", func.symbol())));
            }
        }
        for (_, obj) in self.info.statics().iter() {
            if !seen.insert(obj.symbol()) {
                return Err(obj.span().clone().into_error(anyhow!(
                    "symbol `{}` conflicts with an earlier declaration",
                    obj.symbol()
                )));
            }
        }
        Ok(())
    }

    fn in_scope<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.scopes.push();
        self.tags.scopes.push(FxHashMap::default());
        let fenv_access = self.fenv_access;
        let res = f(self);
        self.fenv_access = fenv_access;
        self.tags.scopes.pop();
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
        (proto_params, declared): (&[ProtoParam], Vec<ast::Param>),
        proto_enums: &ProtoEnums,
        body: Stmt,
        fenv_access: bool,
    ) -> Result<(Vec<checked::Param>, Vec<checked::Stmt>, Span)> {
        // Parameters share the body's outermost scope (6.2.1p4), so its items
        // are checked in this scope rather than entering another.
        self.in_scope(|this| {
            this.fenv_access = fenv_access;
            let (params, kr_entry) = this.promote_def_params(func, proto_params);
            for (name, entry) in &proto_enums.enumerators {
                this.scopes.bind(name.clone(), entry.clone());
            }
            for (name, entry) in &proto_enums.tags {
                this.tags
                    .scopes
                    .last_mut()
                    .unwrap()
                    .insert(name.clone(), entry.clone());
            }
            this.cf.clear();
            this.next_loop = 0;
            this.next_switch = 0;
            this.labels.clear();
            this.label_se_paths.clear();
            this.pending_gotos.clear();
            this.local_label_scopes.clear();
            this.local_labels.clear();
            this.local_label_se_paths.clear();
            this.local_label_decl_spans.clear();
            this.local_label_defined.clear();
            this.local_label_used.clear();
            this.label_resolutions.clear();
            this.pending_local_gotos.clear();
            this.se_stack.clear();
            this.next_se = 0;
            this.vm_live.clear();
            this.cleanup_live.clear();
            this.label_vm.clear();
            this.pending_vm_gotos.clear();
            this.variadic_body = this.qual_funcs[&func].varargs;
            this.collect_labels(&body, func)?;
            for (name, goto_path, goto_span) in std::mem::take(&mut this.pending_gotos) {
                if let Some(target_path) = this.label_se_paths.get(&name)
                    && !goto_path.starts_with(target_path)
                {
                    return Err(goto_span.into_error(anyhow!("jump into statement expression")));
                }
            }
            for (key, goto_path, goto_span) in std::mem::take(&mut this.pending_local_gotos) {
                if let Some(target_path) = this.local_label_se_paths.get(&key)
                    && !goto_path.starts_with(target_path)
                {
                    return Err(goto_span.into_error(anyhow!("jump into statement expression")));
                }
            }
            for key in &this.local_label_used {
                if !this.local_label_defined.contains(key) {
                    let span = this.local_label_decl_spans[key].clone();
                    return Err(span.into_error(anyhow!("label `{}` used but not defined", key.1)));
                }
            }
            let body_span = body.span;
            let StmtKind::Compound(stmts) = body.kind else {
                unreachable!("a function body is a compound statement");
            };
            this.current_func = Some((func, ret.cloned()));
            let res = (|| {
                let mut checked = Vec::with_capacity(stmts.len() + 1);
                if fenv_access {
                    checked.push(checked::Stmt::fenv_access(true, body_span.clone()));
                }
                if !kr_entry.is_empty() {
                    checked.push(checked::Stmt::decls(kr_entry, body_span.clone()));
                }
                let bounds = this.param_bounds(&params, proto_params, declared)?;
                if !bounds.is_empty() {
                    checked.push(checked::Stmt::decls(bounds, body_span.clone()));
                }
                let mut flow_dead = false;
                for stmt in stmts {
                    if matches!(stmt.kind, StmtKind::Label { .. }) {
                        flow_dead = false;
                    }
                    let ends_flow = matches!(
                        stmt.kind,
                        StmtKind::Return(_)
                            | StmtKind::Break
                            | StmtKind::Continue
                            | StmtKind::Goto { .. }
                            | StmtKind::ComputedGoto(_)
                    );
                    checked
                        .push(this.with_dead(flow_dead, |this| this.check_stmt(stmt, func, ret))?);
                    if ends_flow {
                        flow_dead = true;
                    }
                }
                // a goto may leave the scope of a variably modified
                // identifier, never enter one (6.8.6.1p1)
                for (id, live, span) in std::mem::take(&mut this.pending_vm_gotos) {
                    if !live.starts_with(&this.label_vm[&id]) {
                        return Err(span.into_error(anyhow!(
                            "jump into the scope of an identifier with variably modified type"
                        )));
                    }
                }
                Ok(checked)
            })();
            this.current_func = None;
            Ok((params, res?, body_span))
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
    // Attribute validation shared by every position: a GNU attribute that
    // would change layout, ABI, or codegen is a TBD diagnostic naming it;
    // everything else (standard attributes in a merely warned-about
    // position, unknown attributes, `gnu::`/`clang::` scoped ones) is
    // accepted and ignored — no attribute here has a codegen effect.
    fn has_gnu_attr(attrs: &[ast::Attr], name: &str) -> bool {
        attrs.iter().any(|attr| Self::is_gnu_attr(attr, name))
    }

    fn is_gnu_attr(attr: &ast::Attr, name: &str) -> bool {
        attr.name == name
            && (attr.style == ast::AttrStyle::Gnu
                || matches!(attr.prefix.as_deref(), Some("gnu" | "__gnu__")))
    }

    // The `deprecated` attribute over a specifier run and declarator
    // suffixes (either spelling, `[[deprecated]]` included): `Some(None)`
    // with no message, `Some(Some(msg))` with one, `None` if absent.
    fn deprecated_attr(attrs: &[ast::Attr], suffix: &[ast::Attr]) -> Option<Option<String>> {
        attrs.iter().chain(suffix).find_map(|attr| {
            let is =
                Self::is_gnu_attr(attr, "deprecated") || attr.standard_name() == Some("deprecated");
            is.then(|| match &attr.args {
                ast::AttrArgs::StringLit(msg) => Some(msg.clone()),
                _ => None,
            })
        })
    }

    fn in_dead(&self) -> bool {
        self.dead > 0 || self.unevaluated
    }

    fn with_dead<T>(&mut self, dead: bool, f: impl FnOnce(&mut Self) -> T) -> T {
        if dead {
            self.dead += 1;
            let r = f(self);
            self.dead -= 1;
            r
        } else {
            f(self)
        }
    }

    // Diagnose a call to a function declared with `error`/`warning`
    // attributes, unless the call sits in dead code (see `dead`).
    fn check_call_diag_attrs(&mut self, id: FuncId, span: &Span) -> Result<()> {
        if self.in_dead() {
            return Ok(());
        }
        let callee = &self.info.funcs()[id];
        let name = callee.name();
        let diagnostic = if let Some(msg) = callee.error_attr() {
            CallDiagnostic::Error(format!(
                "call to `{name}` declared with attribute error: {msg}"
            ))
        } else if let Some(msg) = callee.warning_attr() {
            CallDiagnostic::Warning(format!(
                "call to `{name}` declared with attribute warning: {msg}"
            ))
        } else {
            return Ok(());
        };
        // Fortify wraps these calls in tests on the eventual caller's
        // argument values, object sizes or variadic pack.
        if self.inline_builtin_context() {
            self.deferred_call_diagnostics
                .entry(span.clone())
                .or_default()
                .insert(callee.symbol().to_owned(), diagnostic);
        } else {
            match diagnostic {
                CallDiagnostic::Error(message) => {
                    return Err(span.clone().into_error(anyhow!(message)));
                }
                CallDiagnostic::Warning(message) => self.warn(span.clone(), message),
            }
        }
        Ok(())
    }

    // The `nonnull` attributes over a specifier run and declarator
    // suffixes: (every parameter, listed 1-based parameters, a `0`
    // index was present).
    // `alloc_align(pos)`: the first valid spelling wins. gcc takes
    // exactly one argument (the alignment-denoting parameter).
    fn alloc_align_attr(
        attrs: &[ast::Attr],
        suffix: &[ast::Attr],
        span: &Span,
    ) -> Result<Option<u32>> {
        for attr in attrs
            .iter()
            .chain(suffix)
            .filter(|a| Self::is_gnu_attr(a, "alloc_align"))
        {
            let bad_count = || {
                span.clone().into_error(anyhow!(
                    "wrong number of arguments specified for `alloc_align` attribute"
                ))
            };
            let ast::AttrArgs::List(list) = &attr.args else {
                return Err(bad_count());
            };
            if list.len() != 1 {
                return Err(bad_count());
            }
            return Ok(match &list[0] {
                ast::AttrArg::Int(i) => u32::try_from(*i).ok(),
                _ => return Err(bad_count()),
            });
        }
        Ok(None)
    }

    fn malloc_deallocator(&mut self, attr: &ast::Attr) -> Result<Option<(String, usize)>> {
        use ast::{AttrArg, AttrArgs};
        let invalid = || {
            attr.span.clone().into_error(anyhow!(
                "`malloc` attribute argument 1 does not name a function"
            ))
        };
        let (name, position) = match &attr.args {
            AttrArgs::None | AttrArgs::Empty => return Ok(None),
            AttrArgs::Ident(name) => (name, 1),
            AttrArgs::List(args) => match args.as_slice() {
                [AttrArg::Ident(name), AttrArg::Int(i)] => (name, *i),
                [AttrArg::Ident(_), _] => {
                    return Err(attr.span.clone().into_error(anyhow!(
                        "`malloc` deallocator position is not an integer constant"
                    )));
                }
                [_] | [_, _] => return Err(invalid()),
                _ => {
                    return Err(attr.span.clone().into_error(anyhow!(
                        "wrong number of arguments specified for `malloc` attribute"
                    )));
                }
            },
            _ => return Err(invalid()),
        };
        let param = if name == "__builtin_free" {
            Some(CType::Ptr(Box::new(CType::Void)))
        } else {
            match self.scopes.lookup(name) {
                Some(ScopeEntry::Func { ty, .. }) => {
                    ty.params.get(position.saturating_sub(1) as usize).cloned()
                }
                _ => return Err(invalid()),
            }
        };
        if position < 1 || param.is_none() || (name == "__builtin_free" && position != 1) {
            self.warn(
                attr.span.clone(),
                "`malloc` attribute argument does not refer to a deallocator parameter",
            );
            return Ok(None);
        }
        if param.and_then(|p| p.pointee().cloned()).is_none() {
            self.warn(
                attr.span.clone(),
                "`malloc` attribute argument refers to a non-pointer deallocator parameter",
            );
            return Ok(None);
        }
        let name = if name == "__builtin_free" {
            "free".to_owned()
        } else {
            name.clone()
        };
        Ok(Some((name, position as usize - 1)))
    }

    fn access_attr(attr: &ast::Attr, params: &[CType]) -> Result<checked::AccessAttr> {
        use checked::{AccessAttr, AccessMode};
        let err = |message: &str| attr.span.clone().into_error(anyhow!("{message}"));
        let ast::AttrArgs::List(args) = &attr.args else {
            return Err(err(
                "wrong number of arguments specified for `access` attribute",
            ));
        };
        if !(2..=3).contains(&args.len()) {
            return Err(err(
                "wrong number of arguments specified for `access` attribute",
            ));
        }
        let ast::AttrArg::Ident(mode) = &args[0] else {
            return Err(err("`access` attribute mode must be an identifier"));
        };
        let mode = match mode.trim_matches('_') {
            "read_only" => AccessMode::ReadOnly,
            "read_write" => AccessMode::ReadWrite,
            "write_only" => AccessMode::WriteOnly,
            "none" => AccessMode::None,
            _ => return Err(err("`access` attribute has an invalid mode")),
        };
        let index = |arg: &ast::AttrArg| -> Result<usize> {
            match arg {
                ast::AttrArg::Int(i) if *i > 0 => {
                    let i = (*i - 1) as usize;
                    if i >= params.len() {
                        return Err(err("`access` index exceeds number of function arguments"));
                    }
                    Ok(i)
                }
                _ => Err(err("`access` attribute has an invalid positional argument")),
            }
        };
        let pointer = index(&args[1])?;
        let pointee = params[pointer]
            .pointee()
            .filter(|p| !matches!(p.unqual_top(), CType::Func(_)))
            .ok_or_else(|| err("`access` attribute references a non-object pointer parameter"))?;
        if matches!(mode, AccessMode::ReadWrite | AccessMode::WriteOnly)
            && pointee.quals().contains(Quals::CONST)
        {
            return Err(err("`access` mode would write to a const-qualified object"));
        }
        let size = args.get(2).map(index).transpose()?;
        if size.is_some_and(|i| !params[i].is_integer()) {
            return Err(err("`access` size parameter is not an integer"));
        }
        Ok(AccessAttr { mode, pointer, size })
    }

    fn check_access_call(
        &mut self,
        access: checked::AccessAttr,
        params: &[CType],
        args: &[CallArg],
        extent: i64,
        spans: &[Span],
    ) {
        let value = |i| match args.get(i) {
            Some(CallArg::Val(v)) => match static_const(v, self.info.statics()) {
                Some(StaticConst::Int(value)) => Some(value),
                _ => None,
            },
            _ => None,
        };
        let count = if let Some(i) = access.size {
            let Some(n) = value(i) else { return };
            if n < 0 && params[i].int().is_some_and(IntTy::is_signed) {
                self.warn(
                    spans[i].clone(),
                    format!("argument {} value {n} is negative", i + 1),
                );
                return;
            }
            if n != 0 && value(access.pointer) == Some(0) {
                self.warn(
                    spans[access.pointer].clone(),
                    format!(
                        "argument {} is null but the corresponding size argument {} is nonzero",
                        access.pointer + 1,
                        i + 1,
                    ),
                );
                return;
            }
            n as u64
        } else {
            1
        };
        if extent < 0 {
            return;
        }
        let Some(pointee) = params[access.pointer].pointee() else {
            return;
        };
        let stride = if *pointee.unqual_top() == CType::Void {
            1
        } else if let Some(layout) = pointee.layout() {
            layout.size
        } else {
            return;
        };
        let bytes = u128::from(count) * u128::from(stride);
        if bytes > extent as u128 {
            let action = match access.mode {
                checked::AccessMode::ReadOnly => "reading",
                checked::AccessMode::ReadWrite | checked::AccessMode::WriteOnly => "writing",
                checked::AccessMode::None => "expecting",
            };
            self.warn(spans[access.pointer].clone(), format!(
                "`access` contract: argument {} is {action} {bytes} bytes in a region of size {extent}",
                access.pointer + 1,
            ));
        }
    }

    fn alloc_size_attr(
        &mut self,
        attrs: &[ast::Attr],
        suffix: &[ast::Attr],
        ty: &QFuncTy,
        span: &Span,
    ) -> Result<Option<(usize, Option<usize>)>> {
        for attr in attrs
            .iter()
            .chain(suffix)
            .filter(|a| Self::is_gnu_attr(a, "alloc_size"))
        {
            let bad_count = || {
                span.clone().into_error(anyhow!(
                    "wrong number of arguments specified for `alloc_size` attribute"
                ))
            };
            let ast::AttrArgs::List(list) = &attr.args else {
                return Err(bad_count());
            };
            let (first, second) = match list.as_slice() {
                [first] => (first, None),
                [first, second] => (first, Some(second)),
                _ => return Err(bad_count()),
            };
            if ty.ret.as_ref().and_then(CType::pointee).is_none() {
                self.warn(
                    span.clone(),
                    "`alloc_size` attribute ignored on a function returning a non-pointer",
                );
                continue;
            }
            let mut index = |arg: &ast::AttrArg| {
                let ast::AttrArg::Int(pos) = arg else {
                    self.warn(
                        span.clone(),
                        "`alloc_size` attribute requires an integer parameter index",
                    );
                    return None;
                };
                let i = usize::try_from(*pos).ok().and_then(|p| p.checked_sub(1));
                if let Some(i) = i
                    && (!ty.prototyped || ty.params.get(i).is_some_and(|p| p.int().is_some()))
                {
                    return Some(i);
                }
                self.warn(span.clone(), format!(
                    "`alloc_size` attribute argument value `{pos}` does not refer to an integer parameter"
                ));
                None
            };
            let Some(first) = index(first) else { continue };
            let second = match second {
                Some(arg) => {
                    let Some(second) = index(arg) else { continue };
                    Some(second)
                }
                None => None,
            };
            return Ok(Some((first, second)));
        }
        Ok(None)
    }

    fn nonnull_attrs(attrs: &[ast::Attr], suffix: &[ast::Attr]) -> (bool, FxHashSet<u32>, bool) {
        let mut all = false;
        let mut params = FxHashSet::default();
        let mut zero = false;
        for attr in attrs
            .iter()
            .chain(suffix)
            .filter(|a| Self::is_gnu_attr(a, "nonnull"))
        {
            match &attr.args {
                ast::AttrArgs::None | ast::AttrArgs::Empty => all = true,
                ast::AttrArgs::List(list) => {
                    for arg in list {
                        match arg {
                            ast::AttrArg::Int(0) => zero = true,
                            ast::AttrArg::Int(i) if *i >= 1 => {
                                params.insert(*i as u32);
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        (all, params, zero)
    }

    // The `format(archetype, fmt, first)` attribute over a specifier run
    // and declarator suffixes. Only `printf`/`scanf` archetypes are
    // checked; other known archetypes (`strftime`, `vprintf`, ...) are
    // accepted and not checked.
    fn format_attr_of(
        &mut self,
        attrs: &[ast::Attr],
        suffix: &[ast::Attr],
        params_len: Option<usize>,
    ) -> Result<Option<FormatAttr>> {
        for attr in attrs
            .iter()
            .chain(suffix)
            .filter(|a| Self::is_gnu_attr(a, "format"))
        {
            let ast::AttrArgs::List(list) = &attr.args else {
                return Err(attr.span.clone().into_error(anyhow!(
                    "wrong number of arguments specified for `format` attribute"
                )));
            };
            let (kind_name, fmt, first) = match list.as_slice() {
                [ast::AttrArg::Ident(kind), ast::AttrArg::Int(fmt)] => {
                    (kind.as_str(), *fmt, fmt + 1)
                }
                [
                    ast::AttrArg::Ident(kind),
                    ast::AttrArg::Int(fmt),
                    ast::AttrArg::Int(first),
                ] => (kind.as_str(), *fmt, *first),
                _ => {
                    return Err(attr.span.clone().into_error(anyhow!(
                        "wrong number of arguments specified for `format` attribute"
                    )));
                }
            };
            let norm = kind_name
                .strip_prefix("__")
                .and_then(|n| n.strip_suffix("__"))
                .unwrap_or(kind_name);
            let kind = match norm {
                "printf" => FmtArchetype::Printf,
                "scanf" => FmtArchetype::Scanf,
                "strftime" | "strfmon" | "vprintf" | "vscanf" | "vsnprintf" | "vfprintf"
                | "vsscanf" | "vswprintf" | "swprintf" | "fwprintf" | "wprintf" | "fwscanf"
                | "swscanf" | "vwprintf" => return Ok(None),
                _ => {
                    return Err(attr
                        .span
                        .clone()
                        .into_error(anyhow!("unknown format archetype `{kind_name}`")));
                }
            };
            if fmt < 1 || first < 0 || (params_len.is_some() && fmt as usize > params_len.unwrap())
            {
                // gcc warns and ignores the index out of range.
                self.warn(
                    attr.span.clone(),
                    format!(
                        "`format` attribute argument value `{fmt}` exceeds the number of function parameters {}",
                        params_len.unwrap_or(0)
                    ),
                );
                return Ok(None);
            }
            return Ok(Some(FormatAttr {
                kind,
                fmt_param: fmt as u32,
                first_vararg: first as u32,
            }));
        }
        Ok(None)
    }

    fn format_arg_attrs(attrs: &[ast::Attr], suffix: &[ast::Attr]) -> FxHashSet<u32> {
        let mut set = FxHashSet::default();
        for attr in attrs
            .iter()
            .chain(suffix)
            .filter(|a| Self::is_gnu_attr(a, "format_arg"))
        {
            if let ast::AttrArgs::List(list) = &attr.args {
                for arg in list {
                    if let ast::AttrArg::Int(i) = arg
                        && *i >= 1
                    {
                        set.insert(*i as u32);
                    }
                }
            }
        }
        set
    }

    // The literal format string an argument denotes, if it has one
    // syntactically: itself a string literal, or (through casts and
    // commas) a call to a `format_arg` function applied to one.
    fn resolve_format_source(&self, kind: &ExprKind) -> Option<Vec<u8>> {
        match kind {
            ExprKind::StrLit { value, .. } => Some(value.clone()),
            ExprKind::Cast { expr, .. } => self.resolve_format_source(&expr.kind),
            ExprKind::Comma { rhs, .. } => self.resolve_format_source(&rhs.kind),
            ExprKind::Call { callee, args } => {
                let ExprKind::Ident { name } = &callee.kind else {
                    return None;
                };
                let Some(ScopeEntry::Func { id, .. }) = self.scopes.lookup(name) else {
                    return None;
                };
                let params = self.info.funcs()[*id].format_arg_params.clone();
                let first = params.iter().min().copied()?;
                self.resolve_format_source(&args.get((first - 1) as usize)?.kind)
            }
            _ => None,
        }
    }

    fn fmt_take(
        &mut self,
        exp: &FmtExpect,
        spec: &str,
        pos: Option<usize>,
        cursor: &mut usize,
        arg_tys: &[CType],
        spans: &[Span],
        span: &Span,
        missing: &mut bool,
        used_max: &mut usize,
    ) {
        let idx = match pos {
            Some(n) => n.saturating_sub(1),
            None => {
                let i = *cursor;
                *cursor += 1;
                i
            }
        };
        *used_max = (*used_max).max(idx.saturating_add(1));
        if idx >= arg_tys.len() {
            if !*missing {
                *missing = true;
                self.warn(
                    span.clone(),
                    format!(
                        "format '{spec}' expects a matching '{}' argument",
                        exp.label()
                    ),
                );
            }
            return;
        }
        if !fmt_expect_matches(exp, &arg_tys[idx]) {
            self.warn(
                spans[idx].clone(),
                format!(
                    "format '{spec}' expects argument of type '{}', but argument {} has type '{}'",
                    exp.label(),
                    idx + 1,
                    arg_tys[idx]
                ),
            );
        }
    }

    // `-Wformat` for one call whose format string is known syntactically:
    // conversions are matched against the (promoted) argument types;
    // too few, too many, unknown conversions, and type mismatches warn.
    fn check_format_call(
        &mut self,
        fa: FormatAttr,
        arg_tys: &[CType],
        sources: &[Option<Vec<u8>>],
        spans: &[Span],
        span: &Span,
    ) {
        let Some(fmt) = sources
            .get((fa.fmt_param - 1) as usize)
            .and_then(|s| s.as_deref())
        else {
            return;
        };
        let bs: &[u8] = fmt;
        // A zero first argument describes a va_list interface. Check
        // conversion syntax only, since the arguments aren't visible.
        let mut missing = fa.first_vararg == 0;
        let first = if missing {
            arg_tys.len()
        } else {
            (fa.first_vararg - 1) as usize
        };
        let mut cursor = first;
        let mut used_max = 0usize;
        let mut positional = false;
        let mut i = 0usize;
        while i < bs.len() {
            if bs[i] != b'%' {
                i += 1;
                continue;
            }
            i += 1;
            if i >= bs.len() {
                self.warn(span.clone(), "missing terminating % character in format");
                break;
            }
            if bs[i] == b'%' {
                i += 1;
                continue;
            }
            let pos = fmt_position(bs, &mut i, first);
            positional |= pos.is_some();
            if fa.kind == FmtArchetype::Printf {
                while i < bs.len() && matches!(bs[i], b'-' | b'+' | b' ' | b'#' | b'0' | b'\'') {
                    i += 1;
                }
            }
            let suppressed = fa.kind == FmtArchetype::Scanf && i < bs.len() && bs[i] == b'*';
            if suppressed {
                i += 1;
            }
            let mut width_star = false;
            let mut width_pos = None;
            if fa.kind == FmtArchetype::Printf && i < bs.len() && bs[i] == b'*' {
                width_star = true;
                i += 1;
                width_pos = fmt_position(bs, &mut i, first);
                positional |= width_pos.is_some();
            } else {
                while i < bs.len() && bs[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let mut prec_star = false;
            let mut prec_pos = None;
            if fa.kind == FmtArchetype::Printf && i < bs.len() && bs[i] == b'.' {
                i += 1;
                if i < bs.len() && bs[i] == b'*' {
                    prec_star = true;
                    i += 1;
                    prec_pos = fmt_position(bs, &mut i, first);
                    positional |= prec_pos.is_some();
                } else {
                    while i < bs.len() && bs[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let allocate = fa.kind == FmtArchetype::Scanf && bs.get(i) == Some(&b'm');
            if allocate {
                i += 1;
            }
            let len = parse_fmt_length(bs, &mut i);
            if i >= bs.len() {
                self.warn(span.clone(), "missing terminating % character in format");
                break;
            }
            let conv = bs[i];
            i += 1;
            if conv == b'%' {
                continue;
            }
            let modifier = if allocate { "m" } else { "" };
            let spec = format!("%{modifier}{}{}", len.str(), conv as char);
            let int_exp = FmtExpect::Ty(CType::Int(IntTy::Int));
            if width_star && !missing {
                self.fmt_take(
                    &int_exp,
                    "%*",
                    width_pos,
                    &mut cursor,
                    arg_tys,
                    spans,
                    span,
                    &mut missing,
                    &mut used_max,
                );
            }
            if prec_star && !missing {
                self.fmt_take(
                    &int_exp,
                    "%.*",
                    prec_pos,
                    &mut cursor,
                    arg_tys,
                    spans,
                    span,
                    &mut missing,
                    &mut used_max,
                );
            }
            if fa.kind == FmtArchetype::Scanf && conv == b'[' {
                if i < bs.len() && bs[i] == b'^' {
                    i += 1;
                }
                if i < bs.len() && bs[i] == b']' {
                    i += 1;
                }
                while i < bs.len() && bs[i] != b']' {
                    i += 1;
                }
                if i >= bs.len() {
                    self.warn(span.clone(), "missing terminating % character in format");
                    break;
                }
                i += 1;
            }
            if fa.kind == FmtArchetype::Printf && conv == b'm' {
                continue; // glibc %m prints strerror's string, takes no argument
            }
            let expected = match fa.kind {
                FmtArchetype::Printf => printf_expected(len, conv),
                FmtArchetype::Scanf => scanf_expected(len, conv, allocate),
            };
            match expected {
                Some(exp) => {
                    if !suppressed && !missing {
                        self.fmt_take(
                            &exp,
                            &spec,
                            pos,
                            &mut cursor,
                            arg_tys,
                            spans,
                            span,
                            &mut missing,
                            &mut used_max,
                        );
                    }
                }
                None => {
                    self.warn(
                        span.clone(),
                        format!(
                            "unknown conversion type character '{}' in format",
                            conv as char
                        ),
                    );
                }
            }
        }
        if !missing {
            let used = if positional { used_max } else { cursor };
            if used < arg_tys.len() {
                self.warn(span.clone(), "too many arguments for format");
            }
        }
    }

    // `nodiscard` (either spelling, with optional reason string) or
    // `warn_unused_result` over a specifier run and declarator suffixes.
    fn nodiscard_attr(
        attrs: &[ast::Attr],
        suffix: &[ast::Attr],
    ) -> Option<(&'static str, Option<String>)> {
        attrs.iter().chain(suffix).find_map(|attr| {
            // gcc ignores the `__attribute__((nodiscard))` spelling;
            // the standard and `gnu::` scoped forms are the ones that warn.
            if attr.name == "nodiscard"
                && (attr.standard_name().is_some()
                    || matches!(attr.prefix.as_deref(), Some("gnu" | "__gnu__")))
            {
                let msg = match &attr.args {
                    ast::AttrArgs::StringLit(msg) => Some(msg.clone()),
                    _ => None,
                };
                Some(("nodiscard", msg))
            } else if Self::is_gnu_attr(attr, "warn_unused_result") {
                Some(("warn_unused_result", None))
            } else {
                None
            }
        })
    }

    // The constant value of a `constexpr` object's initializer, for
    // folding uses in constant expressions. A `constexpr` object must
    // be initialized, and a pointer one only with a null pointer
    // constant (as gcc diagnoses both).
    fn constexpr_value(
        &mut self,
        ty: &CType,
        init: Option<&Initializer>,
        span: &Span,
    ) -> Result<Option<CxConst>> {
        let Some(init) = init else {
            return Err(span.clone().into_error(anyhow!(
                "'constexpr' requires an initialized data declaration"
            )));
        };
        match ty.unqual_top() {
            CType::Ptr(_) => {
                let ok = match init {
                    Initializer::Expr(e) => expr_is_null_literal(&e.kind),
                    Initializer::List { items, .. } => items.is_empty(),
                };
                if !ok {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("'constexpr' pointer initializer is not null")));
                }
                Ok(Some(CxConst::Null))
            }
            CType::Int(i) => Ok(self.constexpr_int(init).map(|v| CxConst::Int(v, *i))),
            CType::Enum(e) => Ok(self
                .constexpr_int(init)
                .map(|v| CxConst::Int(v, e.0.underlying().unwrap_or(IntTy::Int)))),
            _ => Ok(None),
        }
    }

    fn constexpr_int(&mut self, init: &Initializer) -> Option<i128> {
        let Initializer::Expr(e) = init else {
            return None;
        };
        let v = self.check_unevaluated_val(e.clone()).ok()?;
        match &v.const_val {
            ConstVal::Known(iv) => Some(*iv),
            _ => None,
        }
    }

    fn warn_deprecated(&mut self, span: Span, name: &str, msg: &Option<String>) {
        let suffix = match msg {
            Some(msg) => format!(": {msg}"),
            None => String::new(),
        };
        self.warn(span, format!("`{name}` is deprecated{suffix}"));
    }

    fn string_attr(
        &mut self,
        attrs: &[ast::Attr],
        suffix: &[ast::Attr],
        name: &str,
        mut value: Option<String>,
    ) -> Result<Option<String>> {
        for attr in attrs
            .iter()
            .chain(suffix)
            .filter(|a| Self::is_gnu_attr(a, name))
        {
            let ast::AttrArgs::StringLit(s) = &attr.args else {
                return Err(attr
                    .span
                    .clone()
                    .into_error(anyhow!("`{name}` attribute requires a string literal")));
            };
            let s = s.split('\0').next().unwrap();
            if s.is_empty() {
                return Err(attr
                    .span
                    .clone()
                    .into_error(anyhow!("`{name}` attribute requires a nonempty name")));
            }
            match &value {
                None => value = Some(s.to_owned()),
                Some(prev) if prev != s => self.warn(
                    attr.span.clone(),
                    format!(
                        "ignoring `{name}` attribute that conflicts with a previous declaration"
                    ),
                ),
                Some(_) => {}
            }
        }
        Ok(value)
    }

    fn record_symvers(
        emission: &mut crate::types::EmissionAttrs,
        attrs: &[ast::Attr],
        suffix: &[ast::Attr],
    ) -> Result<()> {
        for attr in attrs
            .iter()
            .chain(suffix)
            .filter(|a| Self::is_gnu_attr(a, "symver"))
        {
            let ast::AttrArgs::StringLit(version) = &attr.args else {
                return Err(attr
                    .span
                    .clone()
                    .into_error(anyhow!("`symver` attribute requires a string literal")));
            };
            let version = version.split('\0').next().unwrap();
            if !version
                .split_once('@')
                .is_some_and(|(_, node)| !node.strip_prefix('@').unwrap_or(node).contains('@'))
            {
                return Err(attr.span.clone().into_error(anyhow!(
                    "symver attribute argument must have format `name@nodename` or `name@@nodename`"
                )));
            }
            if !emission.symvers.iter().any(|v| v == version) {
                emission.symvers.push(version.to_owned());
            }
        }
        Ok(())
    }

    fn weakref_attr(attrs: &[ast::Attr], suffix: &[ast::Attr]) -> Result<(bool, Option<String>)> {
        let mut present = false;
        let mut target = None;
        for attr in attrs
            .iter()
            .chain(suffix)
            .filter(|a| Self::is_gnu_attr(a, "weakref"))
        {
            present = true;
            match &attr.args {
                ast::AttrArgs::None | ast::AttrArgs::Empty => {}
                ast::AttrArgs::StringLit(name) if !name.is_empty() => {
                    target = Some(name.split('\0').next().unwrap().to_owned());
                }
                _ => {
                    return Err(attr.span.clone().into_error(anyhow!(
                        "`weakref` attribute requires a string literal target"
                    )));
                }
            }
        }
        Ok((present, target))
    }

    fn check_symver_definition(
        emission: &crate::types::EmissionAttrs,
        linkage: Linkage,
        defined: bool,
        span: &Span,
    ) -> Result<()> {
        if !emission.symvers.is_empty() && linkage != Linkage::External {
            return Err(span
                .clone()
                .into_error(anyhow!("versioned symbol must be public")));
        }
        if !emission.symvers.is_empty() && !defined {
            return Err(span
                .clone()
                .into_error(anyhow!("symbol needs to be defined to have a version")));
        }
        Ok(())
    }

    fn priority_attr(
        &mut self,
        attrs: &[ast::Attr],
        suffix: &[ast::Attr],
        name: &str,
    ) -> Result<Option<u16>> {
        let mut priority = None;
        for attr in attrs
            .iter()
            .chain(suffix)
            .filter(|a| Self::is_gnu_attr(a, name))
        {
            let err = || {
                attr.span.clone().into_error(anyhow!(
                    "{name} priorities must be integers from 0 to 65535 inclusive"
                ))
            };
            let value = match &attr.args {
                ast::AttrArgs::None | ast::AttrArgs::Empty => u16::MAX,
                ast::AttrArgs::Expr(cell) => {
                    let expr =
                        std::mem::replace(&mut *cell.borrow_mut(), ast::AttrExpr::Resolved(0));
                    match expr {
                        ast::AttrExpr::Resolved(value) => value as u16,
                        ast::AttrExpr::Pending(expr) => {
                            let checked = self.check_unevaluated_val(expr)?;
                            let ty = checked.scalar_ty().int().ok_or_else(err)?;
                            let raw = checked.const_val.into_ice()?.ok_or_else(err)?;
                            if (ty.is_signed() && raw < 0) || (raw as u128) > u128::from(u16::MAX) {
                                return Err(err());
                            }
                            *cell.borrow_mut() = ast::AttrExpr::Resolved(raw as u64);
                            raw as u16
                        }
                    }
                }
                _ => return Err(err()),
            };
            if value <= 100 {
                self.warn(
                    attr.span.clone(),
                    format!("{name} priorities from 0 to 100 are reserved for the implementation"),
                );
            }
            priority = Some(value);
        }
        Ok(priority)
    }

    fn sentinel_attr(&mut self, attr: &ast::Attr, variadic: bool) -> Result<Option<u64>> {
        if matches!(attr.args, ast::AttrArgs::Other) {
            return Err(attr.span.clone().into_error(anyhow!(
                "wrong number of arguments specified for `sentinel` attribute"
            )));
        }
        if !variadic {
            self.warn(
                attr.span.clone(),
                "`sentinel` attribute only applies to variadic functions",
            );
            return Ok(None);
        }
        let pos = match &attr.args {
            ast::AttrArgs::None | ast::AttrArgs::Empty => Some(0),
            ast::AttrArgs::Expr(cell) => {
                let expr = match &*cell.borrow() {
                    ast::AttrExpr::Resolved(pos) => return Ok(Some(*pos)),
                    ast::AttrExpr::Pending(expr) => expr.clone(),
                };
                let value = self.check_unevaluated_val(expr)?;
                match (value.scalar_ty().int(), value.const_val.into_ice()?) {
                    (Some(ty), Some(raw)) if ty.is_signed() && raw < 0 => {
                        self.warn(attr.span.clone(), "sentinel position is less than zero");
                        return Ok(None);
                    }
                    (Some(_), Some(raw)) => Some(raw as u64),
                    _ => None,
                }
            }
            _ => None,
        };
        if pos.is_none() {
            self.warn(
                attr.span.clone(),
                "sentinel position is not an integer constant",
            );
        }
        Ok(pos)
    }

    // Is this a GNU `mode` attribute (`__attribute__((mode(...)))`,
    // `__attribute__((__mode__(...)))`, or `[[gnu::mode(...))]]`)?
    fn is_mode_attr(attr: &ast::Attr) -> bool {
        attr.name == "mode"
            && (attr.style == ast::AttrStyle::Gnu
                || matches!(attr.prefix.as_deref(), Some("gnu" | "__gnu__")))
    }

    // A `mode` attribute on something that is not a type (a function, say)
    // is an error in gcc, not a silent ignore.
    fn reject_mode_attrs(&self, attrs: &[ast::Attr]) -> Result<()> {
        for attr in attrs {
            if Self::is_mode_attr(attr) {
                let name = mode_attr_name(attr)?;
                return Err(attr
                    .span
                    .clone()
                    .into_error(anyhow!("mode `{name}` applied to inappropriate type")));
            }
        }
        Ok(())
    }

    // Apply any `mode` attributes to `ty`, as gcc does for the integer
    // (and matching floating) modes x86-64 defines. Signedness comes from
    // the base type; the mode supplies the width.
    fn apply_mode_attrs(&self, ty: CType, attrs: &[ast::Attr]) -> Result<CType> {
        let mut ty = ty;
        for attr in attrs {
            if !Self::is_mode_attr(attr) {
                continue;
            }
            let name = mode_attr_name(attr)?;
            ty = apply_one_mode(ty, &name, attr)?;
        }
        Ok(ty)
    }

    fn is_vector_size_attr(attr: &ast::Attr) -> bool {
        attr.name == "vector_size"
            && (attr.style == ast::AttrStyle::Gnu
                || matches!(attr.prefix.as_deref(), Some("gnu" | "__gnu__")))
    }

    // Apply any `vector_size` attributes to `ty` (GNU): the result is a
    // vector of `bytes` bytes over `ty`'s scalar element type, whose
    // component count must be a power of two.
    fn apply_vector_attrs(&mut self, ty: CType, attrs: &[ast::Attr]) -> Result<CType> {
        let mut ty = ty;
        for attr in attrs.iter().filter(|a| Self::is_vector_size_attr(a)) {
            let err = |msg: String| attr.span.clone().into_error(anyhow!("{msg}"));
            let bytes = match &attr.args {
                ast::AttrArgs::Expr(cell) => {
                    let cached = match &*cell.borrow() {
                        ast::AttrExpr::Resolved(v) => Some(*v),
                        ast::AttrExpr::Pending(_) => None,
                    };
                    match cached {
                        Some(v) => v as i128,
                        None => {
                            let expr = match std::mem::replace(
                                &mut *cell.borrow_mut(),
                                ast::AttrExpr::Resolved(0),
                            ) {
                                ast::AttrExpr::Pending(e) => e,
                                ast::AttrExpr::Resolved(_) => unreachable!(),
                            };
                            let checked = self.check_unevaluated_val(expr)?;
                            let span = checked.span().clone();
                            let ity = checked.scalar_ty().int().ok_or_else(|| {
                                span.clone().into_error(anyhow!(
                                    "`vector_size` attribute requires an integer constant"
                                ))
                            })?;
                            let Some(v) = checked.const_val.into_ice()? else {
                                return Err(span.into_error(anyhow!(
                                    "`vector_size` attribute requires an integer constant"
                                )));
                            };
                            let v = if ity.is_signed() {
                                v as i128
                            } else {
                                v as u64 as i128
                            };
                            *cell.borrow_mut() = ast::AttrExpr::Resolved(v as u64);
                            v
                        }
                    }
                }
                _ => {
                    return Err(err(
                        "wrong number of arguments specified for `vector_size` attribute".into(),
                    ));
                }
            };
            if bytes < 0 {
                return Err(err(format!(
                    "`vector_size` attribute argument value `{bytes}` is negative"
                )));
            }
            if bytes == 0 {
                return Err(err("zero vector size".into()));
            }
            let bytes = bytes as u64;
            ty = self.vectorize_base(ty, bytes, &attr.span)?;
        }
        Ok(ty)
    }

    // Apply one `vector_size(N)` to the base type of `ty`, rebuilding any
    // pointer/array/function derivation around the vector: gcc applies
    // the attribute declarator-wide to the base type, so `int *p` with
    // the attribute is a pointer to a vector (a vector of pointers
    // cannot be spelled in gcc). Qualifiers and alignment overrides on
    // the layers between stay where they were.
    fn vectorize_base(&self, ty: CType, bytes: u64, span: &Span) -> Result<CType> {
        let err = |msg: String| span.clone().into_error(anyhow!("{msg}"));
        match ty {
            CType::Ptr(inner) => Ok(CType::Ptr(Box::new(
                self.vectorize_base(*inner, bytes, span)?,
            ))),
            CType::Array(elem, len) => Ok(CType::Array(
                Box::new(self.vectorize_base(*elem, bytes, span)?),
                len,
            )),
            CType::Vla(elem, bound) => Ok(CType::Vla(
                Box::new(self.vectorize_base(*elem, bytes, span)?),
                bound,
            )),
            CType::Qual(q, inner) => Ok(CType::qualified(
                q,
                self.vectorize_base(*inner, bytes, span)?,
            )),
            CType::Aligned(a, inner) => Ok(CType::Aligned(
                a,
                Box::new(self.vectorize_base(*inner, bytes, span)?),
            )),
            CType::Atomic(inner) => Ok(CType::Atomic(Box::new(
                self.vectorize_base(*inner, bytes, span)?,
            ))),
            CType::Func(f) => {
                let mut f = *f;
                f.ret = self.vectorize_base(f.ret, bytes, span)?;
                Ok(CType::Func(Box::new(f)))
            }
            base => {
                let elem = base.unqual_top().clone();
                // a vector of pointers cannot be spelled in gcc (the
                // attribute names the base type — see the peeling above);
                // one formed any other way stays rejected here rather
                // than being silently miscompiled
                let valid_elem = !base.is_vector()
                    && (matches!(
                        elem.unatomic(),
                        CType::Float
                            | CType::Double
                            | CType::Float32
                            | CType::Float64
                            | CType::Float16
                            | CType::LongDouble
                            | CType::Float128
                    ) || matches!(elem.unatomic(), CType::Int(i) if *i != IntTy::Bool));
                if !valid_elem {
                    return Err(err("invalid vector type for attribute `vector_size`".into()));
                }
                let elem_size = elem.layout().expect("vector element is complete").size;
                if !bytes.is_multiple_of(elem_size) {
                    return Err(err(
                        "vector size not an integral multiple of component size".into(),
                    ));
                }
                let count = bytes / elem_size;
                if count > 2_147_483_646 {
                    return Err(err(format!(
                        "number of vector components {count} exceeds 2147483646"
                    )));
                }
                if !count.is_power_of_two() {
                    return Err(err(format!(
                        "number of vector components {count} not a power of two"
                    )));
                }
                Ok(CType::Vector(Box::new(elem.erase_quals()), bytes))
            }
        }
    }

    fn is_visibility_attr(attr: &ast::Attr) -> bool {
        attr.name == "visibility"
            && (attr.style == ast::AttrStyle::Gnu
                || matches!(attr.prefix.as_deref(), Some("gnu" | "__gnu__")))
    }

    fn resolve_visibility_attrs(
        &self,
        attrs_a: &[ast::Attr],
        attrs_b: &[ast::Attr],
        name: &str,
    ) -> Result<Option<crate::types::Visibility>> {
        let mut chosen: Option<crate::types::Visibility> = None;
        for attr in attrs_a.iter().chain(attrs_b.iter()) {
            if !Self::is_visibility_attr(attr) {
                continue;
            }
            let vis = match &attr.args {
                ast::AttrArgs::StringLit(s) => match crate::types::Visibility::parse(s) {
                    Some(v) => v,
                    None => {
                        return Err(attr.span.clone().into_error(anyhow!(
                            "attribute `visibility` argument must be one of `default`, `hidden`, \
                             `protected`, or `internal`"
                        )));
                    }
                },
                ast::AttrArgs::None | ast::AttrArgs::Empty => {
                    return Err(attr.span.clone().into_error(anyhow!(
                        "wrong number of arguments specified for `visibility` attribute"
                    )));
                }
                _ => {
                    return Err(attr
                        .span
                        .clone()
                        .into_error(anyhow!("visibility argument not a string")));
                }
            };
            if let Some(prev) = chosen
                && prev != vis
            {
                return Err(attr
                    .span
                    .clone()
                    .into_error(anyhow!("`{name}` redeclared with different visibility")));
            }
            chosen = Some(vis);
        }
        Ok(chosen)
    }

    fn is_aligned_attr(attr: &ast::Attr) -> bool {
        attr.name == "aligned"
            && (attr.style == ast::AttrStyle::Gnu
                || matches!(attr.prefix.as_deref(), Some("gnu" | "__gnu__")))
    }

    fn reject_aligned_attrs(&self, attrs: &[ast::Attr]) -> Result<()> {
        if let Some(attr) = attrs.iter().find(|a| Self::is_aligned_attr(a)) {
            return Err(attr
                .span
                .clone()
                .into_error(anyhow!("`aligned` attribute is not yet supported (TBD)")));
        }
        Ok(())
    }

    // Resolve any `aligned` / `gnu::aligned` attributes in `attrs`, returning
    // the largest requested alignment (or `None` if no `aligned` attribute is
    // present or all requested 0). Bare `aligned` gives x86-64's max useful
    // alignment (16 bytes).
    fn resolve_aligned_attrs(&mut self, attrs: &[ast::Attr]) -> Result<Option<(u64, Span)>> {
        const BIGGEST_ALIGNMENT: u64 = 16;
        const MAX_OBJ_ALIGN: u64 = 1 << 28;
        let mut best: Option<(u64, Span)> = None;
        for attr in attrs {
            if !Self::is_aligned_attr(attr) {
                continue;
            }
            let align = match &attr.args {
                ast::AttrArgs::None | ast::AttrArgs::Empty => BIGGEST_ALIGNMENT,
                ast::AttrArgs::Expr(cell) => {
                    let cached = match &*cell.borrow() {
                        ast::AttrExpr::Resolved(a) => Some(*a),
                        ast::AttrExpr::Pending(_) => None,
                    };
                    if let Some(a) = cached {
                        a
                    } else {
                        let expr = match std::mem::replace(
                            &mut *cell.borrow_mut(),
                            ast::AttrExpr::Resolved(0),
                        ) {
                            ast::AttrExpr::Pending(e) => e,
                            ast::AttrExpr::Resolved(_) => unreachable!(),
                        };
                        let checked = self.check_unevaluated_val(expr)?;
                        let span = checked.span().clone();
                        let Some(ity) = checked.scalar_ty().int() else {
                            return Err(span.into_error(anyhow!(
                                "requested alignment is not an integer constant"
                            )));
                        };
                        let Some(v) = checked.const_val.into_ice()? else {
                            return Err(span.into_error(anyhow!(
                                "requested alignment is not an integer constant"
                            )));
                        };
                        if ity.is_signed() && v < 0 {
                            return Err(span.into_error(anyhow!("requested alignment is negative")));
                        }
                        let Ok(a) = u64::try_from(v as u128) else {
                            return Err(span.into_error(anyhow!(
                                "requested alignment exceeds object file maximum {MAX_OBJ_ALIGN}"
                            )));
                        };
                        if a != 0 && !a.is_power_of_two() {
                            return Err(span.into_error(anyhow!(
                                "requested alignment {a} is not a power of two"
                            )));
                        }
                        if a > MAX_OBJ_ALIGN {
                            return Err(span.into_error(anyhow!(
                                "requested alignment {a} exceeds object file maximum {MAX_OBJ_ALIGN}"
                            )));
                        }
                        *cell.borrow_mut() = ast::AttrExpr::Resolved(a);
                        a
                    }
                }
                _ => {
                    return Err(attr
                        .span
                        .clone()
                        .into_error(anyhow!("requested alignment is not an integer constant")));
                }
            };
            if align != 0 && best.as_ref().is_none_or(|(b, _)| align > *b) {
                best = Some((align, attr.span.clone()));
            }
        }
        Ok(best)
    }

    fn check_attrs(&mut self, attrs: &[ast::Attr]) -> Result<()> {
        for attr in attrs {
            // `[[gnu::packed]]` is the GNU attribute too
            let gnu = attr.style == ast::AttrStyle::Gnu
                || matches!(attr.prefix.as_deref(), Some("gnu" | "__gnu__"));
            if gnu && gnu_attr_is_tbd(&attr.name) {
                return Err(attr.span.clone().into_error(anyhow!(
                    "`{}` attribute is not yet supported (TBD)",
                    attr.name
                )));
            }
            if gnu
                && ((attr.name == "cleanup"
                    && matches!(attr.args, ast::AttrArgs::None | ast::AttrArgs::Empty))
                    || (matches!(
                        attr.name.as_str(),
                        "common"
                            | "nocommon"
                            | "used"
                            | "unused"
                            | "externally_visible"
                            | "no_reorder"
                            | "noipa"
                            | "noclone"
                            | "no_icf"
                            | "flatten"
                            | "noreturn"
                            | "const"
                            | "pure"
                            | "returns_nonnull"
                    ) && !matches!(attr.args, ast::AttrArgs::None | ast::AttrArgs::Empty)))
            {
                return Err(attr.span.clone().into_error(anyhow!(
                    "wrong number of arguments specified for `{}` attribute",
                    attr.name
                )));
            }
            // `target` is accepted and ignored: it only widens the ISA
            // of one function, and this backend emits the baseline ISA
            // everywhere, so dispatch clones calling it (zstd's BMI2
            // bodies, xxhash's SSE2 kernels) stay correct, just slower.
            // (`target_clones` on a single definition compiles the
            // same way, as the baseline clone.) The argument shape
            // is validated as gcc does (string literals).
            // `optimize` likewise only retunes per-function flags
            // (zstd's `no-tree-vectorize` on its decompress loops);
            // ignoring it cannot change semantics.
            if gnu
                && attr.name == "optimize"
                && matches!(attr.args, ast::AttrArgs::None | ast::AttrArgs::Empty)
            {
                return Err(attr.span.clone().into_error(anyhow!(
                    "wrong number of arguments specified for `optimize` attribute"
                )));
            }
            if gnu && attr.name == "target" {
                match &attr.args {
                    ast::AttrArgs::StringLit(_) => {}
                    ast::AttrArgs::List(args)
                        if !args.is_empty()
                            && args.iter().all(|a| matches!(a, ast::AttrArg::Str(_))) => {}
                    ast::AttrArgs::None | ast::AttrArgs::Empty => {
                        return Err(attr.span.clone().into_error(anyhow!(
                            "wrong number of arguments specified for `target` attribute"
                        )));
                    }
                    _ => {
                        return Err(attr
                            .span
                            .clone()
                            .into_error(anyhow!("attribute `target` argument is not a string")));
                    }
                }
            }
        }
        Ok(())
    }

    fn resolve_cleanup_attrs(
        &mut self,
        obj: ObjId,
        var_name: &str,
        qual_ty: &CType,
        register: bool,
        attrs: &[ast::Attr],
    ) -> Result<Option<checked::Cleanup>> {
        let mut resolved = None;
        for attr in attrs {
            let fn_name = match &attr.args {
                ast::AttrArgs::None | ast::AttrArgs::Empty => {
                    return Err(attr.span.clone().into_error(anyhow!(
                        "wrong number of arguments specified for `cleanup` attribute"
                    )));
                }
                ast::AttrArgs::Ident(name) => name.as_str(),
                _ => {
                    return Err(attr
                        .span
                        .clone()
                        .into_error(anyhow!("cleanup argument not an identifier")));
                }
            };
            let (id, qfty) = match self.scopes.lookup(fn_name) {
                Some(ScopeEntry::Func { id, ty }) => (*id, ty.clone()),
                _ => {
                    return Err(attr
                        .span
                        .clone()
                        .into_error(anyhow!("cleanup argument not a function")));
                }
            };
            if register {
                return Err(attr.span.clone().into_error(anyhow!(
                    "address of register variable `{var_name}` requested"
                )));
            }
            let mut sig = qfty.func_ty();
            if qfty.prototyped {
                if qfty.kr {
                    sig.params = sig.params.iter().map(promoted_param_ty).collect();
                }
            } else {
                sig.varargs = true;
                sig.params.clear();
            }
            let what = format!("`{fn_name}`");
            if *sig.ret.unatomic() != CType::Void && sig.ret.layout().is_none() {
                return Err(attr.span.clone().into_error(anyhow!(
                    "calling {what} with incomplete return type `{}`",
                    sig.ret
                )));
            }
            if let Some((i, p)) = sig
                .params
                .iter()
                .enumerate()
                .find(|(_, p)| p.layout().is_none())
            {
                return Err(attr.span.clone().into_error(anyhow!(
                    "parameter {} of {what} has incomplete type `{p}`",
                    i + 1
                )));
            }
            if sig.params.len() > 1 || (!sig.varargs && sig.params.is_empty()) {
                return Err(attr.span.clone().into_error(anyhow!(
                    "{what} takes {}{} argument(s), but 1 given",
                    if sig.varargs { "at least " } else { "" },
                    sig.params.len()
                )));
            }
            let arg_ty = CType::Ptr(Box::new(qual_ty.clone()));
            if let Some(pty) = sig.params.first() {
                if pty.is_agg_value() {
                    let ok = pty
                        .record()
                        .and_then(RecordRef::transparent_union)
                        .is_some_and(|def| {
                            def.members.iter().any(|m| {
                                !m.is_unnamed_bit_field()
                                    && matches!(m.ty.unqual_top(), CType::Ptr(dp) if pointee_assignable(dp.unqual_top(), qual_ty.unqual_top(), true, true))
                            })
                        });
                    if !ok {
                        return Err(attr.span.clone().into_error(anyhow!(
                            "passing argument 1 of {what} from incompatible type `{arg_ty}`"
                        )));
                    }
                } else {
                    let place = Place::local(obj);
                    let addr = ValExpr::addr_of(place, attr.span.clone());
                    let arg_val = CheckedVal::from_scalar(addr, arg_ty, ConstVal::NotIce);
                    self.convert_assign(pty, arg_val)?;
                }
            }
            let call_ty = if qfty.prototyped {
                erase_func_ty(&qfty)
            } else {
                erase_sig(&sig)
            };
            resolved = Some(checked::Cleanup { func: id, sig: call_ty, span: attr.span.clone() });
        }
        Ok(resolved)
    }

    fn declare_func(
        &mut self,
        mut header: FuncHeader,
        defined: bool,
        file_scope: bool,
        span: &Span,
    ) -> Result<(FuncId, QFuncTy, Vec<ProtoParam>, ProtoEnums)> {
        self.check_attrs(&header.attrs)?;
        self.check_attrs(&header.func_attrs)?;
        self.reject_mode_attrs(&header.attrs)?;
        self.reject_mode_attrs(&header.func_attrs)?;
        let alignment = merge_opt_align(
            self.resolve_aligned_attrs(&header.attrs)?,
            self.resolve_aligned_attrs(&header.func_attrs)?,
        );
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
        if matches!(ret.unqual_top(), CType::Array(..) | CType::Vla(..)) {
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
        // An identifier list is only ever an old-style definition head
        // (6.9.1p2): in a declaration it is an error in every mode.
        // C23 removed the definition form, but its grammar removal carries
        // no constraint forbidding it and gcc accepts the form in C23 modes
        // with a warning, so accept it silently here too: C23 requires a
        // diagnostic (a warning) once chellsey has a warning mechanism.
        let kr = !header.kr_names.is_empty();
        if kr && !defined {
            return Err(span.clone().into_error(anyhow!(
                "parameter names without types in a function declaration"
            )));
        }
        let header_params = if kr {
            merge_kr_params(
                std::mem::take(&mut header.kr_names),
                std::mem::take(&mut header.kr_decls),
            )?
        } else {
            header.params
        };
        if header.varargs && header_params.is_empty() && self.mode.std < Std::C23 {
            self.warn_pedantic(
                span.clone(),
                "ISO C requires a named argument before `...` before C23",
            );
        }
        if defined && !kr && self.mode.std < Std::C23 {
            for p in &header_params {
                if p.name.is_none() {
                    self.warn_pedantic(
                        p.span.clone(),
                        "ISO C does not support omitting parameter name in function definition before C23",
                    );
                }
            }
        }
        let (param_tys, mut proto_params, proto_enums) =
            self.resolve_func_params(header_params, kr)?;
        let ret_scalar = resolve_return_type(ret, span)?;
        if defined {
            check_complete_signature(ret_scalar.as_ref(), &param_tys, span)?;
        }
        // gcc's -Wpsabi notes for over-16-byte vectors in a signature
        let over16 = |t: &CType| t.vector().is_some_and(|(_, b)| b > 16);
        if ret_scalar.as_ref().is_some_and(|r| over16(r)) {
            self.warn(
                span.clone(),
                "AVX vector return without AVX enabled changes the ABI",
            );
        }
        for p in &param_tys {
            if over16(p) {
                self.warn(
                    span.clone(),
                    "AVX vector argument without AVX enabled changes the ABI",
                );
            }
        }
        let ty = QFuncTy {
            ret: ret_scalar,
            params: param_tys,
            varargs: header.varargs,
            // C23 reads `()` as `(void)` (N3220 6.7.7.4p13); a K&R
            // definition's identifier list is no prototype either
            prototyped: !kr && (!header.empty_parens || self.mode.std >= Std::C23),
            kr,
        };

        let name = header.name;
        if name == "main" && header.func_specs.inline {
            return Err(span
                .clone()
                .into_error(anyhow!("cannot inline function `main`")));
        }
        if name == "main" && header.func_specs.noreturn {
            return Err(span
                .clone()
                .into_error(anyhow!("`main` declared `_Noreturn`")));
        }
        let gnu_attr = Self::has_gnu_attr(&header.attrs, "gnu_inline")
            || Self::has_gnu_attr(&header.func_attrs, "gnu_inline");
        let inline = header.func_specs.inline;
        if gnu_attr && !inline {
            self.warn(
                span.clone(),
                "`gnu_inline` attribute ignored without `inline`",
            );
        }
        let gnu_semantics = self.mode.gnu_inline || gnu_attr;
        let is_extern = header.storage.class == Some(StorageClass::Extern);
        // 6.7.4p7: a file-scope declaration that is not `inline`, or that
        // carries `extern`, makes the definition an external definition.
        let external_decl = file_scope && (!inline || is_extern);
        // 5.1.2.3.2 constrains the definition; gcc accepts a mismatched
        // declaration alone, and a later definition must agree with it anyway
        if name == "main" && defined {
            if let Some(problem) = main_signature_problem(&erase_func_ty(&ty), header.varargs) {
                // gcc -Wmain: a warning in every mode, an error only
                // under -Werror/-pedantic-errors (warn_always).
                self.warn_always(span.clone(), problem);
            }
        }
        // objects and functions with linkage share one name space of
        // entities (6.2.2p2), so an object entity of the name conflicts
        if matches!(
            self.scopes.lookup_current(&name),
            Some(
                ScopeEntry::Obj(_)
                    | ScopeEntry::ProtoParam(_)
                    | ScopeEntry::Typedef(_)
                    | ScopeEntry::Enum { .. }
                    | ScopeEntry::Static { .. }
            )
        ) || self.linked_objs.contains_key(&name)
        {
            return Err(span
                .clone()
                .into_error(anyhow!("conflicting declaration of `{name}`")));
        }
        // `static` gives internal linkage (6.2.2p3); otherwise a function
        // takes the linkage of the entity already declared (p4–p5)
        let is_static = header.storage.class == Some(StorageClass::Static);
        // GNU `weak` sticks to the entity from any declaration (gcc marks
        // even a later plain definition weak); it needs external linkage.
        let weak = Self::has_gnu_attr(&header.attrs, "weak")
            || Self::has_gnu_attr(&header.func_attrs, "weak");
        if weak && is_static {
            return Err(span
                .clone()
                .into_error(anyhow!("weak declaration of `{name}` must be public")));
        }

        let (func_id, visible_ty) = match self.extern_funcs.get(&name).copied() {
            None => {
                let linkage = if is_static {
                    Linkage::Internal
                } else {
                    Linkage::External
                };
                let (_, func_id) = self.info.insert_func(
                    name.clone(),
                    erase_func_ty(&ty),
                    linkage,
                    defined,
                    defined && inline,
                    external_decl,
                    weak,
                    span.clone(),
                );
                self.extern_funcs.insert(name.clone(), func_id);
                self.qual_funcs.insert(func_id, ty.clone());
                (func_id, ty)
            }
            Some(func_id) => {
                if is_static && self.info.funcs()[func_id].linkage() == Linkage::External {
                    return Err(span.clone().into_error(anyhow!(
                        "static declaration of `{name}` follows non-static declaration"
                    )));
                }
                let prev = self.qual_funcs[&func_id].clone();
                let prev_defined = self.info.funcs()[func_id].defined();
                let Some(entity_comp) = prev.composite(prev_defined, &ty, defined) else {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("conflicting declaration of `{name}`")));
                };
                self.qual_funcs.insert(func_id, entity_comp.clone());
                // A K&R definition composing with an earlier prototype
                // receives the prototype's parameter types as arrivals
                // (the composite prototype governs both ends; see
                // `composite`). Records arrive unchanged either way.
                if defined && ty.kr && prev.prototyped && !prev.kr {
                    for (index, p) in proto_params.iter_mut().enumerate() {
                        let Some(krp) = &p.kr else { continue };
                        if krp.record {
                            continue;
                        }
                        let Some(arrival) = prev.params.get(index) else {
                            continue;
                        };
                        p.ty = ParamTy::Scalar(scalar_ty_of(arrival));
                        self.info
                            .set_proto_param_ty(p.decl, ObjectTy::Scalar(erase_scalar(arrival)));
                        self.qual_decls.insert(p.decl, arrival.clone());
                    }
                }
                if weak && self.info.funcs()[func_id].linkage() == Linkage::Internal {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("weak declaration of `{name}` must be public")));
                }
                let prev = self.info.func_mut(func_id);
                if weak {
                    prev.mark_weak();
                }
                prev.set_ty(erase_func_ty(&entity_comp));
                if defined {
                    let replaces = prev.inline_kind() == crate::types::InlineKind::InlineOnly
                        && prev.inline_decl.is_some_and(|d| d.gnu_semantics)
                        && (!inline || (gnu_semantics && !is_extern));
                    if prev.defined() && !replaces {
                        return Err(span.clone().into_error(anyhow!("redefinition of `{name}`")));
                    }
                    if replaces && !inline {
                        prev.inline_decl = None;
                        prev.always_inline = false;
                    }
                    prev.mark_defined(inline);
                }
                if external_decl {
                    prev.note_external_decl();
                }
                // Composite only with a lexically visible prior declaration of
                // the same function (6.2.7p4).
                let visible_ty = match self.scopes.lookup(&name) {
                    Some(ScopeEntry::Func { id, ty: prev_vis }) if *id == func_id => prev_vis
                        .composite(prev_defined, &ty, defined)
                        .expect("visible declaration is compatible with entity composite"),
                    _ => ty,
                };
                (func_id, visible_ty)
            }
        };
        if inline {
            let func = self.info.func_mut(func_id);
            let decl = func.inline_decl.get_or_insert(checked::InlineDecl {
                gnu_attr,
                gnu_semantics,
                without_extern: false,
            });
            if decl.gnu_attr != gnu_attr {
                return Err(span
                    .clone()
                    .into_error(anyhow!("inconsistent `gnu_inline` attribute on `{name}`")));
            }
            decl.without_extern |= !is_extern;
        }
        if let Some(label) = header.asm_label {
            let func = self.info.func_mut(func_id);
            match &func.asm_label {
                None => func.asm_label = Some(label),
                Some(prev) if *prev != label => self.warn(
                    span.clone(),
                    "asm declaration ignored due to conflict with previous rename",
                ),
                Some(_) => {}
            }
        }
        let func = self.info.func_mut(func_id);
        func.returns_twice |= is_returns_twice_symbol(func.symbol())
            || Self::has_gnu_attr(&header.attrs, "returns_twice")
            || Self::has_gnu_attr(&header.func_attrs, "returns_twice");
        // `always_inline` / `noinline` (either spelling: the parser
        // normalizes `__always_inline__` to `always_inline`, and
        // `has_gnu_attr` also catches the `[[gnu::…]]` forms) stick to
        // the entity from any declaration, like `weak` above. When both
        // appear, the inliner lets `noinline` win.
        let error_attr = self.string_attr(
            &header.attrs,
            &header.func_attrs,
            "error",
            self.info.funcs()[func_id].error_attr().map(str::to_owned),
        )?;
        let warning_attr = self.string_attr(
            &header.attrs,
            &header.func_attrs,
            "warning",
            self.info.funcs()[func_id].warning_attr().map(str::to_owned),
        )?;
        let (nonnull_all, nonnull_params, nonnull_zero) =
            Self::nonnull_attrs(&header.attrs, &header.func_attrs);
        let format_attr = self.format_attr_of(
            &header.attrs,
            &header.func_attrs,
            visible_ty.prototyped.then_some(visible_ty.params.len()),
        )?;
        let format_arg_params = Self::format_arg_attrs(&header.attrs, &header.func_attrs);
        let mut sentinel = self.info.funcs()[func_id].sentinel;
        let mut access = self.info.funcs()[func_id].access.clone();
        let mut deallocators = self.info.funcs()[func_id].deallocators.clone();
        let mut noreturn =
            self.info.funcs()[func_id].emission.noreturn || header.func_specs.noreturn;
        let mut readonly = self.info.funcs()[func_id].emission.call_readonly;
        let mut returns_nonnull = self.info.funcs()[func_id].emission.returns_nonnull;
        for attr in header.attrs.iter().chain(&header.func_attrs) {
            if Self::is_gnu_attr(attr, "malloc") {
                if visible_ty.ret.as_ref().and_then(CType::pointee).is_none() {
                    self.warn(
                        attr.span.clone(),
                        "`malloc` attribute only applies to pointer return types",
                    );
                } else if let Some(deallocator) = self.malloc_deallocator(attr)? {
                    if inline {
                        self.warn(
                            attr.span.clone(),
                            "`malloc` deallocator attribute ignored on inline function",
                        );
                    } else if !deallocators.contains(&deallocator) {
                        self.deallocator_params
                            .entry(deallocator.0.clone())
                            .or_default()
                            .insert(deallocator.1);
                        deallocators.push(deallocator);
                    }
                }
            }
            if Self::is_gnu_attr(attr, "access") {
                let next = Self::access_attr(attr, &visible_ty.params)?;
                if let Some(previous) = access.iter_mut().find(|a| a.pointer == next.pointer) {
                    if previous.mode != next.mode || previous.size != next.size {
                        self.warn(
                            attr.span.clone(),
                            "conflicting `access` specification on parameter",
                        );
                    }
                } else {
                    access.push(next);
                }
            }
            if Self::is_gnu_attr(attr, "noreturn")
                || matches!(attr.standard_name(), Some("noreturn" | "_Noreturn"))
            {
                if readonly {
                    self.warn(
                        attr.span.clone(),
                        "ignoring `noreturn` attribute conflicting with `pure` or `const`",
                    );
                } else {
                    noreturn = true;
                }
            }
            if Self::is_gnu_attr(attr, "const") || Self::is_gnu_attr(attr, "pure") {
                if noreturn {
                    self.warn(
                        attr.span.clone(),
                        format!(
                            "ignoring `{}` attribute conflicting with `noreturn`",
                            attr.name
                        ),
                    );
                } else if visible_ty
                    .ret
                    .as_ref()
                    .is_none_or(|ret| *ret.unatomic() == CType::Void)
                {
                    self.warn(
                        attr.span.clone(),
                        format!("`{}` attribute on function returning void", attr.name),
                    );
                } else {
                    readonly = true;
                }
            }
            if Self::is_gnu_attr(attr, "returns_nonnull") {
                if visible_ty.ret.as_ref().and_then(CType::pointee).is_none() {
                    return Err(attr.span.clone().into_error(anyhow!(
                        "`returns_nonnull` attribute on a function not returning a pointer"
                    )));
                }
                returns_nonnull = true;
            }
            if Self::is_gnu_attr(attr, "sentinel") {
                sentinel = self.sentinel_attr(attr, visible_ty.varargs)?.or(sentinel);
            }
            if Self::is_gnu_attr(attr, "externally_visible")
                && self.info.funcs()[func_id].linkage() == Linkage::Internal
            {
                self.warn(
                    attr.span.clone(),
                    "`externally_visible` attribute only affects public objects",
                );
            }
            if Self::is_gnu_attr(attr, "common") || Self::is_gnu_attr(attr, "nocommon") {
                self.warn(
                    attr.span.clone(),
                    format!("`{}` attribute ignored", attr.name),
                );
            }
        }
        if nonnull_zero {
            self.warn(
                span.clone(),
                "`nonnull` attribute argument value `0` does not refer to a function parameter",
            );
        }
        if visible_ty.prototyped {
            for i in &nonnull_params {
                if *i as usize > visible_ty.params.len() {
                    self.warn(
                        span.clone(),
                        format!(
                            "`nonnull` attribute argument value `{i}` exceeds the number of function parameters {}",
                            visible_ty.params.len()
                        ),
                    );
                }
            }
        }
        let alloc_align = Self::alloc_align_attr(&header.attrs, &header.func_attrs, span)?;
        let alloc_size =
            self.alloc_size_attr(&header.attrs, &header.func_attrs, &visible_ty, span)?;
        if let Some(pos) = alloc_align {
            if pos == 0 {
                self.warn(
                    span.clone(),
                    "`alloc_align` attribute argument value `0` does not refer to a function parameter",
                );
            } else if visible_ty.prototyped && pos as usize > visible_ty.params.len() {
                self.warn(
                    span.clone(),
                    format!(
                        "`alloc_align` attribute argument value `{pos}` exceeds the number of function parameters {}",
                        visible_ty.params.len()
                    ),
                );
            }
        }
        let func = self.info.func_mut(func_id);
        if func.alloc_size.is_none() {
            func.alloc_size = alloc_size;
        }
        if func.alloc_align.is_none()
            && alloc_align.is_some_and(|pos| {
                pos >= 1 && (!visible_ty.prototyped || pos as usize <= visible_ty.params.len())
            })
        {
            func.alloc_align = alloc_align;
        }
        func.always_inline |= Self::has_gnu_attr(&header.attrs, "always_inline")
            || Self::has_gnu_attr(&header.func_attrs, "always_inline");
        func.no_inline |= Self::has_gnu_attr(&header.attrs, "noinline")
            || Self::has_gnu_attr(&header.func_attrs, "noinline")
            || Self::has_gnu_attr(&header.attrs, "noipa")
            || Self::has_gnu_attr(&header.func_attrs, "noipa");
        func.emission.flatten |= Self::has_gnu_attr(&header.attrs, "flatten")
            || Self::has_gnu_attr(&header.func_attrs, "flatten");
        func.emission.noreturn = noreturn;
        func.emission.call_readonly = readonly && !noreturn;
        func.emission.returns_nonnull = returns_nonnull;
        if func.deprecated.is_none() {
            func.deprecated = Self::deprecated_attr(&header.attrs, &header.func_attrs);
        }
        func.error_attr = error_attr;
        func.warning_attr = warning_attr;
        if func.nodiscard.is_none() {
            func.nodiscard = Self::nodiscard_attr(&header.attrs, &header.func_attrs);
        }
        func.nonnull_all |= nonnull_all;
        func.nonnull_params.extend(nonnull_params);
        func.sentinel = sentinel;
        func.access = access;
        func.deallocators = deallocators;
        if format_attr.is_some() {
            func.format_attr = format_attr;
        }
        func.format_arg_params.extend(format_arg_params);
        let prior_target = func.emission.alias.clone();
        let prior_ifunc = func.emission.ifunc;
        let (weakref_attr, weak_target) = Self::weakref_attr(&header.attrs, &header.func_attrs)?;
        let weakref = func.emission.weakref || weakref_attr;
        if weakref && func.linkage() != Linkage::Internal {
            return Err(span
                .clone()
                .into_error(anyhow!("weakref symbol `{name}` must have static linkage")));
        }
        let mut ifunc = prior_ifunc;
        let mut alias = prior_target.clone();
        if file_scope {
            let new_alias = self.string_attr(&header.attrs, &header.func_attrs, "alias", None)?;
            let new_resolver =
                self.string_attr(&header.attrs, &header.func_attrs, "ifunc", None)?;
            if (prior_ifunc || new_resolver.is_some())
                && (weakref || new_alias.is_some() || (prior_target.is_some() && !prior_ifunc))
            {
                return Err(span.clone().into_error(anyhow!(
                    "conflicting alias and ifunc attributes on `{name}`"
                )));
            }
            ifunc |= new_resolver.is_some();
            if let Some(target) = new_resolver.or(weak_target).or(new_alias) {
                if let Some(prior) = &prior_target {
                    if *prior != target {
                        self.warn(
                            span.clone(),
                            format!("conflicting alias target on `{name}`"),
                        );
                    }
                } else {
                    alias = Some(target);
                }
            }
        }
        let func = self.info.func_mut(func_id);
        if ifunc && func.weak() {
            return Err(span
                .clone()
                .into_error(anyhow!("weak `{name}` cannot be defined ifunc")));
        }
        if alias.is_some() && func.defined() {
            return Err(span
                .clone()
                .into_error(anyhow!("`{name}` defined both normally and as an alias")));
        }
        func.emission.alias = alias;
        func.emission.ifunc = ifunc;
        func.emission.weakref = weakref;
        Self::record_symvers(&mut func.emission, &header.attrs, &header.func_attrs)?;
        func.emission.retain |= Self::has_gnu_attr(&header.attrs, "retain")
            || Self::has_gnu_attr(&header.func_attrs, "retain");
        func.emission.used |= Self::has_gnu_attr(&header.attrs, "used")
            || Self::has_gnu_attr(&header.func_attrs, "used");
        if self.info.funcs()[func_id].linkage() == Linkage::Internal {
            if Self::has_gnu_attr(&header.attrs, "visibility")
                || Self::has_gnu_attr(&header.func_attrs, "visibility")
            {
                self.warn(span.clone(), "`visibility` attribute ignored");
            }
        } else {
            let attr_vis =
                self.resolve_visibility_attrs(&header.attrs, &header.func_attrs, &name)?;
            let decl_vis = attr_vis.or(header.pragma_visibility);
            let func = self.info.func_mut(func_id);
            if let Some(vis) = decl_vis {
                if func.visibility_explicit() {
                    if func.visibility() != vis {
                        self.warn(
                            span.clone(),
                            format!(
                                "redeclaration of `{name}` with different visibility \
                                 (old visibility preserved)"
                            ),
                        );
                    }
                } else {
                    func.set_visibility(vis, true);
                }
            } else if (defined || func.emission.alias.is_some()) && !func.visibility_explicit() {
                func.set_visibility(self.default_visibility, false);
            }
        }
        let section = self.info.funcs()[func_id].emission.section.clone();
        self.info.func_mut(func_id).emission.section =
            self.string_attr(&header.attrs, &header.func_attrs, "section", section)?;
        let constructor = self.priority_attr(&header.attrs, &header.func_attrs, "constructor")?;
        let destructor = self.priority_attr(&header.attrs, &header.func_attrs, "destructor")?;
        let emission = &mut self.info.func_mut(func_id).emission;
        emission.constructor = emission.constructor.or(constructor);
        emission.destructor = emission.destructor.or(destructor);
        emission.function_align = emission
            .function_align
            .max(alignment.map(|(align, _)| align));
        if emission.temperature.is_none() {
            emission.temperature = header
                .attrs
                .iter()
                .chain(&header.func_attrs)
                .find_map(|attr| {
                    use crate::types::FunctionTemperature::{Cold, Hot};
                    if Self::is_gnu_attr(attr, "cold") {
                        Some(Cold)
                    } else if Self::is_gnu_attr(attr, "hot") {
                        Some(Hot)
                    } else {
                        None
                    }
                });
        }
        self.scopes.bind_func(name, func_id, visible_ty.clone());
        Ok((func_id, visible_ty, proto_params, proto_enums))
    }

    // Promote the definition's prototype parameters into storage-bearing
    // parameters and bind named ones in the outermost scope (6.2.1p4, 6.9.2p6).
    // An old-style parameter's promoted arrival stays hidden and unnamed;
    // its declared type is a body local initialized from the arrival (the
    // entry conversion of 6.9.1p2), returned as entry declarations for
    // `check_func_body` to run before the body's own statements. A record
    // arrival needs no conversion and is the named parameter itself.
    fn promote_def_params(
        &mut self,
        func: FuncId,
        proto_params: &[ProtoParam],
    ) -> (Vec<checked::Param>, Vec<LocalDecl>) {
        let mut params = Vec::with_capacity(proto_params.len());
        let mut kr_entry = Vec::new();
        for (index, p) in proto_params.iter().enumerate() {
            let obj = self.info.promote_param(p.decl, func, index);
            self.qual_objs.insert(obj, self.qual_decls[&p.decl].clone());
            if let Some(msg) = self.deprecated_decls.get(&p.decl).cloned() {
                self.deprecated_objs.insert(obj, msg);
            }
            if let Some(kr) = &p.kr {
                if kr.record {
                    self.qual_objs.insert(obj, kr.declared.clone());
                    if kr.register {
                        self.register_objs.insert(obj);
                    }
                    self.scopes.bind(kr.name.clone(), ScopeEntry::Obj(obj));
                } else {
                    let ParamTy::Scalar(arrival_ty) = p.ty else {
                        unreachable!("a scalar K&R arrival");
                    };
                    let declared_ty = scalar_ty_of(&kr.declared);
                    let declared_obj = self.info.insert_local(
                        func,
                        kr.name.clone(),
                        ObjectTy::Scalar(erase_scalar(&kr.declared)),
                        kr.span.clone(),
                    );
                    self.qual_objs.insert(declared_obj, kr.declared.clone());
                    if let Some(msg) = self.deprecated_decls.get(&p.decl).cloned() {
                        self.deprecated_objs.insert(declared_obj, msg);
                    }
                    if kr.register {
                        self.register_objs.insert(declared_obj);
                    }
                    self.scopes
                        .bind(kr.name.clone(), ScopeEntry::Obj(declared_obj));
                    let arrival = ValExpr::load(Place::local(obj), arrival_ty, kr.span.clone());
                    let init = if arrival_ty == declared_ty {
                        arrival
                    } else {
                        ValExpr::convert(arrival, declared_ty, kr.span.clone())
                    };
                    kr_entry.push(
                        LocalDecl::scalar(declared_obj, declared_ty, Some(init), kr.span.clone())
                            .with_volatile(is_volatile_object(&kr.declared)),
                    );
                }
            } else {
                if self.register_decls.contains(&p.decl) {
                    self.register_objs.insert(obj);
                }
                if let Some(name) = self.info.objs()[obj].name() {
                    self.scopes.bind(name.to_owned(), ScopeEntry::Obj(obj));
                }
            }
            // A scalar K&R ABI arrival is unnamed. Its named object is the entry local.
            let volatile = p.kr.as_ref().is_none_or(|kr| kr.record)
                && is_volatile_object(&self.qual_objs[&obj]);
            params.push(checked::Param::new(obj, p.ty, volatile));
        }
        (params, kr_entry)
    }

    // N3220 6.7.6: construct a `CType` from parsed specifiers and derivations.
    // Callers impose context-specific constraints (complete object, scalar,
    // return type, cast target) through the typed validators below.
    fn resolve_type(&mut self, parsed: ParsedType, span: &Span) -> Result<CType> {
        self.check_attrs(&parsed.attrs)?;
        // `enum E { ... } __attribute__((packed)) e;` packs the enumeration
        // this declaration defines (if it defines one)
        let enum_packed =
            matches!(parsed.base, ParsedBase::Enum { .. }) && packed_attr(&parsed.attrs);
        if enum_packed {
            self.enum_packed_pending = true;
        }
        let mut ty = self.resolve_base(parsed.base, span)?;
        if enum_packed {
            self.enum_packed_pending = false;
        }
        for d in parsed.derived.into_iter().rev() {
            ty = match d {
                Derived::Ptr(quals, atomic, pattrs) => {
                    self.check_attrs(&pattrs)?;
                    self.reject_aligned_attrs(&pattrs)?;
                    // A `vector_size` after the `*` names the pointee type
                    // (gcc), as does one trailing the whole declarator.
                    let ty = self.apply_vector_attrs(ty, &pattrs)?;
                    // A `mode` after the `*` names the pointer type itself:
                    // only the 64-bit modes are valid there.
                    let ptr = CType::Ptr(Box::new(ty));
                    let ptr = if atomic { CType::atomic(ptr) } else { ptr };
                    self.apply_mode_attrs(CType::qualified(quals, ptr), &pattrs)?
                }
                Derived::Array(dim) => {
                    // A `mode` after the `[...]` would name the array type,
                    // which no mode fits.
                    self.reject_mode_attrs(&dim.attrs)?;
                    self.reject_aligned_attrs(&dim.attrs)?;
                    self.array_of(ty, dim)?
                }
                Derived::Func { params, varargs, empty_parens, kr_names, span, attrs: fattrs } => {
                    self.check_attrs(&fattrs)?;
                    self.reject_mode_attrs(&fattrs)?;
                    self.reject_aligned_attrs(&fattrs)?;
                    // A `vector_size` trailing the declarator names the
                    // return type's base (gcc), as for a pointer declarator.
                    let ty = self.apply_vector_attrs(ty, &fattrs)?;
                    if !kr_names.is_empty() {
                        return Err(span.into_error(anyhow!(
                            "parameter names without types in a function declaration"
                        )));
                    }
                    if matches!(
                        ty.unqual_top(),
                        CType::Array(..) | CType::Vla(..) | CType::Func(_)
                    ) {
                        return Err(
                            span.into_error(anyhow!("function returning an array or function"))
                        );
                    }
                    // `()` is `(void)` in C23 and no prototype before it:
                    // the type carries which one it is.
                    let prototyped = !empty_parens || self.mode.std >= Std::C23;
                    if varargs && params.is_empty() && self.mode.std < Std::C23 {
                        self.warn_pedantic(
                            span.clone(),
                            "ISO C requires a named argument before `...` before C23",
                        );
                    }
                    let (param_tys, ..) = self.resolve_func_params(params, false)?;
                    // a qualified return type does not change the function
                    // type, as `resolve_return_type` has it for declarations
                    let ret = ty.without_top_quals();
                    CType::Func(Box::new(FuncTy {
                        ret,
                        params: param_tys,
                        varargs,
                        prototyped,
                    }))
                }
            };
        }
        // A `mode` in the specifier run names the whole type the declarator
        // derives, as gcc has it: on `int arr[3]` it meets the array.
        ty = self.apply_mode_attrs(ty, &parsed.attrs)?;
        ty = self.apply_vector_attrs(ty, &parsed.attrs)?;
        check_restrict(&ty, span)?;
        Ok(ty)
    }

    // Validate a local object declaration's type once into its qualified
    // sema type and the complete erased `ObjectTy` for the checked program
    // (N3220 6.7p7).
    fn resolve_complete_object(
        &mut self,
        ty: CType,
        name: &str,
        span: &Span,
    ) -> Result<(CType, ObjectTy)> {
        if ty.is_runtime_array() {
            if !supported_object(&ty) {
                return Err(span
                    .clone()
                    .into_error(anyhow!("`{ty}` locals are not yet supported (TBD)")));
            }
            let erased = ty.erase_quals();
            return Ok((ty, ObjectTy::RuntimeArray(erased)));
        }
        match ty.unatomic().clone() {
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
            CType::Record(record) => match ty.layout() {
                Some(layout) => Ok((ty, ObjectTy::Record { ty: CType::Record(record), layout })),
                None => Err(span.clone().into_error(anyhow!(
                    "storage size of `{name}` isn't known (incomplete type `{ty}`)"
                ))),
            },
            CType::Vector(elem, bytes) => {
                if !supported_object(&elem) {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("`{ty}` locals are not yet supported (TBD)")));
                }
                let layout = ty.layout().expect("vector types are complete");
                let count = bytes / elem.layout().expect("vector element is complete").size;
                Ok((
                    ty,
                    ObjectTy::Vector { elem: Box::new(elem.erase_quals()), count, layout },
                ))
            }
            // a bare `__va_list_tag` object rides the record shape
            CType::VaListTag => {
                let layout = ty.layout().expect("va_list_tag is complete");
                Ok((ty.clone(), ObjectTy::Record { ty: ty.clone(), layout }))
            }
            // an `_Atomic` one is aligned to its size (when that is 8 or 16)
            complex @ CType::Complex(_) => {
                let layout = ty.layout().expect("complex types are complete");
                Ok((ty, ObjectTy::Record { ty: complex, layout }))
            }
            CType::Enum(e) if e.0.underlying().is_none() => Err(span.clone().into_error(anyhow!(
                "variable `{name}` declared with incomplete type `{ty}`"
            ))),
            _ => match into_supported_scalar(ty.clone()) {
                Ok(scalar) => Ok((ty, ObjectTy::Scalar(erase_scalar(&scalar)))),
                Err(ty) => Err(span
                    .clone()
                    .into_error(anyhow!("`{ty}` locals are not yet supported (TBD)"))),
            },
        }
    }

    fn array_of(&mut self, elem: CType, dim: ArrayDim) -> Result<CType> {
        self.check_attrs(&dim.attrs)?;
        let span = dim.span;
        let err = |msg: &str| span.clone().into_error(anyhow!("{msg}"));
        // `static` and type qualifiers in brackets are legal only on the
        // outermost array derivation of a function parameter (6.7.6.3p7);
        // `resolve_func_params` strips them there before resolving, so
        // any that reach this point are misplaced
        if dim.is_static || !dim.quals.is_empty() || dim.atomic {
            return Err(err(
                "`static` or type qualifiers in array declarator are not allowed here",
            ));
        }
        if *elem.unqual_top() == CType::Void {
            return Err(err("declaration of an array of `void`"));
        }
        if has_flexible_member(&elem) {
            // gcc takes this as an extension (pedantic warning only,
            // under -Wpedantic/-pedantic-errors or a strict -std=):
            // each element types as the struct's fixed part.
            self.warn_pedantic(
                span.clone(),
                "invalid use of structure with flexible array member",
            );
        }
        // a variable length element is complete, its size known at run time
        let layout = elem.layout();
        if layout.is_none() && !elem.is_runtime_array() {
            return Err(err("array type has incomplete element type"));
        }
        if let Some(layout) = layout
            && layout.size % layout.align != 0
        {
            return Err(err(
                "alignment of array elements is greater than element size",
            ));
        }
        // `[*]` names a variable length array of unspecified size, only in
        // a prototype (6.7.6.2p4)
        if dim.star && self.vla_ctx != VlaCtx::Proto {
            return Err(err("`[*]` is allowed only in a function prototype"));
        }
        let len = if dim.star {
            ArrayLen::Var(None)
        } else {
            self.array_size(dim.size)?
        };
        match len {
            ArrayLen::Fixed(n) => {
                if let (Some(n), Some(layout)) = (n, layout)
                    && !layout
                        .size
                        .checked_mul(n)
                        .is_some_and(|s| s <= MAX_OBJECT_SIZE)
                {
                    return Err(err("size of array is too large"));
                }
                Ok(CType::Array(Box::new(elem), n))
            }
            ArrayLen::Var(bound) => Ok(CType::Vla(Box::new(elem), bound)),
        }
    }

    // A definition's variably modified parameters (6.9.1p10): each
    // declarator is resolved again in the body's scope, where the
    // parameters it names are objects, so its bounds are evaluated on entry
    // into hidden bound objects; the parameter takes the type they give.
    fn param_bounds(
        &mut self,
        params: &[checked::Param],
        proto_params: &[ProtoParam],
        declared: Vec<ast::Param>,
    ) -> Result<Vec<LocalDecl>> {
        let pending = self.vla_bounds.len();
        for ((param, proto), p) in params.iter().zip(proto_params).zip(declared) {
            let obj = param.obj();
            // `[*]` in a definition is diagnosed there, even when the
            // adjustment drops it
            let star = |d: &Derived| matches!(d, Derived::Array(dim) if dim.star);
            let star = p.ty.derived.iter().any(star);
            if proto.kr.is_some() || !(star || proto.raw_vm || self.qual_objs[&obj].is_vm()) {
                continue;
            }
            let mut parsed = p.ty;
            // the bracket qualifiers already qualify the adjusted pointer
            if let Some(Derived::Array(dim)) = parsed.derived.first_mut() {
                dim.quals = Quals::NONE;
                dim.atomic = false;
                dim.is_static = false;
            }
            let raw = self.resolve_type_in(VlaCtx::Block, parsed, &p.span)?;
            let adjusted = match raw.unqual_top() {
                CType::Array(elem, _) | CType::Vla(elem, _) => CType::Ptr(elem.clone()),
                _ => raw.without_top_quals(),
            };
            let prev = &self.qual_objs[&obj];
            let adjusted = if prev.is_atomic() {
                CType::atomic(adjusted)
            } else {
                adjusted
            };
            let ty = CType::qualified(prev.quals(), adjusted);
            self.qual_objs.insert(obj, ty);
        }
        Ok(self.vla_bounds.split_off(pending))
    }

    // Resolve a type name (6.7.8) in an expression: inside a function a
    // variable bound is evaluated where the type name is, each into a
    // hidden bound object, returned for the caller to initialize first.
    fn resolve_type_name(
        &mut self,
        parsed: ParsedType,
        span: &Span,
    ) -> Result<(CType, Vec<LocalDecl>)> {
        let ctx = if self.current_func.is_some() {
            VlaCtx::Block
        } else {
            VlaCtx::Constant
        };
        let pending = self.vla_bounds.len();
        let ty = self.resolve_type_in(ctx, parsed, span)?;
        Ok((ty, self.vla_bounds.split_off(pending)))
    }

    // Resolve a declarator's type where a non-constant bound means `ctx`.
    fn resolve_type_in(&mut self, ctx: VlaCtx, parsed: ParsedType, span: &Span) -> Result<CType> {
        let outer = std::mem::replace(&mut self.vla_ctx, ctx);
        let ty = self.resolve_type(parsed, span);
        self.vla_ctx = outer;
        ty
    }

    // The byte size of an array whose size is known only at run time, from
    // its hidden bound objects (a `size_t`). Inside an unevaluated operand
    // (e.g. `sizeof(sizeof(int[n++]))`, `sizeof((int (*)[n++])p + 1)`), an
    // unspecified bound is never evaluated and stands in as a dummy `1`.
    fn runtime_size(&self, ty: &CType, span: &Span) -> Result<ValExpr> {
        let ulong = ScalarTy::Int(IntTy::ULong);
        let lit = |n: u64| ValExpr::int_lit(i128::from(n), IntTy::ULong, span.clone());
        let (count, elem) = match ty.unqual_top() {
            CType::Vla(elem, Some(bound)) => {
                let count = ValExpr::load(Place::local(*bound), ulong, span.clone());
                (count, elem)
            }
            CType::Vla(elem, None) if self.unevaluated => (lit(1), elem),
            CType::Vla(_, None) => {
                return Err(span.clone().into_error(anyhow!(
                    "size of a variable length array of unspecified size `{ty}` is not known"
                )));
            }
            CType::Array(elem, Some(n)) if elem.is_runtime_array() => (lit(*n), elem),
            other => {
                let layout = other.layout().expect("innermost element is complete");
                return Ok(lit(layout.size));
            }
        };
        let elem = self.runtime_size(elem, span)?;
        Ok(ValExpr::int_bin(IBinOp::Mul, count, elem, span.clone()))
    }

    // The index and stride of a step through a pointer to `pointee`: an
    // element whose size is known only at run time steps by bytes, the
    // index scaled by that size.
    fn ptr_stride(
        &mut self,
        pointee: &CType,
        index: ValExpr,
        span: &Span,
    ) -> Result<(ValExpr, i64)> {
        if !pointee.is_runtime_array() {
            return Ok((index, self.resolve_ptr_step(pointee, span)?));
        }
        let size = to_long(self.runtime_size(pointee, span)?, span);
        let index = to_long(index, span);
        Ok((ValExpr::int_bin(IBinOp::Mul, index, size, span.clone()), 1))
    }

    // Record a variably modified declaration entering scope; `vla` is its
    // object when it has variable length array storage.
    fn enter_vm(&mut self, vla: Option<ObjId>) {
        self.next_vm += 1;
        self.vm_live.push((self.next_vm, vla));
    }

    fn resolve_base(&mut self, base: ParsedBase, span: &Span) -> Result<CType> {
        match base {
            ParsedBase::Type(ty) => Ok(ty),
            ParsedBase::Typedef(name, quals) => {
                if let Some(msg) = self.scopes.deprecated_typedef(&name).cloned()
                    && self
                        .deprecated_typedef_warned
                        .insert((span.src, span.start, name.clone()))
                {
                    self.warn_deprecated(span.clone(), &name, &msg);
                }
                let resolved = match self.scopes.lookup(&name) {
                    Some(ScopeEntry::Typedef(ty)) => ty.clone(),
                    _ => {
                        return Err(span
                            .clone()
                            .into_error(anyhow!("`{name}` is not a typedef name")));
                    }
                };
                Ok(qualify_typedef(quals, resolved))
            }
            ParsedBase::Record { quals, spec } => {
                let record = self.resolve_record(&spec, false, None)?;
                Ok(CType::qualified(quals, CType::Record(record)))
            }
            ParsedBase::Enum { quals, spec } => {
                let enumeration = self.resolve_enum(&spec, false)?;
                Ok(CType::qualified(quals, CType::Enum(enumeration)))
            }
            ParsedBase::Typeof { quals, spec } => {
                let ty = self.resolve_typeof(&spec)?;
                Ok(qualify_typedef(quals, ty))
            }
            ParsedBase::AtomicSpec { quals, spec } => {
                let atomic_ty = if let Some(cached) = self.atomic_specs.get(&spec.id) {
                    cached.clone()
                } else {
                    let parsed = spec.ty.borrow_mut().take().expect("AtomicSpec parsed once");
                    let inner = self.resolve_type(parsed, &spec.span)?;
                    if !inner.quals().is_empty() || inner.is_atomic() {
                        return Err(spec
                            .span
                            .clone()
                            .into_error(anyhow!("`_Atomic` applied to a qualified type")));
                    }
                    check_atomic_target(&inner, &spec.span)?;
                    let resolved = CType::atomic(inner);
                    self.atomic_specs.insert(spec.id, resolved.clone());
                    resolved
                };
                Ok(CType::qualified(quals, atomic_ty))
            }
            ParsedBase::AtomicQual { quals, base } => {
                let inner = self.resolve_base(*base, span)?;
                check_atomic_target(&inner, span)?;
                Ok(CType::qualified(quals, CType::atomic(inner)))
            }
            ParsedBase::Auto(_) => Err(span
                .clone()
                .into_error(anyhow!("`auto` type inference is not allowed here"))),
            ParsedBase::GnuAuto { .. } => Err(span
                .clone()
                .into_error(anyhow!("`__auto_type` type inference is not allowed here"))),
        }
    }

    fn resolve_typeof(&mut self, spec: &ast::TypeofSpec) -> Result<CType> {
        let ty = match &spec.operand {
            ast::TypeofOperand::Type(ty) => self.resolve_type(ty.clone(), &spec.span)?,
            ast::TypeofOperand::Expr(expr) => {
                let outer = std::mem::replace(&mut self.unevaluated, true);
                let ty = self.type_uneval_operand(expr.clone(), "typeof");
                self.unevaluated = outer;
                let ty = ty?;
                if ty.is_vm() && !outer && self.vla_ctx == VlaCtx::Block {
                    let (effect, eval_ty) = self.eval_vm_operand(expr.clone(), ty, &spec.span)?;
                    if let Some(effect) = effect {
                        let zero = ValExpr::int_lit(0, SIZE_T, spec.span.clone());
                        let init = ValExpr::comma(effect, zero, spec.span.clone());
                        self.push_vla_bound(init, spec.span.clone());
                    }
                    eval_ty
                } else {
                    ty
                }
            }
        };
        Ok(if spec.unqual { typeof_unqual(ty) } else { ty })
    }

    // A shared specifier is resolved before any of its declarators enter scope.
    fn resolve_decl_typeof(&mut self, items: &mut [InitDeclarator], ctx: VlaCtx) -> Result<()> {
        let Some(first) = items.first() else {
            return Ok(());
        };
        let base = match &first.ty.base {
            ParsedBase::AtomicQual { base, .. } => base.as_ref(),
            base => base,
        };
        if matches!(base, ParsedBase::Typeof { .. }) {
            let outer = std::mem::replace(&mut self.vla_ctx, ctx);
            let ty = self.resolve_base(first.ty.base.clone(), &first.span);
            self.vla_ctx = outer;
            let resolved = ParsedBase::Type(ty?);
            for item in items {
                item.ty.base = resolved.clone();
            }
        }
        Ok(())
    }

    // The type a struct/union specifier denotes (N3220 6.7.3.4). A body, or
    // a bare `struct S;` (`standalone`), declares the tag in the current
    // scope; any other `struct S` refers to the visible declaration, or
    // declares a new incomplete type in the current scope if none is visible.
    fn resolve_record(
        &mut self,
        spec: &RecordSpec,
        standalone: bool,
        extra_align: Option<(u64, Span)>,
    ) -> Result<RecordRef> {
        if let Some(r) = self.record_specs.get(&spec.id) {
            return Ok(r.clone());
        }
        self.check_attrs(&spec.attrs)?;
        // `vector_size` on the record definition itself is invalid in gcc
        // (it applies to a scalar base type, not a record)
        if let Some(attr) = spec.attrs.iter().find(|a| Self::is_vector_size_attr(a)) {
            return Err(attr
                .span
                .clone()
                .into_error(anyhow!("invalid vector type for attribute `vector_size`")));
        }
        if Self::has_gnu_attr(&spec.attrs, "visibility") {
            self.warn(spec.span.clone(), "`visibility` attribute ignored on types");
        }
        let spec_align = merge_opt_align(self.resolve_aligned_attrs(&spec.attrs)?, extra_align);
        // `packed` on a declaration without the body has no effect (as in
        // gcc, which ignores it silently there)
        let req = RecordLayoutReq {
            align: spec_align,
            packed: Self::has_gnu_attr(&spec.attrs, "packed"),
            transparent: Self::has_gnu_attr(&spec.attrs, "transparent_union"),
            may_alias: Self::has_gnu_attr(&spec.attrs, "may_alias"),
            pack: spec.pack,
        };
        let span = &spec.span;
        let c23 = self.mode.std >= Std::C23;
        let new = |tag: Option<String>| RecordRef::new(Record::new(spec.kind, tag, c23));
        let wrong_kind = |tag: &str| {
            span.clone()
                .into_error(anyhow!("`{tag}` defined as wrong kind of tag"))
        };
        let record = match &spec.tag {
            None => {
                let record = new(None);
                if let Some(members) = &spec.members {
                    self.define_record(&record, members.take(), &req, span)?;
                }
                record
            }
            Some(tag) if spec.members.is_some() || standalone => {
                let existing = match self.tags.lookup_current(tag) {
                    Some(TagEntry::Record(r)) if r.0.kind == spec.kind => Some(r.clone()),
                    Some(_) => return Err(wrong_kind(tag)),
                    None => None,
                };
                let record = match existing {
                    Some(r) => r,
                    None => {
                        let r = new(Some(tag.clone()));
                        self.tags.bind(tag.clone(), TagEntry::Record(r.clone()));
                        r
                    }
                };
                if let Some(members) = &spec.members {
                    if record.0.def().is_none() {
                        self.define_record(&record, members.take(), &req, span)?;
                    } else {
                        // C23 lets a tag be redefined with the same content,
                        // which denotes the same type (6.7.3.4p1, 6.2.7p1)
                        let again = new(Some(tag.clone()));
                        self.define_record(&again, members.take(), &req, span)?;
                        if self.mode.std < Std::C23 || !same_content(&record, &again) {
                            return Err(span
                                .clone()
                                .into_error(anyhow!("redefinition of `{record}`")));
                        }
                    }
                }
                record
            }
            Some(tag) => match self.tags.lookup(tag) {
                Some(TagEntry::Record(r)) if r.0.kind == spec.kind => r.clone(),
                Some(_) => return Err(wrong_kind(tag)),
                None => {
                    let r = new(Some(tag.clone()));
                    self.tags.bind(tag.clone(), TagEntry::Record(r.clone()));
                    r
                }
            },
        };
        self.record_specs.insert(spec.id, record.clone());
        Ok(record)
    }

    // The type an enumeration specifier denotes (N3220 6.7.2.2), mirroring
    // `resolve_record`: a body, or a bare `enum E;` (`standalone`), declares
    // the tag in the current scope; any other `enum E` refers to the
    // visible declaration, or declares a new incomplete type in the
    // current scope if none is visible. Tags share the record name space:
    // a record of the same name here is the wrong kind of tag.
    fn resolve_enum(&mut self, spec: &EnumSpec, standalone: bool) -> Result<EnumRef> {
        if let Some(e) = self.enum_specs.get(&spec.id) {
            return Ok(e.clone());
        }
        self.check_attrs(&spec.attrs)?;
        if Self::has_gnu_attr(&spec.attrs, "visibility") {
            self.warn(spec.span.clone(), "`visibility` attribute ignored on types");
        }
        self.reject_aligned_attrs(&spec.attrs)?;
        let packed = packed_attr(&spec.attrs) || self.enum_packed_pending;
        let span = &spec.span;
        let new = |tag: Option<String>| {
            EnumRef(Rc::new(Enum::new(
                tag,
                spec.fixed,
                self.mode.std >= Std::C23,
            )))
        };
        let wrong_kind = |tag: &str| {
            span.clone()
                .into_error(anyhow!("`{tag}` defined as wrong kind of tag"))
        };
        let en = match &spec.tag {
            None => {
                let en = new(None);
                if let Some(list) = &spec.enumerators {
                    self.define_enum(&en, list.take(), spec.fixed, span, packed)?;
                }
                en
            }
            Some(tag) if spec.enumerators.is_some() || standalone => {
                let existing = match self.tags.lookup_current(tag) {
                    Some(TagEntry::Enum(e)) => Some(e.clone()),
                    Some(_) => return Err(wrong_kind(tag)),
                    None => None,
                };
                let en = match existing {
                    Some(e) => e,
                    None => {
                        let e = new(Some(tag.clone()));
                        self.tags.bind(tag.clone(), TagEntry::Enum(e.clone()));
                        e
                    }
                };
                if let Some(list) = &spec.enumerators {
                    if en.0.def().is_none() {
                        self.check_enum_fixed(&en, spec.fixed, span)?;
                        self.define_enum(&en, list.take(), spec.fixed, span, packed)?;
                    } else {
                        // C23 lets a tag be redefined with identical content
                        self.enum_redeclare(&en, spec.fixed, list.take(), span)?;
                    }
                }
                en
            }
            Some(tag) => match self.tags.lookup(tag) {
                Some(TagEntry::Enum(e)) => {
                    self.check_enum_reference(&e, spec.fixed, span)?;
                    e.clone()
                }
                Some(_) => return Err(wrong_kind(tag)),
                None => {
                    let e = new(Some(tag.clone()));
                    self.tags.bind(tag.clone(), TagEntry::Enum(e.clone()));
                    e
                }
            },
        };
        self.enum_specs.insert(spec.id, en.clone());
        Ok(en)
    }

    // Evaluate an enumerator list and complete the enumeration with it
    // (6.7.2.2): enumerators are bound in the enclosing ordinary scope as
    // they are evaluated (so later values refer to them with their
    // in-braces types), then settled to their outside types.
    fn define_enum(
        &mut self,
        en: &EnumRef,
        list: Vec<Enumerator>,
        fixed: Option<IntTy>,
        span: &Span,
        packed: bool,
    ) -> Result<()> {
        if self.defining_enums.contains(en) {
            return Err(span
                .clone()
                .into_error(anyhow!("nested redefinition of `{en}`")));
        }
        self.defining_enums.push(en.clone());
        let result = self.complete_enum(en, list, fixed, span, packed);
        self.defining_enums.pop();
        result
    }

    fn complete_enum(
        &mut self,
        en: &EnumRef,
        list: Vec<Enumerator>,
        fixed: Option<IntTy>,
        span: &Span,
        packed: bool,
    ) -> Result<()> {
        if list.is_empty() {
            return Err(span.clone().into_error(anyhow!("empty `enum` is invalid")));
        }
        let evaluated = self.eval_enumerators(list, fixed, true)?;
        let values: Vec<i128> = evaluated.iter().map(|e| e.value).collect();
        let has_u128_high = evaluated.iter().any(|e| e.u128_high);
        let underlying = match fixed {
            Some(f) => f,
            None if packed => packed_enum_underlying(&values, has_u128_high),
            None => enum_compatible(&values, has_u128_high),
        };
        let outside = match fixed {
            Some(f) => f,
            None if packed => underlying,
            None => {
                if !has_u128_high && values.iter().all(|v| IntTy::Int.fits_signed(*v)) {
                    IntTy::Int
                } else {
                    underlying
                }
            }
        };
        for e in &evaluated {
            let deprecated = match self.scopes.lookup_current(&e.name) {
                Some(ScopeEntry::Enum { deprecated, .. }) => deprecated.clone(),
                _ => None,
            };
            self.scopes.replace(
                e.name.clone(),
                ScopeEntry::Enum { value: e.value, ty: outside, deprecated },
            );
        }
        en.0.complete(EnumDef {
            underlying,
            enumerators: evaluated
                .iter()
                .map(|e| (e.name.clone(), e.value))
                .collect(),
        });
        Ok(())
    }

    // A second definition of a tag already complete in this scope: an error
    // before C23, and from C23 on identical content may redeclare it
    // (6.7.2.2). The enumerator expressions see the first definition's
    // bindings; only the values are compared.
    fn enum_redeclare(
        &mut self,
        en: &EnumRef,
        fixed: Option<IntTy>,
        list: Vec<Enumerator>,
        span: &Span,
    ) -> Result<()> {
        if self.mode.std < Std::C23 {
            return Err(span.clone().into_error(anyhow!("redefinition of `{en}`")));
        }
        self.check_enum_fixed(en, fixed, span)?;
        let evaluated = self.eval_enumerators(list, fixed, false)?;
        let again: Vec<(String, i128)> = evaluated
            .iter()
            .map(|e| (e.name.clone(), e.value))
            .collect();
        if again == en.0.def().expect("completed enum").enumerators {
            Ok(())
        } else {
            Err(span
                .clone()
                .into_error(anyhow!("conflicting redefinition of `{en}`")))
        }
    }

    // A definition's fixed-type spelling must match how its tag was
    // declared: the same type, or the same absence of one (6.7.2.2).
    fn check_enum_fixed(&self, en: &EnumRef, fixed: Option<IntTy>, span: &Span) -> Result<()> {
        let err = |msg: String| Err(span.clone().into_error(anyhow!("{msg}")));
        if en.0.fixed_declared && fixed.is_some() && en.0.fixed != fixed {
            return err(format!(
                "`{en}` underlying type is incompatible with its previous declaration"
            ));
        }
        if en.0.fixed_declared != fixed.is_some() {
            return err(format!(
                "`{en}` declared both with and without a fixed underlying type"
            ));
        }
        Ok(())
    }

    // Spelling a fixed type at a bare mention must agree with how the tag
    // was first declared; omitting it at a mention is fine.
    fn check_enum_reference(&self, en: &EnumRef, fixed: Option<IntTy>, span: &Span) -> Result<()> {
        let Some(f) = fixed else {
            return Ok(());
        };
        if en.0.fixed_declared && en.0.fixed != Some(f) {
            return Err(span.clone().into_error(anyhow!(
                "`{en}` underlying type `{f}` is incompatible with its previous declaration"
            )));
        }
        if !en.0.fixed_declared {
            return Err(span.clone().into_error(anyhow!(
                "`{en}` declared both with and without a fixed underlying type"
            )));
        }
        Ok(())
    }

    // Evaluate an enumerator list in order (6.7.2.2p3): each explicit value
    // is an integer constant expression, each implicit value is its
    // predecessor's plus one. In `bind` mode each enumerator is bound in
    // the enclosing scope as it is evaluated, so later expressions refer
    // to it with its in-braces type; the caller settles those types.
    fn eval_enumerators(
        &mut self,
        list: Vec<Enumerator>,
        fixed: Option<IntTy>,
        bind: bool,
    ) -> Result<Vec<EvalEnum>> {
        let mut evaluated = Vec::with_capacity(list.len());
        let mut seen: FxHashSet<String> = FxHashSet::default();
        let mut prev: Option<(i128, bool)> = None;
        for en in list {
            let Enumerator { name, value, attrs, span } = en;
            self.check_attrs(&attrs)?;
            if !seen.insert(name.clone()) || (bind && self.scopes.lookup_current(&name).is_some()) {
                return Err(span.into_error(anyhow!("redeclaration of enumerator `{name}`")));
            }
            let (value, u128_high, expr_ty) = match value {
                Some(expr) => {
                    let checked = self.check_unevaluated_val(expr)?;
                    let Some(ity) = checked.scalar_ty().int() else {
                        return Err(span.into_error(anyhow!(
                            "enumerator value for `{name}` is not an integer constant expression"
                        )));
                    };
                    let Some(raw) = checked.const_val.into_ice()? else {
                        return Err(span.into_error(anyhow!(
                            "enumerator value for `{name}` is not an integer constant expression"
                        )));
                    };
                    let u128_high = ity == IntTy::UInt128 && raw < 0;
                    (raw, u128_high, Some(ity))
                }
                None => {
                    let (next, high) = match prev {
                        None => (0, false),
                        Some((p, prev_high)) => {
                            if prev_high {
                                let n = (p as u128).wrapping_add(1) as i128;
                                (n, n < 0)
                            } else if fixed.is_none() && p == IntTy::ULongLong.range().1 {
                                (p - (1i128 << 64) + 1, false)
                            } else if let Some(n) = p.checked_add(1) {
                                (n, false)
                            } else {
                                (i128::MIN, true)
                            }
                        }
                    };
                    (next, high, None)
                }
            };
            if let Some(f) = fixed {
                let fits = if u128_high {
                    f == IntTy::UInt128
                } else {
                    f.fits_signed(value)
                };
                if !fits {
                    return Err(span.into_error(anyhow!(
                        "enumerator value `{value}` is not representable in the underlying type `{f}`"
                    )));
                }
            }
            if bind {
                let ty = enum_inside_ty(fixed, value, expr_ty);
                let deprecated = Self::deprecated_attr(&attrs, &[]);
                self.scopes
                    .bind(name.clone(), ScopeEntry::Enum { value, ty, deprecated });
            }
            prev = Some((value, u128_high));
            evaluated.push(EvalEnum { name, value, u128_high });
        }
        Ok(evaluated)
    }

    // Lay out a record's members and complete it (N3220 6.7.3.2, psABI
    // §3.1.2): each member at the next offset aligned for it (a union's all
    // at 0), the record aligned for its strictest member and padded to a
    // multiple of that.
    fn define_record(
        &mut self,
        record: &RecordRef,
        decls: Vec<MemberDecl>,
        req: &RecordLayoutReq,
        span: &Span,
    ) -> Result<()> {
        if self.defining.contains(record) {
            return Err(span
                .clone()
                .into_error(anyhow!("nested redefinition of `{record}`")));
        }
        self.defining.push(record.clone());
        let result = self.lay_out_record(record, decls, req, span);
        self.defining.pop();
        result
    }

    // gcc's layout (x86-64, `PCC_BITFIELD_TYPE_MATTERS`): a member is
    // aligned for its type, raised by its own `_Alignas`/`aligned`; packed
    // (the record's `packed` attribute or its own), only by those, from a
    // byte. A packed bit-field may straddle units of its type, which an
    // ordinary one never does. A named bit-field aligns the record for its
    // type (a packed one by a byte), an unnamed one not at all; a
    // zero-width one starts the next member at a boundary of its type
    // whatever the packing. `#pragma pack(n)` then caps every alignment
    // but the record's own `aligned` and a zero-width bit-field's, even
    // `_Alignas`; under it bit-fields straddle units as packed ones do,
    // and a named one aligns the record for its type capped at n — even
    // when packed.
    fn lay_out_record(
        &mut self,
        record: &RecordRef,
        decls: Vec<MemberDecl>,
        req: &RecordLayoutReq,
        span: &Span,
    ) -> Result<()> {
        let union = record.0.kind == RecordKind::Union;
        let mut members: Vec<Member> = Vec::new();
        // each bit-field's member index and first bit: its access unit is
        // settled once the record's size is known
        let mut bit_fields: Vec<(usize, u128)> = Vec::new();
        // the size so far in bits: a structure's next member starts there
        // (rounded up to a byte boundary unless it is a bit-field); wide
        // enough that no object size overflows it
        let (mut size_bits, mut align) = (0u128, 1u64);
        // the widest effective member alignment, for the padded size
        // and for this record's own member alignment (see RecordDef)
        let mut member_pad_align = 1u64;
        let mut flexible: Option<Span> = None;
        // resolved `alignas` values by specifier-run group, so the run
        // shared by one declaration's declarators resolves only once
        let mut align_cache: FxHashMap<u32, Option<(u64, Span)>> = FxHashMap::default();
        for decl in decls {
            let (ty, name, bits, attrs, aligns, align_group, span) = match decl {
                MemberDecl::StaticAssert { expr, message, span } => {
                    self.check_static_assert(expr, message, &span)?;
                    continue;
                }
                MemberDecl::Field { ty, name, bits, attrs, aligns, align_group, span } => {
                    self.check_attrs(&attrs)?;
                    (ty, name, bits, attrs, aligns, align_group, span)
                }
            };
            let err = |msg: String| span.clone().into_error(anyhow!("{msg}"));
            // C11 anonymous members are untagged struct/union definitions
            // without a declarator (6.7.3.2p15)
            let anonymous = name.is_none()
                && ty.derived.is_empty()
                && matches!(&ty.base, ParsedBase::Record { spec, .. }
                    if spec.tag.is_none() && spec.members.is_some());
            let attr_align = merge_opt_align(
                self.resolve_aligned_attrs(&ty.attrs)?,
                self.resolve_aligned_attrs(&attrs)?,
            );
            // GNU attributes ending a function declarator (`int (*f)(void)
            // __attribute__((packed))`) are the member's too
            let packed = req.packed
                || Self::has_gnu_attr(&ty.attrs, "packed")
                || Self::has_gnu_attr(&attrs, "packed")
                || ty.derived.iter().any(|d| {
                    matches!(d, Derived::Func { attrs, .. } if Self::has_gnu_attr(attrs, "packed"))
                });
            let ty = self.resolve_type_in(VlaCtx::Constant, ty, &span)?;
            let ty = self.apply_mode_attrs(ty, &attrs)?;
            if ty.is_vm() {
                return Err(span.into_error(anyhow!(
                    "a member of a structure or union cannot have a variably modified type"
                )));
            }
            // `alignas` on a member raises its alignment (and so the
            // record's); it never lowers it below the natural alignment.
            let member_align = match align_group {
                Some(group) => match align_cache.get(&group) {
                    Some(cached) => cached.clone(),
                    None => {
                        let resolved = self.resolve_align_specs(aligns)?.1;
                        align_cache.insert(group, resolved.clone());
                        resolved
                    }
                },
                None => None,
            };
            if bits.is_some() || name.is_some() || anonymous {
                if let Some(fam) = &flexible {
                    return Err(fam
                        .clone()
                        .into_error(anyhow!("flexible array member not at end of struct")));
                }
            }
            if let Some(width) = bits {
                let shown = name.as_deref().unwrap_or("<anonymous>");
                if ty.is_atomic() {
                    return Err(err(format!("bit-field `{shown}` has atomic type")));
                }
                if let Some((_, align_span)) = &member_align {
                    return Err(align_span.clone().into_error(anyhow!(
                        "`alignas` cannot be applied to bit-field `{shown}`"
                    )));
                }
                let width = self.bit_field_width(width, &ty, name.as_deref(), &span)?;
                if let Some(n) = &name
                    && members.iter().any(|m| member_has_name(m, n))
                {
                    return Err(err(format!("duplicate member `{n}`")));
                }
                let unit = ty.layout().expect("bit-field types are complete integers");
                let (unit_bits, type_align) =
                    (u128::from(unit.size * 8), u128::from(unit.align * 8));
                let user_bits = attr_align.as_ref().map(|(a, _)| u128::from(*a) * 8);
                if width == 0 {
                    // the next member starts at a boundary of the type,
                    // packed or not; the record's alignment is unaffected
                    // (psABI §3.1.2)
                    if !union {
                        let boundary = type_align.max(user_bits.unwrap_or(0));
                        size_bits = size_bits.next_multiple_of(boundary);
                    }
                    continue;
                }
                // an `aligned` attribute starts it at the requested byte
                // boundary; and unless packed, a bit-field never spans more
                // alignment units of its type than the type has
                let user_bits = user_bits.map(|b| req.pack.map_or(b, |p| b.min(u128::from(p) * 8)));
                let mut start = if union {
                    0
                } else {
                    size_bits.next_multiple_of(user_bits.unwrap_or(1))
                };
                let span_units =
                    |at: u128| (at % type_align + u128::from(width)).div_ceil(type_align);
                let straddles = packed || req.pack.is_some();
                if !union && !straddles && span_units(start) > unit_bits / type_align {
                    start = start.next_multiple_of(type_align);
                }
                size_bits = size_bits.max(start + u128::from(width));
                if name.is_some() {
                    let type_align = match req.pack {
                        Some(p) => unit.align.min(p),
                        None if packed => 1,
                        None => unit.align,
                    };
                    align = align
                        .max(type_align)
                        .max(user_bits.map_or(1, |b| (b / 8) as u64));
                }
                if size_bits.div_ceil(8) > u128::from(MAX_OBJECT_SIZE) {
                    return Err(err(format!("`{record}` is too large")));
                }
                bit_fields.push((members.len(), start));
                let signed = ty.int().is_some_and(IntTy::is_signed);
                let bits = BitField { size: 0, shift: 0, width, signed };
                members.push(Member { name, ty, offset: 0, bits: Some(bits), align: None });
                continue;
            }
            if name.is_none() && !anonymous {
                // a nested tag declaration, or a declaration of nothing
                continue;
            }
            if !union && has_flexible_member(&ty) {
                // gcc takes this as an extension (pedantic warning
                // only; a union member draws no warning at all): the
                // member types as the struct's fixed part.
                self.warn_pedantic(
                    span.clone(),
                    "invalid use of structure with flexible array member",
                );
            }
            let shown = name.as_deref().unwrap_or("<anonymous>");
            if let CType::Func(_) = ty.unqual_top() {
                return Err(err(format!("member `{shown}` declared as a function")));
            }
            let mut layout = match ty.unqual_top() {
                CType::Func(_) => unreachable!("rejected above"),
                CType::Array(elem, None) => {
                    if union {
                        return Err(err("flexible array member in union".into()));
                    }
                    if members.iter().all(Member::is_unnamed_bit_field) {
                        return Err(err(
                            "flexible array member in a struct with no named members".into(),
                        ));
                    }
                    flexible = Some(span.clone());
                    let elem = elem.layout().expect("array_of checks the element");
                    Layout { size: 0, align: elem.align }
                }
                _ => match ty.layout() {
                    Some(layout) => layout,
                    None => {
                        return Err(err(format!("member `{shown}` has incomplete type `{ty}`")));
                    }
                },
            };
            if !supported_object(&ty) {
                return Err(err(format!("`{ty}` members are not yet supported (TBD)")));
            }
            let natural_align = layout.align;
            if let Some((req_align, align_span)) = &member_align {
                if *req_align > MAX_OBJECT_SIZE {
                    return Err(align_span
                        .clone()
                        .into_error(anyhow!("requested alignment {req_align} is too large")));
                }
                if *req_align < layout.align {
                    return Err(align_span.clone().into_error(anyhow!(
                        "requested alignment {req_align} is less than natural alignment {} of `{ty}`",
                        layout.align
                    )));
                }
            }
            // packing supersedes the type's alignment, even one the type
            // itself requests, but not the member's own request (which may
            // then even lower it)
            let user_align = merge_opt_align(member_align.clone(), attr_align.clone()).map(|a| a.0);
            if flexible.is_none() {
                // a >16-byte vector (or an aggregate/array of one) demands
                // its full size as member alignment inside an aggregate,
                // though its standalone alignment stays capped at 16
                // (gcc); the match below still lets packing lower it and
                // a user alignment raise it further
                layout.align = layout.align.max(agg_member_align(&ty));
            }
            layout.align = match user_align {
                Some(a) if packed => a,
                Some(a) => layout.align.max(a),
                None if packed => 1,
                None => layout.align,
            };
            if let Some(cap) = req.pack {
                layout.align = layout.align.min(cap);
            }
            let mut names = Vec::new();
            match &name {
                Some(n) => names.push(n.clone()),
                None => collect_member_names(&ty, &mut names),
            }
            for n in names {
                if members.iter().any(|m| member_has_name(m, &n)) {
                    return Err(err(format!("duplicate member `{n}`")));
                }
            }
            let offset = if union {
                0
            } else {
                size_bits
                    .div_ceil(8)
                    .next_multiple_of(u128::from(layout.align))
            };
            size_bits = size_bits.max((offset + u128::from(layout.size)) * 8);
            member_pad_align = member_pad_align.max(layout.align);
            // the record's own alignment sees the member's capped
            // alignment (or its user alignment), not the full aggregate
            // alignment of a >16-byte vector member
            let contrib = layout.align.min(natural_align.max(user_align.unwrap_or(0)));
            align = align.max(contrib);
            if size_bits.div_ceil(8) > u128::from(MAX_OBJECT_SIZE) {
                return Err(err(format!("`{record}` is too large")));
            }
            members.push(Member {
                name,
                ty,
                offset: offset as u64,
                bits: None,
                align: (layout.align != natural_align).then_some(layout.align),
            });
        }
        // A GNU empty struct/union (or one with only unnamed bit-fields)
        // is complete with size 0; the layout above already yields that.
        if let Some((req_align, _)) = &req.align {
            align = align.max(*req_align);
        }
        let size = size_bits.div_ceil(8) as u64;
        let padded = size
            .checked_next_multiple_of(align.max(member_pad_align))
            .filter(|&s| s <= MAX_OBJECT_SIZE)
            .ok_or_else(|| span.clone().into_error(anyhow!("`{record}` is too large")))?;
        for (index, start) in bit_fields {
            let m = &mut members[index];
            let width = m.bits.expect("a bit-field").width;
            let (offset, bits) = place_bit_field(start, width, &m.ty, padded);
            m.offset = offset;
            m.bits = Some(bits);
        }
        let layout = Layout { size: padded, align };
        let mut def = RecordDef {
            members,
            layout,
            member_align: align.max(member_pad_align),
            flexible: flexible.is_some(),
            transparent: false,
            may_alias: req.may_alias,
        };
        if req.transparent && union {
            def.transparent = def.can_be_transparent();
            if !def.transparent {
                self.warn(span.clone(), "union cannot be made transparent");
            }
        }
        record.0.complete(def);
        Ok(())
    }

    // A bit-field's width (N3220 6.7.3.2p2–p5): a nonnegative integer
    // constant expression no greater than the precision of its integer
    // type (gcc takes every integer and enumerated type), zero only for an
    // unnamed bit-field.
    fn bit_field_width(
        &mut self,
        width: Expr,
        ty: &CType,
        name: Option<&str>,
        span: &Span,
    ) -> Result<u32> {
        let err = |msg: String| span.clone().into_error(anyhow!("{msg}"));
        let shown = name.unwrap_or("<anonymous>");
        let ity = match ty.unqual_top() {
            CType::Enum(_) if ty.int().is_none() => {
                return Err(err(format!(
                    "bit-field `{shown}` has incomplete type `{ty}`"
                )));
            }
            _ => match ty.int() {
                Some(ity) => ity,
                None => return Err(err(format!("bit-field `{shown}` has invalid type `{ty}`"))),
            },
        };
        let checked = self.check_unevaluated_val(width)?;
        let (Some(wty), Some(w)) = (checked.scalar_ty().int(), checked.const_val.into_ice()?)
        else {
            return Err(err(format!(
                "bit-field `{shown}` width not an integer constant expression"
            )));
        };
        let negative = wty.is_signed() && w < 0;
        if negative {
            return Err(err(format!("negative width in bit-field `{shown}`")));
        }
        let precision = bit_precision(ity);
        if (w as u128) > u128::from(precision) {
            return Err(err(format!("width of `{shown}` exceeds its type")));
        }
        let w = w as u32;
        if w == 0 && name.is_some() {
            return Err(err(format!("zero width for bit-field `{shown}`")));
        }
        Ok(w)
    }

    fn resolve_func_params(
        &mut self,
        params: Vec<ast::Param>,
        kr: bool,
    ) -> Result<(Vec<CType>, Vec<ProtoParam>, ProtoEnums)> {
        self.in_scope(|this| {
            let mut param_tys = Vec::with_capacity(params.len());
            let mut proto_params = Vec::with_capacity(params.len());
            for mut p in params {
                this.check_attrs(&p.attrs)?;
                check_storage_class(p.storage, StorageCtx::Param, false, &p.span)?;
                check_func_specs(p.func_specs, "parameter", p.name.as_deref(), &p.span)?;
                let register = p.storage.class == Some(StorageClass::Register);
                // Bracket qualifiers on the outermost array derivation
                // (6.7.6.3p7): `int a[const]` is an `int *const` parameter.
                // Strip them from the declarator (the size still folds as
                // an array bound below); they are applied to the adjusted
                // pointer, never to the pointee. `static` additionally
                // promises at least that many elements (p8) but, the
                // adjustment discarding the bound, has no code effect.
                let mut dim_quals = Quals::NONE;
                let mut dim_atomic = false;
                if let Some(Derived::Array(dim)) = p.ty.derived.first_mut() {
                    if dim.is_static && dim.size.is_none() {
                        return Err(dim.span.clone().into_error(anyhow!(
                            "`static` may not be used without an array size"
                        )));
                    }
                    dim_quals = dim.quals;
                    dim_atomic = dim.atomic;
                    dim.quals = Quals::NONE;
                    dim.atomic = false;
                    dim.is_static = false;
                }
                this.reject_aligned_attrs(&p.ty.attrs)?;
                this.reject_aligned_attrs(&p.attrs)?;
                let deprecated = Self::deprecated_attr(&p.ty.attrs, &p.attrs);
                let raw_ty = this.resolve_type_in(VlaCtx::Proto, p.ty, &p.span)?;
                let raw_ty = this.apply_mode_attrs(raw_ty, &p.attrs)?;
                let raw_ty = this.apply_vector_attrs(raw_ty, &p.attrs)?;
                // Parameter adjustment (N3220 6.7.6.3p7–p8).
                let ty = match raw_ty.unqual_top().clone() {
                    CType::Array(elem, _) | CType::Vla(elem, _) => {
                        let ptr = CType::Ptr(elem);
                        let ptr = if dim_atomic { CType::atomic(ptr) } else { ptr };
                        CType::qualified(dim_quals, ptr)
                    }
                    CType::Func(_) => CType::Ptr(Box::new(raw_ty.clone())),
                    _ => raw_ty.clone(),
                };
                if *ty.unqual_top() == CType::Void {
                    return Err(p.span.into_error(anyhow!("parameter has `void` type")));
                }
                let incomplete_enum =
                    matches!(ty.unatomic(), CType::Enum(e) if e.0.underlying().is_none());
                let (scalar_cty, obj_ty, scalar) = if ty.is_agg_value() {
                    // A declaration may name a record that is still
                    // incomplete (6.7.6.3p12); a definition requires it
                    // complete (`check_complete_signature`), so this
                    // placeholder never lays out a parameter object.
                    let layout = ty.layout().unwrap_or(Layout { size: 0, align: 1 });
                    let obj_ty = ObjectTy::Record { ty: ty.without_top_quals(), layout };
                    (ty, obj_ty, ParamTy::Record(layout))
                } else if incomplete_enum {
                    // A prototype may likewise name a forward-declared enum
                    // (including `_Atomic enum E`); definitions and calls
                    // require it complete (`check_complete_signature`,
                    // `finish_call`), so this placeholder is never laid out.
                    let obj_ty = ObjectTy::Scalar(ScalarCType::Int(IntTy::Int));
                    (ty, obj_ty, ParamTy::Scalar(ScalarTy::Int(IntTy::Int)))
                } else {
                    let scalar_cty = match into_supported_scalar(ty.clone()) {
                        Ok(s) => s,
                        Err(ty) => {
                            return Err(p.span.into_error(anyhow!(
                                "`{ty}` parameters are not yet supported (TBD)"
                            )));
                        }
                    };
                    let obj_ty = ObjectTy::Scalar(erase_scalar(&scalar_cty));
                    let scalar = ParamTy::Scalar(scalar_ty_of(&scalar_cty));
                    (scalar_cty, obj_ty, scalar)
                };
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
                if kr {
                    // An old-style parameter arrives in its promoted type
                    // (6.9.1p2: as if by the default promotions); the hidden
                    // arrival object is unnamed — entry conversion creates
                    // the declared, named parameter in `promote_def_params`
                    // (a record arrival is itself that parameter).
                    let record = matches!(scalar, ParamTy::Record(_));
                    let promoted_quals =
                        CType::qualified(scalar_cty.quals(), promoted_param_ty(&compat_ty));
                    let arrival_ty = if record || incomplete_enum {
                        obj_ty
                    } else {
                        ObjectTy::Scalar(erase_scalar(&promoted_quals))
                    };
                    let decl = this
                        .info
                        .insert_proto_param(None, arrival_ty, p.span.clone());
                    if let Some(msg) = &deprecated {
                        this.deprecated_decls.insert(decl, msg.clone());
                    }
                    this.qual_decls.insert(decl, promoted_quals.clone());
                    let arrival = if record || incomplete_enum {
                        scalar
                    } else {
                        ParamTy::Scalar(scalar_ty_of(&promoted_quals))
                    };
                    proto_params.push(ProtoParam {
                        decl,
                        ty: arrival,
                        raw_vm: raw_ty.is_vm(),
                        kr: Some(KrParam {
                            name: p.name.clone().expect("K&R parameters are named"),
                            span: p.span.clone(),
                            declared: scalar_cty,
                            register,
                            record,
                        }),
                    });
                } else {
                    let decl = this
                        .info
                        .insert_proto_param(p.name.clone(), obj_ty, p.span.clone());
                    if let Some(msg) = &deprecated {
                        this.deprecated_decls.insert(decl, msg.clone());
                    }
                    if register {
                        this.register_decls.insert(decl);
                    }
                    this.qual_decls.insert(decl, scalar_cty);
                    if let Some(name) = p.name.clone() {
                        this.scopes.bind(name, ScopeEntry::ProtoParam(decl));
                    }
                    proto_params.push(ProtoParam {
                        decl,
                        ty: scalar,
                        raw_vm: raw_ty.is_vm(),
                        kr: None,
                    });
                }
                param_tys.push(compat_ty);
            }
            let enumerators = this
                .scopes
                .scopes
                .last()
                .unwrap()
                .iter()
                .filter_map(|(name, entry)| match entry {
                    ScopeEntry::Enum { .. } => Some((name.clone(), entry.clone())),
                    _ => None,
                })
                .collect();
            let tags = this
                .tags
                .scopes
                .last()
                .unwrap()
                .iter()
                .map(|(name, entry)| (name.clone(), entry.clone()))
                .collect();
            Ok((param_tys, proto_params, ProtoEnums { enumerators, tags }))
        })
    }

    // `_Static_assert` (N3220 6.7.12): the expression must be an integer
    // constant expression, folded as in `array_size`/`case`.
    fn check_static_assert(
        &mut self,
        expr: Expr,
        message: Option<String>,
        span: &Span,
    ) -> Result<()> {
        let checked = self.check_unevaluated_val(expr)?;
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

    // N3220 6.7.6.2: an omitted bound is incomplete, not a zero bound. A
    // bound that is not an integer constant expression makes a variable
    // length array where `vla_ctx` allows one: in a block-scope
    // declaration it is evaluated (once, here, in declaration order) into a
    // hidden `size_t` object, in prototype scope it stays unevaluated.
    fn array_size(&mut self, size: Option<Expr>) -> Result<ArrayLen> {
        let Some(size) = size else {
            return Ok(ArrayLen::Fixed(None));
        };
        let evaluated = self.vla_ctx == VlaCtx::Block && !self.unevaluated;
        let mut checked = if evaluated {
            self.check_val(size)?
        } else {
            self.check_unevaluated_val(size)?
        };
        let span = checked.span().clone();
        let err = |msg: &str| span.clone().into_error(anyhow!("{msg}"));
        let Some(ity) = checked.scalar_ty().int() else {
            return Err(err(&format!(
                "size of array has non-integer type `{}`",
                checked.to_ctype()
            )));
        };
        let ice = std::mem::replace(&mut checked.const_val, ConstVal::NotIce).into_ice()?;
        match ice {
            Some(n) if ity.is_signed() && n < 0 => Err(err("size of array is negative")),
            // canonical, so an unsigned size reads back as `u64` (a GNU
            // zero-length array has fixed length 0: size 0, but the usual
            // element alignment)
            Some(n) => {
                let Ok(n) = u64::try_from(n as u128) else {
                    return Err(err("array size is too large"));
                };
                Ok(ArrayLen::Fixed(Some(n)))
            }
            None if self.vla_ctx == VlaCtx::Constant => Err(err(
                "array size is not an integer constant expression (a variable length \
                 array needs block or prototype scope and automatic storage)",
            )),
            None if !evaluated => Ok(ArrayLen::Var(None)),
            None => {
                let init = convert_val(checked, CType::Int(SIZE_T)).val;
                let bound = self.push_vla_bound(init, span);
                Ok(ArrayLen::Var(Some(bound)))
            }
        }
    }

    fn push_vla_bound(&mut self, init: ValExpr, span: Span) -> ObjId {
        let (func, _) = self
            .current_func
            .as_ref()
            .expect("a block is in a function");
        let bound = self.info.insert_local(
            *func,
            String::new(),
            ObjectTy::Scalar(ScalarCType::Int(SIZE_T)),
            span.clone(),
        );
        self.vla_bounds.push(LocalDecl::scalar(
            bound,
            ScalarTy::Int(SIZE_T),
            Some(init),
            span,
        ));
        bound
    }

    // ----- label gathering & statements ------------------------------------

    // The innermost enclosing block that declared `name` a local label,
    // as its (block serial, name) key.
    fn local_label_key(&self, name: &str) -> Option<(u32, String)> {
        self.local_label_scopes
            .iter()
            .rev()
            .find(|(_, scope)| scope.contains(name))
            .map(|(serial, _)| (*serial, name.to_owned()))
    }

    fn label_resolution(&self, id: u32) -> Option<LabelId> {
        self.label_resolutions.get(&id).copied()
    }

    /// Gather every named label in a function body (function scope, not block
    /// scope — 6.2.1p3), assigning each its `LabelId` and diagnosing
    /// redefinitions. Run before the body walk so forward `goto`s resolve.
    fn collect_labels(&mut self, stmt: &Stmt, func: FuncId) -> Result<()> {
        match &stmt.kind {
            StmtKind::Label { kind, body } => {
                if let ast::LabelKind::Named { name, id: occ } = kind {
                    if let Some(key) = self.local_label_key(name) {
                        if !self.local_label_defined.insert(key.clone()) {
                            return Err(stmt
                                .span
                                .clone()
                                .into_error(anyhow!("redefinition of label `{name}`")));
                        }
                        let id = self.local_labels[&key];
                        self.local_label_se_paths.insert(key, self.se_stack.clone());
                        self.label_resolutions.insert(*occ, id);
                    } else {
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
                        self.label_resolutions.insert(*occ, id);
                        self.label_se_paths
                            .insert(name.clone(), self.se_stack.clone());
                    }
                }
                if let Some(body) = body {
                    self.collect_labels(body, func)?;
                }
                Ok(())
            }
            StmtKind::LocalLabels(names) => {
                let Some((serial, scope)) = self.local_label_scopes.last_mut() else {
                    unreachable!("__label__ only heads a compound block");
                };
                let serial = *serial;
                for (name, span) in names {
                    if !scope.insert(name.clone()) {
                        return Err(span
                            .clone()
                            .into_error(anyhow!("duplicate label declaration `{name}`")));
                    }
                    let id = self.info.insert_label(name.clone(), func, span.clone());
                    self.local_labels.insert((serial, name.clone()), id);
                    self.local_label_decl_spans
                        .insert((serial, name.clone()), span.clone());
                }
                Ok(())
            }
            StmtKind::Goto { label, id: occ } => {
                if let Some(key) = self.local_label_key(label) {
                    self.local_label_used.insert(key.clone());
                    let id = self.local_labels[&key];
                    self.label_resolutions.insert(*occ, id);
                    self.pending_local_gotos
                        .push((key, self.se_stack.clone(), stmt.span.clone()));
                } else {
                    self.pending_gotos.push((
                        label.clone(),
                        self.se_stack.clone(),
                        stmt.span.clone(),
                    ));
                }
                Ok(())
            }
            StmtKind::ComputedGoto(target) => self.collect_labels_expr(target, func),
            StmtKind::Compound(stmts) => {
                self.check_block_labels(stmts);
                let serial = self.next_label_scope;
                self.next_label_scope += 1;
                self.local_label_scopes.push((serial, FxHashSet::default()));
                let res = (|| {
                    for s in stmts {
                        self.collect_labels(s, func)?;
                    }
                    Ok(())
                })();
                self.local_label_scopes.pop();
                res
            }
            StmtKind::If { cond, then, els } => {
                self.collect_labels_expr(cond, func)?;
                self.collect_labels(then, func)?;
                if let Some(els) = els {
                    self.collect_labels(els, func)?;
                }
                Ok(())
            }
            StmtKind::While { cond, body } | StmtKind::DoWhile { body, cond } => {
                self.collect_labels_expr(cond, func)?;
                self.collect_labels(body, func)
            }
            StmtKind::Switch { disc, body } => {
                self.collect_labels_expr(disc, func)?;
                self.collect_labels(body, func)
            }
            StmtKind::For { init, cond, step, body } => {
                if let Some(init) = init {
                    self.collect_labels(init, func)?;
                }
                if let Some(cond) = cond {
                    self.collect_labels_expr(cond, func)?;
                }
                if let Some(step) = step {
                    self.collect_labels_expr(step, func)?;
                }
                self.collect_labels(body, func)
            }
            StmtKind::Decl(decls, _) => {
                for d in decls {
                    if let Some(init) = &d.init {
                        self.collect_labels_init(init, func)?;
                    }
                }
                Ok(())
            }
            StmtKind::Asm(asm) => {
                for op in asm.outputs.iter().chain(&asm.inputs) {
                    self.collect_labels_expr(&op.expr, func)?;
                }
                for (label, occ, lspan) in &asm.goto_labels {
                    if let Some(key) = self.local_label_key(label) {
                        self.local_label_used.insert(key.clone());
                        let id = self.local_labels[&key];
                        self.label_resolutions.insert(*occ, id);
                        self.pending_local_gotos
                            .push((key, self.se_stack.clone(), lspan.clone()));
                    } else {
                        self.pending_gotos.push((
                            label.clone(),
                            self.se_stack.clone(),
                            lspan.clone(),
                        ));
                    }
                }
                Ok(())
            }
            StmtKind::Expr(e) | StmtKind::Return(Some(e)) => self.collect_labels_expr(e, func),
            _ => Ok(()),
        }
    }

    fn check_block_labels(&mut self, stmts: &[Stmt]) {
        if self.mode.std >= Std::C23 {
            return;
        }
        for (i, stmt) in stmts.iter().enumerate() {
            if !matches!(stmt.kind, StmtKind::Label { body: None, .. }) {
                continue;
            }
            match stmts.get(i + 1).map(|s| &s.kind) {
                None => {
                    self.warn_pedantic(
                        stmt.span.clone(),
                        "ISO C does not support label at end of compound statement before C23",
                    );
                }
                Some(
                    StmtKind::Decl(..)
                    | StmtKind::TagDecl(_)
                    | StmtKind::EnumDecl(_)
                    | StmtKind::StaticAssert { .. }
                    | StmtKind::AttrDecl,
                ) => {
                    self.warn_pedantic(
                        stmt.span.clone(),
                        "ISO C does not support label before a declaration before C23",
                    );
                }
                _ => {}
            }
        }
    }

    fn collect_labels_init(&mut self, init: &Initializer, func: FuncId) -> Result<()> {
        match init {
            Initializer::Expr(e) => self.collect_labels_expr(e, func),
            Initializer::List { items, .. } => {
                for item in items {
                    for d in &item.designators {
                        if let Designator::Index(e) = d {
                            self.collect_labels_expr(e, func)?;
                        }
                    }
                    self.collect_labels_init(&item.init, func)?;
                }
                Ok(())
            }
        }
    }

    fn collect_labels_expr(&mut self, expr: &Expr, func: FuncId) -> Result<()> {
        match &expr.kind {
            ExprKind::StmtExpr { stmts } => {
                self.check_block_labels(stmts);
                let id = self.next_se;
                self.next_se += 1;
                self.se_stack.push(id);
                // a statement expression is its own block: `__label__` at
                // its head scopes to it, not to the enclosing compound, so
                // sibling expansions of one macro may reuse the names
                let serial = self.next_label_scope;
                self.next_label_scope += 1;
                self.local_label_scopes.push((serial, FxHashSet::default()));
                let res = (|| {
                    for s in stmts {
                        self.collect_labels(s, func)?;
                    }
                    Ok(())
                })();
                self.local_label_scopes.pop();
                self.se_stack.pop();
                res
            }
            ExprKind::Unary { expr, .. }
            | ExprKind::IncDec { expr, .. }
            | ExprKind::Cast { expr, .. }
            | ExprKind::AddrOf { expr }
            | ExprKind::Deref { expr }
            | ExprKind::SizeofExpr { expr }
            | ExprKind::AlignofExpr { expr }
            | ExprKind::VaArg { ap: expr, .. }
            | ExprKind::Part { expr, .. }
            | ExprKind::Member { expr, .. } => self.collect_labels_expr(expr, func),
            ExprKind::Offsetof { path, .. } => {
                for step in path {
                    if let OffsetofStep::Index(e) = step {
                        self.collect_labels_expr(e, func)?;
                    }
                }
                Ok(())
            }
            ExprKind::TypesCompatible { .. } | ExprKind::ClassifyType(_) => Ok(()),
            ExprKind::ConvertVector { expr, .. } => self.collect_labels_expr(expr, func),
            ExprKind::CompoundLit(_, _, init) => self.collect_labels_init(init, func),
            ExprKind::Binary { lhs, rhs, .. }
            | ExprKind::Assign { lhs, rhs }
            | ExprKind::CompoundAssign { lhs, rhs, .. }
            | ExprKind::Comma { lhs, rhs } => {
                self.collect_labels_expr(lhs, func)?;
                self.collect_labels_expr(rhs, func)
            }
            ExprKind::Cond { cond, then, els } => {
                self.collect_labels_expr(cond, func)?;
                if let Some(then) = then {
                    self.collect_labels_expr(then, func)?;
                }
                self.collect_labels_expr(els, func)
            }
            ExprKind::Call { callee, args } => {
                self.collect_labels_expr(callee, func)?;
                for a in args {
                    self.collect_labels_expr(a, func)?;
                }
                Ok(())
            }
            ExprKind::Generic { ctrl, assocs, .. } => {
                if let GenericCtrl::Expr(e) = ctrl {
                    self.collect_labels_expr(e, func)?;
                }
                for a in assocs {
                    self.collect_labels_expr(&a.expr, func)?;
                }
                Ok(())
            }
            ExprKind::LabelAddr { name, id: occ } => {
                if let Some(key) = self.local_label_key(name) {
                    self.local_label_used.insert(key.clone());
                    let id = self.local_labels[&key];
                    self.label_resolutions.insert(*occ, id);
                }
                Ok(())
            }
            ExprKind::Nullptr
            | ExprKind::LocationBuiltin(_)
            | ExprKind::IntLit { .. }
            | ExprKind::FloatLit { .. }
            | ExprKind::LongDoubleLit { .. }
            | ExprKind::Float128Lit { .. }
            | ExprKind::Float16Lit { .. }
            | ExprKind::Imaginary { .. }
            | ExprKind::StrLit { .. }
            | ExprKind::Ident { .. }
            | ExprKind::SizeofType { .. }
            | ExprKind::Alignof { .. } => Ok(()),
        }
    }

    // A `typedef` declaration (6.7.2p3): the declarator's type, resolved in
    // the scope the name will enter only after its own declarator, becomes
    // what the name denotes from here to the end of that scope. Redefining
    // the same name in the same scope is allowed (C11 and later) only when
    // the type is the same — merely compatible does not count, so
    // `typedef int A[]; typedef int A[3];` is an error.
    fn declare_typedef(&mut self, item: InitDeclarator) -> Result<()> {
        self.check_attrs(&item.attrs)?;
        if Self::has_gnu_attr(&item.ty.attrs, "visibility")
            || Self::has_gnu_attr(&item.attrs, "visibility")
        {
            self.warn(item.span.clone(), "`visibility` attribute ignored");
        }
        let name = item.name.clone();
        check_func_specs(item.func_specs, "typedef", Some(&name), &item.span)?;
        if item.init.is_some() {
            return Err(item
                .span
                .into_error(anyhow!("typedef `{name}` cannot have an initializer")));
        }
        let attr_align = merge_opt_align(
            self.resolve_aligned_attrs(&item.ty.attrs)?,
            self.resolve_aligned_attrs(&item.attrs)?,
        );
        let transparent = Self::has_gnu_attr(&item.ty.attrs, "transparent_union")
            || Self::has_gnu_attr(&item.attrs, "transparent_union");
        // a block-scope typedef may be variably modified (6.7.8p2)
        let ctx = if self.current_func.is_some() {
            VlaCtx::Block
        } else {
            VlaCtx::Constant
        };
        let deprecated = Self::deprecated_attr(&item.ty.attrs, &item.attrs);
        let format_attr = self.format_attr_of(&item.ty.attrs, &item.attrs, None)?;
        let ty = self.resolve_type_in(ctx, item.ty, &item.span)?;
        let ty = self.apply_mode_attrs(ty, &item.attrs)?;
        let mut ty = self.apply_vector_attrs(ty, &item.attrs)?;
        if transparent {
            let mut base = &mut ty;
            while let CType::Qual(_, inner) | CType::Aligned(_, inner) = base {
                base = inner;
            }
            let applied = match base {
                CType::Record(r) => r.make_transparent(),
                _ => false,
            };
            if !applied {
                self.warn(item.span.clone(), "`transparent_union` attribute ignored");
            }
        }
        let ty = if let Some((req_align, align_span)) = attr_align {
            if matches!(ty.unqual_top(), CType::Func(_) | CType::Void) {
                return Err(
                    align_span.into_error(anyhow!("`aligned` attribute is not valid on `{ty}`"))
                );
            }
            CType::aligned(req_align, ty)
        } else {
            ty
        };
        if ty.is_vm() {
            self.enter_vm(None);
        }
        enum Prev {
            SameTypedef,
            OtherTypedef,
            Ordinary,
            Free,
        }
        let prev = match self.scopes.lookup_current(&name) {
            Some(ScopeEntry::Typedef(prev)) if same_typedef_type(prev, &ty) => Prev::SameTypedef,
            Some(ScopeEntry::Typedef(_)) => Prev::OtherTypedef,
            Some(_) => Prev::Ordinary,
            None => Prev::Free,
        };
        match prev {
            Prev::SameTypedef => Ok(()),
            Prev::OtherTypedef => Err(item.span.into_error(anyhow!(
                "redefinition of typedef `{name}` with different type"
            ))),
            Prev::Ordinary => Err(item.span.into_error(anyhow!("redeclaration of `{name}`"))),
            Prev::Free => {
                if let Some(msg) = deprecated {
                    self.scopes.bind_deprecated_typedef(&name, msg);
                }
                if let Some(fa) = format_attr {
                    self.scopes.bind_format_typedef(&name, fa);
                }
                self.scopes.bind(name, ScopeEntry::Typedef(ty));
                Ok(())
            }
        }
    }

    // The function header a bare declarator over a function type denotes
    // (`F f;` for `typedef int F(int);`), synthesized from the already
    // resolved — and already parameter-adjusted — signature with concrete
    // bases, for `declare_func` to resolve and register as usual. `None`
    // for every other declarator, including a qualified function typedef,
    // which the object path rejects as a function-pointer type (TBD).
    fn base_func_header(&self, item: &InitDeclarator) -> Option<FuncHeader> {
        if !item.ty.derived.is_empty() {
            return None;
        }
        let ty = match &item.ty.base {
            ParsedBase::Type(ty) => ty,
            ParsedBase::Typedef(name, quals) if quals.is_empty() => {
                let ScopeEntry::Typedef(ty) = self.scopes.lookup(name)? else {
                    return None;
                };
                ty
            }
            _ => return None,
        };
        let CType::Func(sig) = ty.unqual_top() else {
            return None;
        };
        let sig = (**sig).clone();
        let param = |ty: &CType| ast::Param {
            ty: ParsedType {
                base: ParsedBase::Type(ty.clone()),
                derived: Vec::new(),
                attrs: Vec::new(),
            },
            name: None,
            storage: StorageSpecs::default(),
            attrs: Vec::new(),
            func_specs: FuncSpecs::default(),
            span: item.span.clone(),
        };
        Some(FuncHeader {
            ret: ParsedType {
                base: ParsedBase::Type(sig.ret),
                derived: Vec::new(),
                attrs: Vec::new(),
            },
            name: item.name.clone(),
            params: sig.params.iter().map(param).collect(),
            varargs: sig.varargs,
            // a typedef'd `()` type declares without a prototype, exactly
            // as the declarator that named it did
            empty_parens: !sig.prototyped && sig.params.is_empty(),
            kr_names: Vec::new(),
            kr_decls: Vec::new(),
            storage: item.storage,
            // the specifier run's attributes ride the header, the trailing
            // declarator's ride as func attrs — as in `split_func_declarator`
            attrs: item.ty.attrs.clone(),
            func_attrs: item.attrs.clone(),
            func_specs: item.func_specs,
            asm_label: item.asm_label.clone(),
            pragma_visibility: item.pragma_visibility,
        })
    }

    fn resolve_align_specs(
        &mut self,
        aligns: Vec<AlignSpec>,
    ) -> Result<(bool, Option<(u64, Span)>)> {
        let has_alignas = !aligns.is_empty();
        let mut max_align = 0u64;
        let mut max_span: Option<Span> = None;
        for spec in aligns {
            let align = match spec.kind {
                AlignSpecKind::Type(parsed) => {
                    let previous = std::mem::replace(&mut self.unevaluated, true);
                    let ty = self.resolve_type(parsed, &spec.span);
                    self.unevaluated = previous;
                    let ty = ty?;
                    if matches!(ty.unqual_top(), CType::Func(_)) {
                        return Err(spec.span.into_error(anyhow!(
                            "invalid application of `alignas` to a function type"
                        )));
                    }
                    self.require_layout(&ty, "alignas", &spec.span)?.align
                }
                AlignSpecKind::Expr(expr) => {
                    let checked = self.check_unevaluated_val(expr)?;
                    let span = checked.span().clone();
                    let Some(ity) = checked.scalar_ty().int() else {
                        return Err(span.into_error(anyhow!(
                            "alignment is not an integer constant expression"
                        )));
                    };
                    let Some(v) = checked.const_val.into_ice()? else {
                        return Err(span.into_error(anyhow!(
                            "alignment is not an integer constant expression"
                        )));
                    };
                    if ity.is_signed() && v < 0 {
                        return Err(span.into_error(anyhow!("requested alignment is negative")));
                    }
                    let Ok(a) = u64::try_from(v as u128) else {
                        return Err(span.into_error(anyhow!("requested alignment is too large")));
                    };
                    if a != 0 && !a.is_power_of_two() {
                        return Err(span
                            .into_error(anyhow!("requested alignment {a} is not a power of two")));
                    }
                    a
                }
            };
            if align > max_align {
                max_align = align;
                max_span = Some(spec.span);
            }
        }
        Ok((has_alignas, max_span.map(|s| (max_align, s))))
    }

    fn declare_locals(
        &mut self,
        func: FuncId,
        mut declarators: Vec<InitDeclarator>,
        aligns: Vec<AlignSpec>,
    ) -> Result<Vec<LocalDecl>> {
        if declarators
            .first()
            .is_some_and(|d| matches!(d.ty.base, ParsedBase::Auto(_)))
        {
            if self.mode.std < Std::C23 {
                return Err(declarators[0]
                    .span
                    .clone()
                    .into_error(anyhow!("`auto` type inference requires C23")));
            }
            if declarators.len() > 1 {
                return Err(declarators[1]
                    .span
                    .clone()
                    .into_error(anyhow!("`auto` declaration must have a single declarator")));
            }
        }
        let (has_alignas, explicit_align) = self.resolve_align_specs(aligns)?;
        let pending = self.vla_bounds.len();
        self.resolve_decl_typeof(&mut declarators, VlaCtx::Block)?;
        let mut out = self.vla_bounds.split_off(pending);
        for item in declarators {
            if item.storage.class == Some(StorageClass::Typedef) {
                if has_alignas {
                    return Err(item
                        .span
                        .into_error(anyhow!("alignment specifier is not allowed on a typedef")));
                }
                // a variably modified typedef's bounds are evaluated here
                // (6.7.8p3), as for an object
                let pending = self.vla_bounds.len();
                self.declare_typedef(item)?;
                out.extend(self.vla_bounds.drain(pending..));
                continue;
            }
            if let Some(header) = self.base_func_header(&item) {
                if has_alignas {
                    return Err(item.span.into_error(anyhow!(
                        "alignment specifier is not allowed on a function declaration"
                    )));
                }
                if item.init.is_some() {
                    return Err(item.span.clone().into_error(anyhow!(
                        "function `{}` cannot have an initializer",
                        item.name
                    )));
                }
                let span = item.span.clone();
                self.declare_func(header, false, false, &span)?;
                continue;
            }
            match split_func_declarator(item)? {
                ExtItem::Func(header, span) => {
                    if has_alignas {
                        return Err(span.into_error(anyhow!(
                            "alignment specifier is not allowed on a function declaration"
                        )));
                    }
                    self.declare_func(header, false, false, &span)?;
                }
                // block-scope `static`/`extern` objects have static storage
                // duration (6.2.4p3): no frame slot, though a block-scope
                // `static` variably modified pointer still evaluates its bounds
                ExtItem::Obj(item)
                    if matches!(
                        item.storage.class,
                        Some(StorageClass::Static | StorageClass::Extern)
                    ) =>
                {
                    let pending = self.vla_bounds.len();
                    self.declare_static(item, false, explicit_align.clone())?;
                    out.extend(self.vla_bounds.drain(pending..));
                }
                ExtItem::Obj(item) => {
                    let pending = self.vla_bounds.len();
                    let decl =
                        self.declare_local(func, item, has_alignas, explicit_align.as_ref())?;
                    // the declarator's variable bounds, before the object
                    out.extend(self.vla_bounds.drain(pending..));
                    out.push(decl);
                }
            }
        }
        Ok(out)
    }

    fn declare_local(
        &mut self,
        func: FuncId,
        item: InitDeclarator,
        has_alignas: bool,
        explicit_align: Option<&(u64, Span)>,
    ) -> Result<LocalDecl> {
        for attr in item.ty.attrs.iter().chain(&item.attrs) {
            if Self::is_gnu_attr(attr, "used") {
                self.warn(
                    attr.span.clone(),
                    "`used` attribute ignored on automatic variable",
                );
            } else if Self::is_gnu_attr(attr, "externally_visible") {
                self.warn(
                    attr.span.clone(),
                    "`externally_visible` attribute only affects public objects",
                );
            }
        }
        if Self::has_gnu_attr(&item.ty.attrs, "section")
            || Self::has_gnu_attr(&item.attrs, "section")
        {
            return Err(item.span.into_error(anyhow!(
                "section attribute cannot be specified for local variables"
            )));
        }
        if matches!(
            item.ty.base,
            ParsedBase::Auto(_) | ParsedBase::GnuAuto { .. }
        ) {
            return self.declare_auto_local(func, item, has_alignas, explicit_align);
        }
        self.check_attrs(&item.attrs)?;
        check_storage_class(item.storage, StorageCtx::Block, false, &item.span)?;
        check_func_specs(item.func_specs, "variable", Some(&item.name), &item.span)?;
        let register = item.storage.class == Some(StorageClass::Register);
        if register && has_alignas {
            return Err(item.span.into_error(anyhow!(
                "alignment specifier is not allowed on a `register` declaration"
            )));
        }
        let name = item.name;
        let deprecated = Self::deprecated_attr(&item.ty.attrs, &item.attrs);
        let format_attr = self
            .format_attr_of(&item.ty.attrs, &item.attrs, None)?
            .or_else(|| match &item.ty.base {
                ParsedBase::Typedef(td_name, _) => self.scopes.format_typedef(td_name),
                _ => None,
            });
        let cleanup_attrs: Vec<ast::Attr> = item
            .ty
            .attrs
            .iter()
            .chain(&item.attrs)
            .chain(item.ty.derived.iter().flat_map(|d| d.attrs()))
            .filter(|a| Self::is_gnu_attr(a, "cleanup"))
            .cloned()
            .collect();
        let attr_align = merge_opt_align(
            self.resolve_aligned_attrs(&item.ty.attrs)?,
            self.resolve_aligned_attrs(&item.attrs)?,
        );
        let ty = self.resolve_type_in(VlaCtx::Block, item.ty, &item.span)?;
        let ty = self.apply_mode_attrs(ty, &item.attrs)?;
        let ty = self.apply_vector_attrs(ty, &item.attrs)?;
        let is_constexpr = item.storage.constexpr;
        let cx_const = if is_constexpr {
            self.constexpr_value(&ty, item.init.as_ref(), &item.span)?
        } else {
            None
        };
        let ty = if is_constexpr {
            CType::qualified(Quals::CONST, ty)
        } else {
            ty
        };
        if ty.is_runtime_array() {
            if let Some((_, align_span)) = attr_align {
                return Err(align_span.into_error(anyhow!(
                    "an `aligned` attribute on a variable length array is not yet supported (TBD)"
                )));
            }
            let (init, span) = (item.init, item.span);
            let decl = self.declare_vla(
                func,
                name,
                ty,
                init,
                register,
                explicit_align,
                &cleanup_attrs,
                span,
            )?;
            if let Some(msg) = deprecated {
                self.deprecated_objs.insert(decl.obj(), msg);
            }
            if let Some(fa) = format_attr {
                self.format_objs.insert(decl.obj(), fa);
            }
            if let Some(cx) = cx_const {
                self.constexpr_objs.insert(decl.obj(), cx);
            }
            return Ok(decl);
        }
        if ty.is_vm() {
            self.enter_vm(None);
        }
        let mut init = item.init;
        // a string literal completes a compatible character array's unknown
        // bound with its own length, terminator included (6.7.10p14–p15, p25)
        let ty = match (ty.unqual_top(), &init) {
            (CType::Array(elem, None), Some(Initializer::Expr(e))) => match &e.kind {
                ExprKind::StrLit { value, enc } if can_init_array_from_string(&ty, *enc) => {
                    let count = (value.len() / enc.unit_bytes()) as u64 + 1;
                    CType::qualified(ty.quals(), CType::Array(elem.clone(), Some(count)))
                }
                ExprKind::StrLit { .. } => {
                    return Err(e.span.clone().into_error(anyhow!(
                        "cannot initialize array of `{elem}` from a string literal"
                    )));
                }
                _ => ty,
            },
            _ => ty,
        };
        // An unknown bound is completed by the initializer's element count
        // (6.7.10p25), so the initializer is checked before the object's
        // layout exists. The name is in scope there already (6.2.1p7):
        // when the initializer names it (`void *a[] = { &a };`) the object
        // enters scope first with its incomplete type, completed below.
        let mut early_stores = None;
        let mut early_obj = None;
        let ty = match (ty.unqual_top(), init.take()) {
            (CType::Array(elem, None), Some(Initializer::List { items, span })) => {
                if !supported_object(elem) {
                    return Err(item
                        .span
                        .into_error(anyhow!("`{ty}` locals are not yet supported (TBD)")));
                }
                if items.iter().any(|item| init_item_mentions(item, &name)) {
                    if self.scopes.lookup_current(&name).is_some() {
                        return Err(item.span.into_error(anyhow!("redeclaration of `{name}`")));
                    }
                    let align = elem.layout().map_or(1, |l| l.align);
                    let incomplete = ObjectTy::Array {
                        elem: Box::new(elem.erase_quals()),
                        len: 0,
                        layout: Layout { size: 0, align },
                    };
                    let obj =
                        self.info
                            .insert_local(func, name.clone(), incomplete, item.span.clone());
                    self.qual_objs.insert(obj, ty.clone());
                    self.scopes.bind(name.clone(), ScopeEntry::Obj(obj));
                    early_obj = Some(obj);
                }
                let mut stores = Vec::new();
                let len = self.init_braced(&ty, 0, items, &span, &mut stores)?;
                if len == 0 {
                    // `{}` completes the bound at zero (GNU extension)
                    self.warn_pedantic(
                        item.span.clone(),
                        format!("zero or negative size array `{name}`"),
                    );
                }
                early_stores = Some(stores);
                CType::qualified(ty.quals(), CType::Array(elem.clone(), Some(len)))
            }
            (_, taken) => {
                init = taken;
                ty
            }
        };
        let (qual_ty, obj_ty) = self.resolve_complete_object(ty, &name, &item.span)?;
        let nat_align = qual_ty.layout().expect("complete object has layout").align;
        let align = resolve_local_align(&qual_ty, nat_align, explicit_align, attr_align)?;
        let obj = match early_obj {
            Some(obj) => {
                self.info.complete_local(obj, obj_ty.clone());
                obj
            }
            None => {
                if self.scopes.lookup_current(&name).is_some() {
                    return Err(item.span.into_error(anyhow!("redeclaration of `{name}`")));
                }
                // The name enters scope after its declarator and before its
                // initializer (6.2.1p7), so `int x = x;` resolves to this
                // declaration.
                let obj =
                    self.info
                        .insert_local(func, name.clone(), obj_ty.clone(), item.span.clone());
                self.scopes.bind(name.clone(), ScopeEntry::Obj(obj));
                obj
            }
        };
        if register {
            self.register_objs.insert(obj);
        }
        if let Some(a) = align {
            self.local_aligns.insert(obj, a);
        }
        self.qual_objs.insert(obj, qual_ty.clone());

        let volatile = is_volatile_object(&qual_ty);
        let decl = match obj_ty {
            ObjectTy::Vector { layout, .. } => {
                let stores = match init {
                    // a value of the vector's own type (6.7.10p13)
                    Some(Initializer::Expr(e)) => {
                        Some(vec![(0, InitValue::Agg(self.check_agg(e, &qual_ty)?))])
                    }
                    Some(Initializer::List { items, span }) => {
                        let mut stores = Vec::new();
                        self.init_braced(&qual_ty, 0, items, &span, &mut stores)?;
                        Some(stores)
                    }
                    None => None,
                };
                LocalDecl::array(obj, layout, stores, item.span)
                    .with_align(align)
                    .with_volatile(volatile)
            }
            ObjectTy::Array { layout, .. } => {
                let stores = match (early_stores, init) {
                    (Some(stores), _) => Some(stores),
                    (None, Some(Initializer::List { items, span })) => {
                        let mut stores = Vec::new();
                        self.init_braced(&qual_ty, 0, items, &span, &mut stores)?;
                        Some(stores)
                    }
                    (None, Some(Initializer::Expr(e)))
                        if matches!(
                            &e.kind,
                            ExprKind::StrLit { enc, .. }
                                if can_init_array_from_string(&qual_ty, *enc)
                        ) =>
                    {
                        let mut stores = Vec::new();
                        let mut rest = Vec::new().into_iter().peekable();
                        self.init_sub(&qual_ty, 0, Initializer::Expr(e), &mut rest, &mut stores)?;
                        Some(stores)
                    }
                    (None, Some(Initializer::Expr(e))) => {
                        return Err(e.span.into_error(anyhow!(
                            "invalid initializer: an array needs a braced list"
                        )));
                    }
                    (None, None) => None,
                };
                LocalDecl::array(obj, layout, stores, item.span)
                    .with_align(align)
                    .with_volatile(volatile)
            }
            ObjectTy::Record { layout, .. } => {
                let stores = match init {
                    // a value of the structure's own type (6.7.10p13)
                    Some(Initializer::Expr(e)) => {
                        Some(vec![(0, InitValue::Agg(self.check_agg(e, &qual_ty)?))])
                    }
                    Some(Initializer::List { items, span }) => {
                        let mut stores = Vec::new();
                        self.init_braced(&qual_ty, 0, items, &span, &mut stores)?;
                        Some(stores)
                    }
                    None => None,
                };
                LocalDecl::record(obj, layout, stores, item.span)
                    .with_align(align)
                    .with_volatile(volatile)
            }
            ObjectTy::RuntimeArray(_) => unreachable!("`declare_vla` declares runtime arrays"),
            ObjectTy::Scalar(scalar) => {
                let init = match init {
                    Some(init) => {
                        let mut stores = Vec::new();
                        let mut rest = Vec::new().into_iter().peekable();
                        self.init_sub(&qual_ty, 0, init, &mut rest, &mut stores)?;
                        let Some((_, InitValue::Scalar(value))) = stores.pop() else {
                            unreachable!("a scalar takes one scalar store");
                        };
                        Some(value)
                    }
                    None => None,
                };
                LocalDecl::scalar(obj, scalar.scalar_ty(), init, item.span)
                    .with_align(align)
                    .with_volatile(volatile)
            }
        };
        let cleanup = self.resolve_cleanup_attrs(obj, &name, &qual_ty, register, &cleanup_attrs)?;
        if cleanup.is_some() {
            self.cleanup_live.push(obj);
        }
        if let Some(msg) = deprecated {
            self.deprecated_objs.insert(obj, msg);
        }
        if let Some(fa) = format_attr {
            self.format_objs.insert(obj, fa);
        }
        if let Some(cx) = cx_const {
            self.constexpr_objs.insert(obj, cx);
        }
        Ok(decl.with_cleanup(cleanup))
    }

    // A variable length array object (6.7.6.2p4): no initializer (6.7.10p4),
    // its storage allocated when the declaration is reached and released
    // when its scope is left.
    #[allow(clippy::too_many_arguments)]
    fn declare_vla(
        &mut self,
        func: FuncId,
        name: String,
        ty: CType,
        init: Option<Initializer>,
        register: bool,
        explicit_align: Option<&(u64, Span)>,
        cleanup_attrs: &[ast::Attr],
        span: Span,
    ) -> Result<LocalDecl> {
        if init.is_some() {
            let msg = format!("variable-sized object `{name}` may not be initialized");
            return Err(span.into_error(anyhow!("{msg}")));
        }
        let (qual_ty, obj_ty) = self.resolve_complete_object(ty, &name, &span)?;
        let nat_align = runtime_elem_layout(&qual_ty).align;
        let align = match explicit_align {
            Some(&(req, ref align_span)) if req < nat_align => {
                return Err(align_span.clone().into_error(anyhow!(
                    "requested alignment {req} is less than natural alignment {nat_align} of `{qual_ty}`"
                )));
            }
            Some(&(req, _)) => req,
            None => nat_align,
        };
        if self.scopes.lookup_current(&name).is_some() {
            return Err(span.into_error(anyhow!("redeclaration of `{name}`")));
        }
        let size = self.runtime_size(&qual_ty, &span)?;
        let obj = self
            .info
            .insert_local(func, name.clone(), obj_ty, span.clone());
        if register {
            self.register_objs.insert(obj);
        }
        let volatile = is_volatile_object(&qual_ty);
        self.qual_objs.insert(obj, qual_ty.clone());
        self.scopes.bind(name.clone(), ScopeEntry::Obj(obj));
        self.enter_vm(Some(obj));
        let cleanup = self.resolve_cleanup_attrs(obj, &name, &qual_ty, register, cleanup_attrs)?;
        if cleanup.is_some() {
            self.cleanup_live.push(obj);
        }
        Ok(LocalDecl::vla(obj, size, align, span)
            .with_volatile(volatile)
            .with_cleanup(cleanup))
    }

    fn declare_auto_local(
        &mut self,
        func: FuncId,
        item: InitDeclarator,
        has_alignas: bool,
        explicit_align: Option<&(u64, Span)>,
    ) -> Result<LocalDecl> {
        let (quals, gnu_atomic) = match item.ty.base {
            ParsedBase::Auto(quals) => (quals, None),
            ParsedBase::GnuAuto { quals, atomic } => (quals, Some(atomic)),
            _ => unreachable!("caller selects inferred declarations"),
        };
        let specifier = if gnu_atomic.is_some() {
            "__auto_type"
        } else {
            "auto"
        };
        self.check_attrs(&item.attrs)?;
        self.check_attrs(&item.ty.attrs)?;
        let cleanup_attrs: Vec<ast::Attr> = item
            .ty
            .attrs
            .iter()
            .chain(&item.attrs)
            .chain(item.ty.derived.iter().flat_map(|d| d.attrs()))
            .filter(|a| Self::is_gnu_attr(a, "cleanup"))
            .cloned()
            .collect();
        check_func_specs(item.func_specs, "variable", Some(&item.name), &item.span)?;
        let attr_align = merge_opt_align(
            self.resolve_aligned_attrs(&item.ty.attrs)?,
            self.resolve_aligned_attrs(&item.attrs)?,
        );
        check_storage_class(item.storage, StorageCtx::Block, false, &item.span)?;
        let register = item.storage.class == Some(StorageClass::Register);
        let is_constexpr_auto = item.storage.constexpr;
        if register && has_alignas {
            return Err(item.span.into_error(anyhow!(
                "alignment specifier is not allowed on a `register` declaration"
            )));
        }
        if !item.ty.derived.is_empty() {
            return Err(item
                .span
                .into_error(anyhow!("`auto` declarator must be a plain identifier")));
        }
        let init_expr = auto_initializer(item.init, specifier, &item.span)?;
        let deprecated = Self::deprecated_attr(&item.ty.attrs, &item.attrs);
        let name = item.name;
        if self.scopes.lookup_current(&name).is_some() {
            return Err(item.span.into_error(anyhow!("redeclaration of `{name}`")));
        }
        // Underspecified declaration: `name` is in scope during its initializer
        // only to forbid self-reference (N3220 6.7.10p2).
        if gnu_atomic.is_none() {
            self.scopes.bind(name.clone(), ScopeEntry::AutoSelf);
        }
        let init = self.check_maybe_void(init_expr)?;
        let inferred = inferred_auto_type(&init, quals, gnu_atomic, &item.span)?;
        let inferred = self.apply_mode_attrs(inferred, &item.ty.attrs)?;
        let v = match init {
            CheckedOptVal::Val(v) => v,
            CheckedOptVal::Void(_) => unreachable!("inference rejects void"),
            CheckedOptVal::Agg(a) => {
                let qual_ty = self.apply_mode_attrs(inferred, &item.attrs)?;
                let qual_ty = if is_constexpr_auto {
                    CType::qualified(Quals::CONST, qual_ty)
                } else {
                    qual_ty
                };
                check_restrict(&qual_ty, &item.span)?;
                let layout = qual_ty.layout().expect("aggregate initializer is complete");
                let align =
                    resolve_local_align(&qual_ty, layout.align, explicit_align, attr_align)?;
                let obj = self.info.insert_local(
                    func,
                    name.clone(),
                    ObjectTy::Record { ty: qual_ty.without_top_quals(), layout },
                    item.span.clone(),
                );
                if register {
                    self.register_objs.insert(obj);
                }
                if let Some(a) = align {
                    self.local_aligns.insert(obj, a);
                }
                let volatile = is_volatile_object(&qual_ty);
                self.qual_objs.insert(obj, qual_ty.clone());
                self.bind_auto(name.clone(), obj, gnu_atomic.is_some());
                if let Some(msg) = &deprecated {
                    self.deprecated_objs.insert(obj, msg.clone());
                }
                let cleanup =
                    self.resolve_cleanup_attrs(obj, &name, &qual_ty, register, &cleanup_attrs)?;
                if cleanup.is_some() {
                    self.cleanup_live.push(obj);
                }
                return Ok(LocalDecl::record(
                    obj,
                    layout,
                    Some(vec![(0, InitValue::Agg(a.expr))]),
                    item.span,
                )
                .with_align(align)
                .with_volatile(volatile)
                .with_cleanup(cleanup));
            }
        };
        let qual_ty = self.apply_mode_attrs(inferred, &item.attrs)?;
        let qual_ty = if is_constexpr_auto {
            CType::qualified(Quals::CONST, qual_ty)
        } else {
            qual_ty
        };
        check_restrict(&qual_ty, &item.span)?;
        // A `mode` attribute or bit-field `auto` inference may differ from the
        // initializer expression's value type; convert as by assignment.
        let v = if v.to_ctype().without_top_quals() != qual_ty.without_top_quals() {
            self.convert_assign_ctx(&qual_ty, v, DiscardCtx::Init)?
        } else {
            v
        };
        let scalar = match into_supported_scalar(qual_ty.clone()) {
            Ok(s) => erase_scalar(&s),
            Err(ty) => {
                return Err(item
                    .span
                    .into_error(anyhow!("`{ty}` locals are not yet supported (TBD)")));
            }
        };
        let nat_align = qual_ty.layout().expect("scalar has layout").align;
        let align = resolve_local_align(&qual_ty, nat_align, explicit_align, attr_align)?;
        let scalar_ty = scalar.scalar_ty();
        let obj = self.info.insert_local(
            func,
            name.clone(),
            ObjectTy::Scalar(scalar),
            item.span.clone(),
        );
        if register {
            self.register_objs.insert(obj);
        }
        if let Some(a) = align {
            self.local_aligns.insert(obj, a);
        }
        let volatile = is_volatile_object(&qual_ty);
        if qual_ty.is_vm() {
            self.enter_vm(None);
        }
        self.qual_objs.insert(obj, qual_ty.clone());
        self.bind_auto(name.clone(), obj, gnu_atomic.is_some());
        if let Some(msg) = deprecated {
            self.deprecated_objs.insert(obj, msg);
        }
        if is_constexpr_auto
            && let ConstVal::Known(iv) = &v.const_val
            && let CType::Int(ity) = qual_ty.unqual_top()
        {
            self.constexpr_objs.insert(obj, CxConst::Int(*iv, *ity));
        }
        let cleanup = self.resolve_cleanup_attrs(obj, &name, &qual_ty, register, &cleanup_attrs)?;
        if cleanup.is_some() {
            self.cleanup_live.push(obj);
        }
        Ok(LocalDecl::scalar(obj, scalar_ty, Some(v.val), item.span)
            .with_align(align)
            .with_volatile(volatile)
            .with_cleanup(cleanup))
    }

    fn bind_auto(&mut self, name: String, obj: ObjId, gnu: bool) {
        if gnu {
            self.scopes.bind(name, ScopeEntry::Obj(obj));
        } else {
            self.scopes.replace(name, ScopeEntry::Obj(obj));
        }
    }

    fn in_switch(&self) -> bool {
        for entry in self.cf.iter().rev() {
            match entry {
                CfEntry::Switch(_) => return true,
                CfEntry::Loop(_) => {}
                CfEntry::StmtExpr => return false,
            }
        }
        false
    }

    // ----- brace initializers (N3220 6.7.10) --------------------------------
    //
    // An initializer is flattened to `(byte offset, value)` scalar stores in
    // list order. Items are drawn from the innermost braced list's iterator:
    // brace elision (6.7.10p21) lets an expression start a sub-aggregate that
    // pulls further items from the same list, and a designation always
    // returns to the list's own level (6.7.10p18).

    /// Initialize the object of type `ty` at `offset` from a braced list.
    /// Returns the element count it initializes (one past the highest index),
    /// which completes an unknown array bound (6.7.10p25); 1 for a scalar.
    fn init_braced(
        &mut self,
        ty: &CType,
        offset: u64,
        items: Vec<InitItem>,
        span: &Span,
        out: &mut Vec<(u64, InitValue)>,
    ) -> Result<u64> {
        let mut buf = InitBuf::default();
        let count = self.init_braced_buf(ty, offset, items, span, &mut buf)?;
        out.extend(buf.stores);
        Ok(count)
    }

    fn init_braced_buf(
        &mut self,
        ty: &CType,
        offset: u64,
        items: Vec<InitItem>,
        span: &Span,
        out: &mut InitBuf,
    ) -> Result<u64> {
        let previous = self.static_init;
        if self.static_init == StaticInit::TopLevel {
            self.static_init = StaticInit::Braced;
        }
        let result = self.init_braced_buf_inner(ty, offset, items, span, out);
        self.static_init = previous;
        result
    }

    fn init_braced_buf_inner(
        &mut self,
        ty: &CType,
        offset: u64,
        items: Vec<InitItem>,
        span: &Span,
        out: &mut InitBuf,
    ) -> Result<u64> {
        // An empty list (C23 `{}`) is a GNU extension before C23.
        if items.is_empty() && self.mode.std < Std::C23 {
            self.warn_pedantic(
                span.clone(),
                "ISO C forbids empty initializer braces before C23",
            );
        }
        // a character array's string literal may be enclosed in braces
        // (6.7.10p14): `char s[] = {"ab"}`
        if let [only] = items.as_slice()
            && only.designators.is_empty()
            && let Initializer::Expr(Expr { kind: ExprKind::StrLit { value, enc }, span }) =
                &only.init
            && can_init_array_from_string(ty, *enc)
        {
            return self.init_string(ty, offset, value, *enc, span, &mut out.stores);
        }
        // A vector initializes exactly like an array of its elements
        // (except from a string literal, which gcc rejects: those fall
        // through to the scalar path's incompatible-initializer error).
        if let Some((elem, bytes)) = ty.unqual_top().vector() {
            let is_string = matches!(
                items.as_slice(),
                [only] if only.designators.is_empty()
                    && matches!(only.init, Initializer::Expr(Expr { kind: ExprKind::StrLit { .. }, .. }))
            );
            if !is_string {
                let elem_size = elem.layout().expect("vector element is complete").size;
                let array_ty = CType::Array(Box::new(elem.clone()), Some(bytes / elem_size));
                return self.init_braced_buf_inner(&array_ty, offset, items, span, out);
            }
        }
        let mut rest = items.into_iter().peekable();
        if ty.record().is_some() {
            self.init_record_list(ty, offset, &mut rest, out)?;
            return Ok(1);
        }
        let CType::Array(elem, len) = ty.unqual_top() else {
            // A scalar takes one, optionally braced, expression (6.7.10p11);
            // like gcc and clang, redundant inner braces are accepted.
            let Some(item) = rest.next() else {
                let zero = Expr {
                    kind: ExprKind::IntLit { value: 0, ty: IntTy::Int },
                    span: span.clone(),
                };
                if ty.is_complex() {
                    let zero = self.check_maybe_void(zero)?;
                    self.init_value(ty, offset, zero, false, span, &mut rest, out)?;
                    return Ok(1);
                }
                out.stores
                    .push((offset, InitValue::Scalar(self.init_scalar(ty, zero)?)));
                return Ok(1);
            };
            if let Some(d) = item.designators.into_iter().next() {
                return Err(designator_mismatch(d));
            }
            self.init_sub_buf(ty, offset, item.init, &mut rest, out)?;
            if let Some(extra) = rest.next() {
                return Err(extra
                    .init
                    .span()
                    .clone()
                    .into_error(anyhow!("excess elements in scalar initializer")));
            }
            return Ok(1);
        };
        let elem_size = layout_of(elem).size;
        let mut next = 0u64;
        let mut count = 0u64;
        while let Some(item) = rest.next() {
            let mut designators = item.designators.into_iter();
            if let Some(d) = designators.next() {
                if let Designator::Range(lo_expr, hi_expr) = d {
                    next = self.designate_range(
                        elem,
                        *len,
                        vec![offset],
                        lo_expr,
                        hi_expr,
                        designators,
                        item.init,
                        &mut rest,
                        out,
                    )?;
                } else {
                    let index = self.designator_index(d, elem_size, *len)?;
                    let sub = offset + index * elem_size;
                    self.designate(elem, vec![sub], designators, item.init, &mut rest, out)?;
                    next = index + 1;
                }
            } else {
                let in_bounds = match len {
                    Some(len) => next < *len,
                    None => fits_unknown_bound(next, elem_size),
                };
                if !in_bounds {
                    return Err(item
                        .init
                        .span()
                        .clone()
                        .into_error(anyhow!("excess elements in array initializer")));
                }
                let sub = offset + next * elem_size;
                self.init_sub_buf(elem, sub, item.init, &mut rest, out)?;
                next += 1;
            }
            count = count.max(next);
        }
        Ok(count)
    }

    /// Initialize the object of type `ty` at `offset` from one initializer of
    /// an enclosing list whose remaining items are `rest`. A braced list
    /// replaces every earlier initializer of the subobject (6.7.10p20); an
    /// expression for an aggregate it does not initialize whole begins a
    /// brace-elided initialization of it (6.7.10p21).
    fn init_sub(
        &mut self,
        ty: &CType,
        offset: u64,
        init: Initializer,
        rest: &mut InitItems,
        out: &mut Vec<(u64, InitValue)>,
    ) -> Result<()> {
        let mut buf = InitBuf::default();
        self.init_sub_buf(ty, offset, init, rest, &mut buf)?;
        out.extend(buf.stores);
        Ok(())
    }

    fn init_sub_buf(
        &mut self,
        ty: &CType,
        offset: u64,
        init: Initializer,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<()> {
        match init {
            Initializer::List { items, span } => {
                out.clear_subobject(ty, offset);
                self.init_braced_buf(ty, offset, items, &span, out)?;
            }
            Initializer::Expr(Expr { kind: ExprKind::StrLit { value, enc }, span })
                if can_init_array_from_string(ty, enc) =>
            {
                out.clear_subobject(ty, offset);
                self.init_string(ty, offset, &value, enc, &span, &mut out.stores)?;
            }
            // Brace elision: a string literal for an aggregate descends
            // through first members/elements to the first character
            // array it reaches (`{3, "huhu", 43}` for a struct whose
            // second member is a struct starting with `unsigned char
            // s[]`); elision then continues in each parent on the way
            // back up. With no such leaf the generic expression path
            // diagnoses it against the first scalar member.
            Initializer::Expr(e)
                if (ty.record().is_some() || matches!(ty.unqual_top(), CType::Array(..)))
                    && matches!(e.kind, ExprKind::StrLit { .. }) =>
            {
                let ExprKind::StrLit { value, enc } = &e.kind else {
                    unreachable!("guard checked the literal");
                };
                let (value, enc, span) = (value.clone(), *enc, e.span.clone());
                if !self.init_string_elided(ty, offset, &value, enc, &span, rest, out)? {
                    let checked = self.check_maybe_void(e)?;
                    self.init_value(ty, offset, checked, false, &span, rest, out)?;
                }
            }
            Initializer::Expr(e) if matches!(e.kind, ExprKind::CompoundLit(..)) => {
                self.init_compound_sub(ty, offset, e, rest, out)?;
            }
            Initializer::Expr(e) => {
                let span = e.span.clone();
                let cmp_derived = self.expr_cmp_derived(&e);
                // A scalar elided into a static flexible array member
                // initializes its first element, and elision continues
                // through the remaining items (the tail is last).
                if self.static_init != StaticInit::None
                    && let CType::Array(elem, None) = ty.unqual_top()
                {
                    let value = self.check_maybe_void(e)?;
                    self.init_value(elem, offset, value, cmp_derived, &span, rest, out)?;
                    self.fill_elided(elem, u64::MAX, offset, 1, rest, out)?;
                } else {
                    let value = self.check_maybe_void(e)?;
                    self.init_value(ty, offset, value, cmp_derived, &span, rest, out)?;
                }
            }
        }
        Ok(())
    }

    /// Brace-elided string initialization: descend through first
    /// members/elements to the first character array the literal can
    /// initialize, store it there, then continue elision in each
    /// parent on the way back up. Returns false (having stored
    /// nothing) when no such leaf is reachable.
    fn init_string_elided(
        &mut self,
        ty: &CType,
        offset: u64,
        value: &[u8],
        enc: StrEnc,
        span: &Span,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<bool> {
        if can_init_array_from_string(ty, enc) {
            out.clear_subobject(ty, offset);
            self.init_string(ty, offset, value, enc, span, &mut out.stores)?;
            return Ok(true);
        }
        match ty.unqual_top() {
            CType::Record(rec) => {
                let def = rec.0.def().expect("objects are complete");
                let Some(index) = def.members.iter().position(|m| !m.is_unnamed_bit_field()) else {
                    return Ok(false);
                };
                let member = &def.members[index];
                if member.bits.is_some() {
                    return Ok(false);
                }
                let mty = member.ty.add_quals(ty.quals());
                let moff = offset + member.offset;
                if self.init_string_elided(&mty, moff, value, enc, span, rest, out)? {
                    self.fill_record(ty, offset, index + 1, rest, out)?;
                    return Ok(true);
                }
                Ok(false)
            }
            CType::Array(elem, len) => {
                if self.init_string_elided(elem, offset, value, enc, span, rest, out)? {
                    let len = len.map_or(u64::MAX, |n| n);
                    self.fill_elided(elem, len, offset, 1, rest, out)?;
                    return Ok(true);
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    // A compound literal as an initializer (6.7.10p13): of scalar or
    // record type it initializes the object from its value. When the
    // literal has static storage its braced list can stand in for the
    // object's own, so a static object's image folds from the same
    // stores; an automatic literal contributes its loaded or copied
    // value, as any other lvalue does.
    fn init_compound_sub(
        &mut self,
        ty: &CType,
        offset: u64,
        e: Expr,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<()> {
        let span = e.span.clone();
        let ExprKind::CompoundLit(parsed, storage, init) = e.kind else {
            unreachable!("init_compound_sub takes a compound literal");
        };
        // An array's initializer is a braced list or a string literal
        // (6.7.10p16); only gcc's static extension reads one from a
        // compound literal, and an unknown bound cannot be taken from it.
        if matches!(ty.unqual_top(), CType::Array(_, None)) {
            return Err(span.into_error(anyhow!(
                "invalid initializer: an array of unknown size needs a braced list"
            )));
        }
        let (cty, bounds) = self.resolve_type_name(parsed, &span)?;
        if cty.is_runtime_array() {
            return Err(span.into_error(anyhow!(
                "compound literal has variable length array type `{cty}`"
            )));
        }
        let (cl_static, _, _) = self.compound_literal_storage(storage, &span)?;
        let static_storage = cl_static
            || (storage == StorageSpecs::default() && self.static_init != StaticInit::None);
        if self.static_init != StaticInit::None && static_storage && bounds.is_empty() {
            if let (CType::Array(elem, Some(len)), CType::Array(celem, clen)) =
                (ty.unatomic(), cty.unatomic())
                && unqual_array_elem(elem).compatible(&unqual_array_elem(celem))
            {
                match clen {
                    Some(clen) if clen == len => {
                        let Initializer::List { items, span: list_span } = *init else {
                            return Err(span.clone().into_error(anyhow!(
                                "compound literal requires an initializer list"
                            )));
                        };
                        out.clear_subobject(ty, offset);
                        self.init_braced_buf(ty, offset, items, &list_span, out)?;
                        return Ok(());
                    }
                    None => {
                        let Initializer::List { items, span: list_span } = *init else {
                            return Err(span.clone().into_error(anyhow!(
                                "compound literal requires an initializer list"
                            )));
                        };
                        let mut tmp = InitBuf::default();
                        let count =
                            self.init_braced_buf(&cty, offset, items, &list_span, &mut tmp)?;
                        if count == 0 {
                            self.warn_pedantic(
                                span.clone(),
                                "zero or negative size array `compound literal`",
                            );
                        }
                        if count == *len {
                            out.clear_subobject(ty, offset);
                            out.stores.extend(tmp.stores);
                            return Ok(());
                        }
                        return Err(span.into_error(anyhow!(
                            "invalid initializer: array of size {len} initialized from compound literal of size {count}"
                        )));
                    }
                    Some(_) => {}
                }
            }
            let flatten = match (ty.unatomic(), cty.unatomic()) {
                (CType::Record(_), CType::Record(_)) | (CType::Complex(_), CType::Complex(_)) => {
                    ty.unatomic().compatible(cty.unatomic())
                }
                _ if into_supported_scalar(ty.clone()).is_ok()
                    && into_supported_scalar(cty.clone()).is_ok() =>
                {
                    ty.unatomic().compatible(cty.unatomic())
                }
                _ => false,
            };
            if flatten {
                let Initializer::List { items, span: list_span } = *init else {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("compound literal requires an initializer list")));
                };
                out.clear_subobject(ty, offset);
                self.init_braced_buf(ty, offset, items, &list_span, out)?;
                return Ok(());
            }
            // Inside braces of a static initializer, gcc evaluates a constant
            // scalar or complex compound literal in its own type and converts
            // the result as by assignment (e.g. `short x = {(int){1}};`).
            if self.static_init == StaticInit::Braced
                && (into_supported_scalar(cty.clone()).is_ok() || cty.is_complex())
            {
                let value = self.eval_static_cl_value(&cty, *init, &span)?;
                return self.init_value(ty, offset, value, false, &span, rest, out);
            }
        }
        let mut place = self.compound_place(cty, storage, *init, &span)?;
        if !bounds.is_empty() {
            let mut prelude = vec![checked::Stmt::decls(bounds, span.clone())];
            prelude.append(&mut place.prelude);
            place.prelude = prelude;
        }
        let value = rvalue_conversion(place)?;
        self.init_value(ty, offset, value, false, &span, rest, out)
    }

    /// A character or wide-character array from a compatible string literal
    /// (6.7.10p14–p15): successive code units, then the null terminator if
    /// there is room for it; returns the element count, completing an unknown
    /// bound.
    fn init_string(
        &mut self,
        ty: &CType,
        offset: u64,
        bytes: &[u8],
        enc: StrEnc,
        span: &Span,
        out: &mut Vec<(u64, InitValue)>,
    ) -> Result<u64> {
        let CType::Array(elem, len) = ty.unqual_top() else {
            unreachable!("can_init_array_from_string checked the type");
        };
        let elem = elem.int().expect("a character element");
        let unit_bytes = enc.unit_bytes();
        let count = (bytes.len() / unit_bytes) as u64;
        let len = len.unwrap_or(count + 1);
        if count > len {
            return Err(span.clone().into_error(anyhow!(
                "initializer-string for array of `{elem}` is too long"
            )));
        }
        let units = (0..count as usize)
            .map(|i| match unit_bytes {
                1 => {
                    let b = bytes[i];
                    if elem.is_signed() {
                        i64::from(b as i8)
                    } else {
                        i64::from(b)
                    }
                }
                2 => i64::from(u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]])),
                4 => {
                    let u = u32::from_le_bytes([
                        bytes[4 * i],
                        bytes[4 * i + 1],
                        bytes[4 * i + 2],
                        bytes[4 * i + 3],
                    ]);
                    if elem.is_signed() {
                        i64::from(u as i32)
                    } else {
                        i64::from(u)
                    }
                }
                _ => unreachable!(),
            })
            .chain(std::iter::once(0));
        for (i, v) in units.take(len as usize).enumerate() {
            let lit = ValExpr::int_lit(i128::from(v), elem, span.clone());
            out.push((offset + (i * unit_bytes) as u64, InitValue::Scalar(lit)));
        }
        Ok(len)
    }

    /// Initialize the `ty` at `offset` from an already checked expression:
    /// a structure or union of its own type whole, a scalar converted as by
    /// assignment, and otherwise the aggregate's first scalar, brace elided.
    fn init_value(
        &mut self,
        ty: &CType,
        offset: u64,
        value: CheckedOptVal,
        cmp_derived: bool,
        span: &Span,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<()> {
        match (ty.unatomic(), value) {
            (CType::Vector(..), CheckedOptVal::Agg(a))
                if a.ty.compatible(ty.unatomic())
                    || (cmp_derived
                        && ty.vector().is_some_and(|(_, b)| {
                            a.ty.vector().is_some_and(|(_, ab)| ab == b)
                        })) =>
            {
                out.clear_subobject(ty, offset);
                out.stores.push((offset, InitValue::Agg(a.expr)));
            }
            (CType::Record(_), CheckedOptVal::Agg(a)) if a.ty.compatible(ty.unatomic()) => {
                out.clear_subobject(ty, offset);
                out.stores.push((offset, InitValue::Agg(a.expr)));
            }
            // a whole `__va_list_tag` value copies like a record's
            (CType::VaListTag, CheckedOptVal::Agg(a)) if a.ty.compatible(ty.unatomic()) => {
                out.clear_subobject(ty, offset);
                out.stores.push((offset, InitValue::Agg(a.expr)));
            }
            (CType::Record(r), value) => {
                let members = &r.0.def().expect("objects are complete").members;
                let first = members
                    .iter()
                    .position(|m| !m.is_unnamed_bit_field())
                    .expect("records have named members");
                self.init_member_value(ty, offset, first, value, cmp_derived, span, rest, out)?;
                self.fill_record(ty, offset, first + 1, rest, out)?;
            }
            (CType::Array(elem, Some(len)), value) => {
                self.init_value(elem, offset, value, cmp_derived, span, rest, out)?;
                self.fill_elided(elem, *len, offset, 1, rest, out)?;
            }
            // a complex object takes an arithmetic value, converted
            (CType::Complex(real), value) => {
                let real = scalar_ty_of(real);
                let operand = match value {
                    CheckedOptVal::Val(v) if v.is_arithmetic() => Operand::Real(v),
                    CheckedOptVal::Agg(a) if a.ty.is_complex() => Operand::Complex(a),
                    other => {
                        return Err(span
                            .clone()
                            .into_error(incompatible_assign(&opt_ctype(&other), ty)));
                    }
                };
                out.stores
                    .push((offset, InitValue::Agg(to_complex(operand, real))));
            }
            (_, CheckedOptVal::Val(v)) => {
                out.stores.push((
                    offset,
                    InitValue::Scalar(self.convert_assign_ctx(ty, v, DiscardCtx::Init)?.val),
                ));
            }
            (_, CheckedOptVal::Agg(a)) if a.ty.is_complex() && ty.is_arithmetic() => {
                let v = complex_to_real(a, ty);
                out.stores.push((
                    offset,
                    InitValue::Scalar(self.convert_assign_ctx(ty, v, DiscardCtx::Init)?.val),
                ));
            }
            (_, CheckedOptVal::Void(_)) => {
                return Err(span
                    .clone()
                    .into_error(anyhow!("void value not ignored as it ought to be")));
            }
            (_, CheckedOptVal::Agg(a)) => {
                return Err(span.clone().into_error(incompatible_assign(&a.ty, ty)));
            }
        }
        Ok(())
    }

    /// A structure or union from a braced list (6.7.10p17–p18): its members
    /// in declaration order — a union only its first — or as designated.
    fn init_record_list(
        &mut self,
        ty: &CType,
        offset: u64,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<()> {
        let record = ty.record().expect("a record type").clone();
        let members = &record.0.def().expect("objects are complete").members;
        // positional initializers skip unnamed bit-fields (6.7.10p9)
        let named = |from: usize| {
            (from..members.len())
                .find(|&i| !members[i].is_unnamed_bit_field())
                .unwrap_or(members.len())
        };
        let limit = if record.0.kind == RecordKind::Union {
            named(0) + 1
        } else {
            members.len()
        };
        let mut next = 0;
        while let Some(item) = rest.next() {
            next = named(next);
            let mut designators = item.designators.into_iter();
            if let Some(d) = designators.next() {
                let Designator::Member { name, span } = d else {
                    return Err(designator_mismatch(d));
                };
                let index = self.designate_member(
                    ty,
                    vec![offset],
                    name,
                    span,
                    designators,
                    item.init,
                    rest,
                    out,
                )?;
                next = index + 1;
                continue;
            }
            if next >= limit {
                return Err(item.init.span().clone().into_error(anyhow!(
                    "excess elements in {} initializer",
                    record.0.kind.name()
                )));
            }
            self.init_member(ty, offset, next, item.init, rest, out)?;
            next += 1;
        }
        Ok(())
    }

    /// The `index`th member of the structure or union `ty` at `offset`: its
    /// type, qualified like the record (6.5.3.4p3), and its offset. Switching a
    /// union to a different member replaces whatever initialized the union
    /// before, while continuing within the same active member preserves sibling
    /// subobjects (6.7.9p17–p19).
    fn member_slot(
        &self,
        ty: &CType,
        offset: u64,
        index: usize,
        span: &Span,
        out: &mut InitBuf,
    ) -> Result<(CType, u64, Option<BitField>)> {
        if *ty.unqual_top() == CType::VaListTag {
            return Err(span.clone().into_error(anyhow!(
                "braced initialization of a `__va_list_tag` object is not yet supported (TBD)"
            )));
        }
        let record = ty.record().expect("a record type");
        let def = record.0.def().expect("objects are complete");
        let member = &def.members[index];
        debug_assert!(
            !member.is_unnamed_bit_field(),
            "unnamed bit-fields are skipped"
        );
        // A flexible array member may be initialized only at static
        // storage duration, where the values extend the object past
        // sizeof (gcc); automatic initialization is an error there
        // too. The image/object sizing grows to fit in
        // `check_static_initializer`/`define_static_obj`.
        if matches!(member.ty.unqual_top(), CType::Array(_, None))
            && self.static_init == StaticInit::None
        {
            return Err(span.clone().into_error(anyhow!(
                "non-static initialization of a flexible array member"
            )));
        }
        if record.0.kind == RecordKind::Union {
            out.select_union_member(ty, record, offset, def.layout.size, index);
        }
        let mty = member.ty.add_quals(ty.quals());
        Ok((mty, offset + member.offset, member.bits))
    }

    fn init_member(
        &mut self,
        ty: &CType,
        offset: u64,
        index: usize,
        init: Initializer,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<()> {
        let (mty, moffset, bits) = self.member_slot(ty, offset, index, init.span(), out)?;
        match bits {
            Some(bits) => self.init_bit_field(&mty, moffset, bits, init, &mut out.stores),
            None => self.init_sub_buf(&mty, moffset, init, rest, out),
        }
    }

    /// Evaluate a static scalar or complex compound literal in its own type so
    /// a braced static initializer can convert its value as by assignment.
    fn eval_static_cl_value(
        &mut self,
        cty: &CType,
        init: Initializer,
        span: &Span,
    ) -> Result<CheckedOptVal> {
        let Initializer::List { items, span: list_span } = init else {
            return Err(span
                .clone()
                .into_error(anyhow!("compound literal requires an initializer list")));
        };
        let mut tmp = InitBuf::default();
        self.init_braced_buf(cty, 0, items, &list_span, &mut tmp)?;
        let val_ty = cty.unatomic().clone();
        match tmp.stores.pop() {
            Some((0, InitValue::Scalar(val))) => Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                val,
                val_ty,
                ConstVal::NotIce,
            ))),
            Some((0, InitValue::Agg(expr))) if cty.is_complex() => {
                Ok(CheckedOptVal::Agg(CheckedAgg { expr, ty: val_ty }))
            }
            _ => unreachable!("scalar or complex compound literal produces one store"),
        }
    }

    /// A bit-field from its initializer: one expression, optionally braced
    /// as for any scalar (6.7.10p11), converted as by assignment and stored
    /// into its bits.
    fn init_bit_field(
        &mut self,
        ty: &CType,
        offset: u64,
        bits: BitField,
        init: Initializer,
        out: &mut Vec<(u64, InitValue)>,
    ) -> Result<()> {
        let expr = match init {
            Initializer::Expr(e) => e,
            Initializer::List { items, span } => {
                let mut items = items.into_iter();
                match (items.next(), items.next()) {
                    (None, _) => {
                        if self.mode.std < Std::C23 {
                            self.warn_pedantic(
                                span.clone(),
                                "ISO C forbids empty initializer braces before C23",
                            );
                        }
                        Expr { kind: ExprKind::IntLit { value: 0, ty: IntTy::Int }, span }
                    }
                    (Some(_), Some(extra)) => {
                        return Err(extra
                            .init
                            .span()
                            .clone()
                            .into_error(anyhow!("excess elements in scalar initializer")));
                    }
                    (Some(item), None) => {
                        if let Some(d) = item.designators.into_iter().next() {
                            return Err(designator_mismatch(d));
                        }
                        return self.init_bit_field(ty, offset, bits, item.init, out);
                    }
                }
            }
        };
        if self.static_init == StaticInit::Braced && matches!(expr.kind, ExprKind::CompoundLit(..))
        {
            let span = expr.span.clone();
            let ExprKind::CompoundLit(parsed, storage, cl_init) = expr.kind else {
                unreachable!();
            };
            let (cty, bounds) = self.resolve_type_name(parsed, &span)?;
            if cty.is_runtime_array() {
                return Err(span.into_error(anyhow!(
                    "compound literal has variable length array type `{cty}`"
                )));
            }
            let (cl_static, _, _) = self.compound_literal_storage(storage, &span)?;
            let static_storage = cl_static || storage == StorageSpecs::default();
            let value = if static_storage
                && bounds.is_empty()
                && (into_supported_scalar(cty.clone()).is_ok() || cty.is_complex())
            {
                self.eval_static_cl_value(&cty, *cl_init, &span)?
            } else {
                let mut place = self.compound_place(cty, storage, *cl_init, &span)?;
                if !bounds.is_empty() {
                    let mut prelude = vec![checked::Stmt::decls(bounds, span.clone())];
                    prelude.append(&mut place.prelude);
                    place.prelude = prelude;
                }
                rvalue_conversion(place)?
            };
            let v = match value {
                CheckedOptVal::Val(v) => v,
                CheckedOptVal::Agg(a) if a.ty.is_complex() => complex_to_real(a, ty),
                other => {
                    return Err(span.into_error(incompatible_assign(&opt_ctype(&other), ty)));
                }
            };
            let value = self.convert_assign_ctx(ty, v, DiscardCtx::Init)?.val;
            out.push((offset, InitValue::Bits(value, bits)));
            return Ok(());
        }
        let value = self.init_scalar(ty, expr)?;
        out.push((offset, InitValue::Bits(value, bits)));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn init_member_value(
        &mut self,
        ty: &CType,
        offset: u64,
        index: usize,
        value: CheckedOptVal,
        cmp_derived: bool,
        span: &Span,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<()> {
        let (mty, moffset, bits) = self.member_slot(ty, offset, index, span, out)?;
        let value = match value {
            CheckedOptVal::Agg(a) if bits.is_some() && a.ty.is_complex() => {
                CheckedOptVal::Val(complex_to_real(a, &mty))
            }
            value => value,
        };
        match (bits, value) {
            (Some(bits), CheckedOptVal::Val(v)) => {
                let value = self.convert_assign_ctx(&mty, v, DiscardCtx::Init)?.val;
                out.stores.push((moffset, InitValue::Bits(value, bits)));
                Ok(())
            }
            (_, value) => self.init_value(&mty, moffset, value, cmp_derived, span, rest, out),
        }
    }

    /// Continue a brace-elided structure from member `start`, as
    /// `fill_elided` does an array; a union has no members after its first.
    fn fill_record(
        &mut self,
        ty: &CType,
        offset: u64,
        start: usize,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<()> {
        let record = ty.record().expect("a record type");
        if record.0.kind == RecordKind::Union {
            return Ok(());
        }
        let members = &record.0.def().expect("objects are complete").members;
        for index in start..members.len() {
            if members[index].is_unnamed_bit_field() {
                continue;
            }
            let Some(item) = rest.next_if(|item| item.designators.is_empty()) else {
                break;
            };
            self.init_member(ty, offset, index, item.init, rest, out)?;
        }
        Ok(())
    }

    // Single owner for declarations of objects with static storage duration
    // (N3220 6.2.4p3): file-scope objects and block-scope `static`/`extern`
    // ones. Linkage (6.2.2), the entity's composite type (6.2.7p2), and its
    // definition status (6.9.2) resolve here.
    fn note_static_align(
        &mut self,
        id: GlobalId,
        strict: &Option<(u64, Span)>,
        attr: &Option<(u64, Span)>,
    ) {
        let entry = self.static_aligns.entry(id).or_default();
        entry.natural |= strict.is_none() && attr.is_none();
        if let Some((req, _)) = strict {
            entry.strict = entry.strict.max(*req);
        }
        if let Some((req, _)) = attr {
            entry.attr = entry.attr.max(*req);
        }
        self.info.static_mut(id).explicit_align = entry.strict != 0 || entry.attr != 0;
    }

    fn aligned_layout(&self, id: GlobalId, layout: Layout, span: &Span) -> Result<Layout> {
        let Some(&StaticAlignment { strict, attr, natural }) = self.static_aligns.get(&id) else {
            return Ok(layout);
        };
        let req = strict.max(attr);
        if req > MAX_OBJECT_SIZE {
            return Err(span
                .clone()
                .into_error(anyhow!("requested alignment {req} is too large")));
        }
        if strict > 0 && strict < layout.align {
            return Err(span.clone().into_error(anyhow!(
                "requested alignment {strict} is less than natural alignment {} of the object",
                layout.align
            )));
        }
        let align = if natural || req == 0 {
            layout.align.max(req)
        } else {
            req
        };
        Ok(Layout { size: layout.size, align })
    }

    fn declare_static(
        &mut self,
        item: InitDeclarator,
        file_scope: bool,
        explicit_align: Option<(u64, Span)>,
    ) -> Result<()> {
        let InitDeclarator {
            span,
            name,
            ty: parsed,
            init,
            storage,
            attrs,
            func_specs,
            asm_label,
            pragma_visibility,
        } = item;
        let StorageSpecs { class: storage, thread_local, constexpr: is_constexpr_static } = storage;
        let deprecated = Self::deprecated_attr(&parsed.attrs, &attrs);
        let format_attr =
            self.format_attr_of(&parsed.attrs, &attrs, None)?
                .or_else(|| match &parsed.base {
                    ParsedBase::Typedef(td_name, _) => self.scopes.format_typedef(td_name),
                    _ => None,
                });
        let err = |msg: String| span.clone().into_error(anyhow!("{msg}"));
        self.check_attrs(&attrs)?;
        check_func_specs(func_specs, "variable", Some(&name), &span)?;
        // `weak` and `visibility` may ride the specifier run or trail the declarator.
        let spec_weak = Self::has_gnu_attr(&parsed.attrs, "weak");
        let emission_attrs: Vec<_> = parsed
            .attrs
            .iter()
            .filter(|a| {
                [
                    "section",
                    "alias",
                    "retain",
                    "common",
                    "nocommon",
                    "symver",
                    "weakref",
                    "tls_model",
                    "used",
                    "externally_visible",
                ]
                .iter()
                .any(|name| Self::is_gnu_attr(a, name))
            })
            .cloned()
            .collect();
        let spec_attrs_for_vis: Vec<ast::Attr> = parsed
            .attrs
            .iter()
            .filter(|a| Self::is_visibility_attr(a))
            .cloned()
            .collect();
        let attr_align = merge_opt_align(
            self.resolve_aligned_attrs(&parsed.attrs)?,
            self.resolve_aligned_attrs(&attrs)?,
        );
        // A block-scope `static` object has no linkage (6.2.2p6), so it may
        // have a variably modified type as long as it is not itself a VLA
        // (6.7.6.2p2); file-scope and `extern` objects have linkage and may
        // not have a variably modified type at all.
        let block_static = !file_scope && storage == Some(StorageClass::Static);
        let ctx = if block_static {
            VlaCtx::Block
        } else {
            VlaCtx::Constant
        };
        let inferred = matches!(
            parsed.base,
            ParsedBase::GnuAuto { .. } | ParsedBase::Auto(_)
        );
        let auto_spec = match &parsed.base {
            ParsedBase::Auto(_) => Some(("auto", None)),
            ParsedBase::GnuAuto { atomic, .. } => Some(("__auto_type", Some(*atomic))),
            _ => None,
        };
        let (ty, init) = if let Some((specifier, atomic)) = auto_spec {
            let quals = match parsed.base {
                ParsedBase::Auto(q) => q,
                ParsedBase::GnuAuto { quals, .. } => quals,
                _ => unreachable!(),
            };
            self.check_attrs(&parsed.attrs)?;
            let expr = auto_initializer(init, specifier, &span)?;
            let previous = std::mem::replace(&mut self.unevaluated, true);
            let checked = self.check_maybe_void(expr.clone());
            self.unevaluated = previous;
            let ty = inferred_auto_type(&checked?, quals, atomic, &span)?;
            let ty = self.apply_mode_attrs(ty, &parsed.attrs)?;
            (ty, Some(Initializer::Expr(expr)))
        } else {
            (self.resolve_type_in(ctx, parsed, &span)?, init)
        };
        let ty = self.apply_mode_attrs(ty, &attrs)?;
        let ty = self.apply_vector_attrs(ty, &attrs)?;
        let cx_const = if is_constexpr_static {
            self.constexpr_value(&ty, init.as_ref(), &span)?
        } else {
            None
        };
        let ty = if is_constexpr_static {
            CType::qualified(Quals::CONST, ty)
        } else {
            ty
        };
        if block_static {
            if ty.is_runtime_array() {
                return Err(err(format!(
                    "`{name}` with static storage or linkage cannot have a variably modified type"
                )));
            }
            if ty.is_vm() {
                self.enter_vm(None);
            }
        } else if ty.is_vm() {
            return Err(err(format!(
                "`{name}` with static storage or linkage cannot have a variably modified type"
            )));
        }
        // GNU C lets `extern void v;` name an object only to take its
        // address: an undefined declaration with no layout, no storage.
        let extern_void = *ty.unatomic() == CType::Void && storage == Some(StorageClass::Extern);
        if !extern_void {
            check_static_type(&ty, &name, &span)?;
        }
        if !file_scope && !block_static && init.is_some() {
            return Err(err(format!("`{name}` has both `extern` and initializer")));
        }
        let init = match init {
            Some(init) if inferred => {
                let (_, image) = self.static_initializer(ty.clone(), init, &name)?;
                Some(StaticObjectInit::Inferred(image))
            }
            init => init.map(StaticObjectInit::Parsed),
        };
        let weak = spec_weak || Self::has_gnu_attr(&attrs, "weak");
        let retain =
            Self::has_gnu_attr(&emission_attrs, "retain") || Self::has_gnu_attr(&attrs, "retain");
        let used =
            Self::has_gnu_attr(&emission_attrs, "used") || Self::has_gnu_attr(&attrs, "used");
        let externally_visible = Self::has_gnu_attr(&emission_attrs, "externally_visible")
            || Self::has_gnu_attr(&attrs, "externally_visible");
        let (weakref_attr, weak_target) = Self::weakref_attr(&emission_attrs, &attrs)?;
        let mut tls_model = None;
        for attr in emission_attrs
            .iter()
            .chain(&attrs)
            .filter(|a| Self::is_gnu_attr(a, "tls_model"))
        {
            if !thread_local {
                self.warn(
                    attr.span.clone(),
                    "`tls_model` attribute ignored on object without thread storage duration",
                );
                continue;
            }
            let ast::AttrArgs::StringLit(model) = &attr.args else {
                return Err(attr
                    .span
                    .clone()
                    .into_error(anyhow!("`tls_model` argument not a string")));
            };
            use crate::types::TlsModel;
            tls_model = Some(match model.as_str() {
                "local-exec" => TlsModel::LocalExec,
                "initial-exec" => TlsModel::InitialExec,
                "local-dynamic" | "global-dynamic" => TlsModel::Dynamic,
                _ => return Err(attr.span.clone().into_error(anyhow!(
                    "`tls_model` argument must be one of local-exec, initial-exec, local-dynamic, or global-dynamic"
                ))),
            });
        }
        if weakref_attr && (!file_scope || storage != Some(StorageClass::Static)) {
            return Err(err(format!(
                "weakref symbol `{name}` must have static linkage"
            )));
        }

        // A block-scope `static` object has no linkage: always a new
        // entity (6.2.2p6). An asm label is its symbol; without one the
        // symbol is invented (`x.0`, ...) and deferred until every user
        // symbol is known, so it cannot collide with an asm label.
        if !file_scope && storage == Some(StorageClass::Static) {
            if externally_visible {
                self.warn(
                    span.clone(),
                    "`externally_visible` attribute only affects public objects",
                );
            }
            if weak {
                return Err(err(format!("weak declaration of `{name}` must be public")));
            }
            if !spec_attrs_for_vis.is_empty() || Self::has_gnu_attr(&attrs, "visibility") {
                self.warn(span.clone(), "`visibility` attribute ignored");
            }
            if self.scopes.lookup_current(&name).is_some() {
                return Err(err(format!("redeclaration of `{name}`")));
            }
            let invented = asm_label.is_none();
            let symbol = match &asm_label {
                Some(label)
                    if self.block_asm_symbols.contains_key(label)
                        || self.linked_objs.contains_key(label) =>
                {
                    return Err(err(format!(
                        "symbol `{label}` conflicts with an earlier declaration"
                    )));
                }
                Some(label) => label.clone(),
                None => format!("{name}.{}", self.info.statics().next_id().index()),
            };
            let readonly = is_readonly(&ty);
            let id = self.info.insert_static(
                Some(name.clone()),
                symbol,
                Linkage::Internal,
                readonly,
                thread_local,
                false,
                span.clone(),
            );
            if invented {
                self.deferred_symbols.push((id, name.clone()));
            } else if let Some(label) = &asm_label {
                self.block_asm_symbols.insert(label.clone(), name.clone());
            }
            // in scope from its declarator on, initializer included (6.2.1p7)
            self.scopes.bind_static(name.clone(), id, ty.clone());
            if let Some(msg) = &deprecated {
                self.deprecated_statics.insert(id, msg.clone());
            }
            if let Some(cx) = cx_const {
                self.constexpr_statics.insert(id, cx);
            }
            if let Some(fa) = format_attr {
                self.format_statics.insert(id, fa);
            }
            self.info.static_mut(id).emission.section =
                self.string_attr(&emission_attrs, &attrs, "section", None)?;
            self.info.static_mut(id).emission.retain = retain;
            self.info.static_mut(id).emission.used = used;
            self.info.static_mut(id).emission.tls_model = tls_model;
            Self::record_symvers(
                &mut self.info.static_mut(id).emission,
                &emission_attrs,
                &attrs,
            )?;
            self.note_static_align(id, &explicit_align, &attr_align);
            if self.info.statics()[id].linkage() == Linkage::Internal {
                if !spec_attrs_for_vis.is_empty() || Self::has_gnu_attr(&attrs, "visibility") {
                    self.warn(span.clone(), "`visibility` attribute ignored");
                }
            } else {
                let attr_vis = self.resolve_visibility_attrs(&spec_attrs_for_vis, &attrs, &name)?;
                let decl_vis = attr_vis.or(pragma_visibility);
                let is_def = storage != Some(StorageClass::Extern) || init.is_some();
                let obj = self.info.static_mut(id);
                if let Some(vis) = decl_vis {
                    if obj.visibility_explicit() {
                        if obj.visibility() != vis {
                            self.warn(
                                span.clone(),
                                format!(
                                    "redeclaration of `{name}` with different visibility \
                                 (old visibility preserved)"
                                ),
                            );
                        }
                    } else {
                        obj.set_visibility(vis, true);
                    }
                } else if is_def && !obj.visibility_explicit() {
                    obj.set_visibility(self.default_visibility, false);
                }
            }
            let ty = self.define_static_obj(id, ty, init, &name, &span)?;
            self.scopes.bind_static(name, id, ty);
            return Ok(());
        }

        // Linked object declarations are tracked by their symbol.
        let entity_key = asm_label.clone().unwrap_or_else(|| name.clone());
        if self.extern_funcs.contains_key(&name) {
            return Err(err(format!("conflicting declaration of `{name}`")));
        }
        let entity = self.linked_objs.get(&entity_key).copied();
        // a block-scope static's asm label already claimed this symbol
        if entity.is_none() && self.block_asm_symbols.contains_key(&entity_key) {
            return Err(err(format!(
                "symbol `{entity_key}` conflicts with an earlier declaration"
            )));
        }
        // a visible declaration of the entity gives an `extern` its linkage
        // (6.2.2p4); one hidden by a no-linkage declaration does not
        let visible = match self.scopes.lookup(&name) {
            Some(ScopeEntry::Static { id, ty }) if Some(*id) == entity => Some(ty.clone()),
            _ => None,
        };
        match self.scopes.lookup_current(&name) {
            None => {}
            Some(ScopeEntry::Static { id, .. }) if Some(*id) == entity => {}
            Some(_) => return Err(err(format!("redeclaration of `{name}`"))),
        }
        let linkage = match (storage, is_constexpr_static, entity) {
            (Some(StorageClass::Static), _, _) | (_, true, _) => Linkage::Internal,
            (Some(StorageClass::Extern), false, Some(id)) if visible.is_some() => {
                self.info.statics()[id].linkage()
            }
            _ => Linkage::External,
        };
        if weak && linkage == Linkage::Internal {
            return Err(err(format!("weak declaration of `{name}` must be public")));
        }
        if externally_visible && linkage == Linkage::Internal {
            self.warn(
                span.clone(),
                "`externally_visible` attribute only affects public objects",
            );
        }
        let id = match entity {
            Some(id) => {
                // 6.2.2p7: one identifier with both linkages is undefined
                if self.info.statics()[id].linkage() != linkage {
                    return Err(err(match linkage {
                        Linkage::Internal => {
                            format!("static declaration of `{name}` follows non-static declaration")
                        }
                        Linkage::External => {
                            format!("non-static declaration of `{name}` follows static declaration")
                        }
                    }));
                }
                // 6.7.1p3: if `_Thread_local` appears in any declaration of an
                // object, it shall be present in every declaration of it
                if self.info.statics()[id].thread_local() != thread_local {
                    return Err(err(if thread_local {
                        format!(
                            "thread-local declaration of `{name}` follows non-thread-local \
                             declaration"
                        )
                    } else {
                        format!(
                            "non-thread-local declaration of `{name}` follows thread-local \
                             declaration"
                        )
                    }));
                }
                let Some(comp) = self.qual_statics[&id].composite(&ty) else {
                    return Err(err(format!("conflicting types for `{name}`")));
                };
                self.qual_statics.insert(id, comp);
                if weak {
                    self.info.mark_static_weak(id);
                }
                id
            }
            None => {
                let readonly = is_readonly(&ty);
                let id = self.info.insert_static(
                    Some(name.clone()),
                    entity_key.clone(),
                    linkage,
                    readonly,
                    thread_local,
                    weak,
                    span.clone(),
                );
                self.linked_objs.insert(entity_key.clone(), id);
                self.qual_statics.insert(id, ty.clone());
                id
            }
        };
        self.note_static_align(id, &explicit_align, &attr_align);
        if let Some(msg) = &deprecated {
            self.deprecated_statics.insert(id, msg.clone());
        }
        if let Some(fa) = format_attr {
            self.format_statics.insert(id, fa);
        }
        if let Some(cx) = cx_const {
            self.constexpr_statics.insert(id, cx);
        }
        let section = self.info.statics()[id].emission.section.clone();
        self.info.static_mut(id).emission.section =
            self.string_attr(&emission_attrs, &attrs, "section", section)?;
        let previous_alias = self.info.statics()[id].emission.alias.clone();
        let target = previous_alias.clone().or(weak_target);
        let alias = if file_scope && init.is_none() {
            self.string_attr(&emission_attrs, &attrs, "alias", target)?
        } else {
            target
        };
        let mut common = self.info.statics()[id].emission.common;
        for attr in emission_attrs.iter().chain(&attrs) {
            let requested = if Self::is_gnu_attr(attr, "common") {
                true
            } else if Self::is_gnu_attr(attr, "nocommon") {
                false
            } else {
                continue;
            };
            if common.is_some_and(|prior| prior != requested) {
                self.warn(
                    attr.span.clone(),
                    format!("ignoring conflicting `{}` attribute", attr.name),
                );
            } else {
                common = Some(requested);
            }
        }
        let obj = self.info.static_mut(id);
        if alias.is_some()
            && (init.is_some()
                || obj.init().is_some()
                || (previous_alias.is_none()
                    && storage != Some(StorageClass::Extern)
                    && linkage != Linkage::Internal))
        {
            return Err(err(format!(
                "`{name}` defined both normally and as an alias"
            )));
        }
        obj.emission.alias = alias;
        obj.emission.weakref |= weakref_attr;
        obj.emission.retain |= retain;
        obj.emission.used |= used;
        obj.emission.common = common;
        obj.emission.tls_model = tls_model.or(obj.emission.tls_model);
        Self::record_symvers(&mut obj.emission, &emission_attrs, &attrs)?;
        if self.info.statics()[id].linkage() == Linkage::Internal {
            if !spec_attrs_for_vis.is_empty() || Self::has_gnu_attr(&attrs, "visibility") {
                self.warn(span.clone(), "`visibility` attribute ignored");
            }
        } else {
            let attr_vis = self.resolve_visibility_attrs(&spec_attrs_for_vis, &attrs, &name)?;
            let decl_vis = attr_vis.or(pragma_visibility);
            let is_def = storage != Some(StorageClass::Extern)
                || init.is_some()
                || self.info.statics()[id].emission.alias.is_some();
            let obj = self.info.static_mut(id);
            if let Some(vis) = decl_vis {
                if obj.visibility_explicit() {
                    if obj.visibility() != vis {
                        self.warn(
                            span.clone(),
                            format!(
                                "redeclaration of `{name}` with different visibility \
                                 (old visibility preserved)"
                            ),
                        );
                    }
                } else {
                    obj.set_visibility(vis, true);
                }
            } else if is_def && !obj.visibility_explicit() {
                obj.set_visibility(self.default_visibility, false);
            }
        }
        // the type in this scope composes only with a visible prior
        // declaration of the entity (6.2.7p4)
        let visible_ty = match visible {
            Some(prev) => prev
                .composite(&ty)
                .expect("visible declaration is compatible with entity composite"),
            None => ty,
        };
        let defined = self.info.statics()[id].init().is_some();
        match init {
            Some(init) => {
                if defined {
                    return Err(err(format!("redefinition of `{name}`")));
                }
                self.scopes
                    .bind_static(name.clone(), id, visible_ty.clone());
                let entity_ty = self.qual_statics[&id].clone();
                let full = self.define_static_obj(id, entity_ty, Some(init), &name, &span)?;
                self.qual_statics.insert(id, full.clone());
                let visible_ty = visible_ty.composite(&full).unwrap_or(full);
                self.scopes.bind_static(name, id, visible_ty);
            }
            None => {
                if !defined {
                    let array = matches!(self.qual_statics[&id].unqual_top(), CType::Array(..));
                    let layout = match self.qual_statics[&id].layout() {
                        Some(layout) => Some(self.aligned_layout(id, layout, &span)?),
                        None => None,
                    };
                    self.info.set_static_layout(id, layout, array);
                } else if let Some(layout) = self.info.statics()[id].layout() {
                    // a later declaration may raise the alignment
                    let layout = self.aligned_layout(id, layout, &span)?;
                    let array = matches!(self.qual_statics[&id].unqual_top(), CType::Array(..));
                    self.info.set_static_layout(id, Some(layout), array);
                }
                // a file-scope declaration without `extern` or an
                // initializer is a tentative definition (6.9.2p2); with
                // internal linkage its type must be complete (p3)
                if file_scope && storage != Some(StorageClass::Extern) {
                    if linkage == Linkage::Internal && visible_ty.layout().is_none() {
                        return Err(incomplete_static_error(&visible_ty, &name, &span));
                    }
                    if !defined && !self.tentative.contains(&id) {
                        self.tentative.push(id);
                    }
                }
                self.scopes.bind_static(name, id, visible_ty);
            }
        }
        Ok(())
    }

    /// Initialize the member `.name` of the structure or union `ty` at
    /// each offset and the subobject the remaining `designators` pick out of
    /// it; returns the member's index. A member of an anonymous member is
    /// designated through it (6.7.3.2p15), continuing inside it after.
    #[allow(clippy::too_many_arguments)]
    fn designate_member(
        &mut self,
        ty: &CType,
        mut offsets: Vec<u64>,
        name: String,
        span: Span,
        designators: std::vec::IntoIter<Designator>,
        init: Initializer,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<usize> {
        let record = ty.record().expect("a record type");
        let def = record.0.def().expect("objects are complete");
        let Some(index) = def.members.iter().position(|m| member_has_name(m, &name)) else {
            return Err(span.into_error(anyhow!("`{ty}` has no member named `{name}`")));
        };
        let anonymous = def.members[index].name.is_none();
        let (mty, first, bits) = self.member_slot(ty, offsets[0], index, &span, out)?;
        offsets[0] = first;
        for offset in &mut offsets[1..] {
            *offset = self.member_slot(ty, *offset, index, &span, out)?.1;
        }
        if let Some(bits) = bits {
            let mut designators = designators;
            if let Some(d) = designators.next() {
                return Err(designator_mismatch(d));
            }
            self.init_designated(&mty, offsets, Some(bits), init, rest, out)?;
            return Ok(index);
        }
        let designators = if anonymous {
            std::iter::once(Designator::Member { name, span })
                .chain(designators)
                .collect::<Vec<_>>()
                .into_iter()
        } else {
            designators
        };
        self.designate(&mty, offsets, designators, init, rest, out)?;
        Ok(index)
    }

    /// Continue a brace-elided array of `len` `elem`s at `offset` from element
    /// `start`, taking undesignated items from `rest` until the array is full
    /// or a designation hands control back to the braced list (6.7.10p18).
    #[allow(clippy::too_many_arguments)]
    fn fill_elided(
        &mut self,
        elem: &CType,
        len: u64,
        offset: u64,
        start: u64,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<()> {
        let elem_size = layout_of(elem).size;
        for index in start..len {
            let Some(item) = rest.next_if(|item| item.designators.is_empty()) else {
                break;
            };
            self.init_sub_buf(elem, offset + index * elem_size, item.init, rest, out)?;
        }
        Ok(())
    }

    /// Initialize the subobject a designation's remaining `designators` pick
    /// out of each object, then continue brace-elided after the last
    /// designated element (6.7.10p18), as gcc and clang do for `[0][1] = a, b`.
    fn designate(
        &mut self,
        ty: &CType,
        mut offsets: Vec<u64>,
        mut designators: std::vec::IntoIter<Designator>,
        init: Initializer,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<()> {
        let Some(d) = designators.next() else {
            return self.init_designated(ty, offsets, None, init, rest, out);
        };
        let offset = *offsets.last().unwrap();
        if ty.record().is_some() {
            let Designator::Member { name, span } = d else {
                return Err(designator_mismatch(d));
            };
            let index =
                self.designate_member(ty, offsets, name, span, designators, init, rest, out)?;
            return self.fill_record(ty, offset, index + 1, rest, out);
        }
        let CType::Array(elem, Some(len)) = ty.unqual_top() else {
            return Err(designator_mismatch(d));
        };
        if let Designator::Range(lo_expr, hi_expr) = d {
            let next = self.designate_range(
                elem,
                Some(*len),
                offsets,
                lo_expr,
                hi_expr,
                designators,
                init,
                rest,
                out,
            )?;
            return self.fill_elided(elem, *len, offset, next, rest, out);
        }
        let elem_size = layout_of(elem).size;
        let index = self.designator_index(d, elem_size, Some(*len))?;
        for sub in &mut offsets {
            *sub += index * elem_size;
        }
        self.designate(elem, offsets, designators, init, rest, out)?;
        self.fill_elided(elem, *len, offset, index + 1, rest, out)
    }

    /// Fold one end of an array designator (6.7.10p6) to its nonnegative
    /// constant value, with the expression's span for diagnostics.
    fn designator_const(&mut self, expr: Expr) -> Result<(u64, Span)> {
        let checked = self.check_unevaluated_val(expr)?;
        let span = checked.span().clone();
        let err = |msg: &str| span.clone().into_error(anyhow!("{msg}"));
        let Some(ity) = checked.scalar_ty().int() else {
            return Err(err("array index in initializer not of integer type"));
        };
        let Some(index) = checked.const_val.into_ice()? else {
            return Err(err("nonconstant array index in initializer"));
        };
        if ity.is_signed() && index < 0 {
            return Err(err("array index in initializer exceeds array bounds"));
        }
        let Ok(index) = u64::try_from(index as u128) else {
            return Err(err("array index in initializer exceeds array bounds"));
        };
        Ok((index, span))
    }

    /// Fold an array designator `[index]` (6.7.10p6): an integer constant
    /// expression within the bound, or — for an unknown bound — within the
    /// largest object size.
    fn designator_index(&mut self, d: Designator, elem_size: u64, len: Option<u64>) -> Result<u64> {
        let Designator::Index(expr) = d else {
            return Err(designator_mismatch(d));
        };
        let (index, span) = self.designator_const(expr)?;
        let in_bounds = match len {
            Some(len) => index < len,
            None => fits_unknown_bound(index, elem_size),
        };
        if !in_bounds {
            return Err(span.into_error(anyhow!("array index in initializer exceeds array bounds")));
        }
        Ok(index)
    }

    /// Expand a range before following the rest of the designator path.
    /// Only the final subobjects share an initializer. Their siblings
    /// may already have different initial values.
    #[allow(clippy::too_many_arguments)]
    fn designate_range(
        &mut self,
        elem: &CType,
        len: Option<u64>,
        offsets: Vec<u64>,
        lo_expr: Expr,
        hi_expr: Expr,
        designators: std::vec::IntoIter<Designator>,
        init: Initializer,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<u64> {
        let elem_size = layout_of(elem).size;
        let (lo, lo_span) = self.designator_const(lo_expr)?;
        let (hi, hi_span) = self.designator_const(hi_expr)?;
        if hi < lo {
            return Err(lo_span.into_error(anyhow!("empty index range in initializer")));
        }
        let in_bounds = match len {
            Some(len) => hi < len,
            None => fits_unknown_bound(hi, elem_size),
        };
        if !in_bounds {
            return Err(hi_span.into_error(anyhow!(
                "array index range in initializer exceeds array bounds"
            )));
        }
        let subs = offsets
            .into_iter()
            .flat_map(|off| (lo..=hi).map(move |index| off + index * elem_size))
            .collect();
        self.designate(elem, subs, designators, init, rest, out)?;
        Ok(hi + 1)
    }

    fn init_designated(
        &mut self,
        ty: &CType,
        offsets: Vec<u64>,
        bits: Option<BitField>,
        init: Initializer,
        rest: &mut InitItems,
        out: &mut InitBuf,
    ) -> Result<()> {
        if let [offset] = offsets.as_slice() {
            return match bits {
                Some(bits) => self.init_bit_field(ty, *offset, bits, init, &mut out.stores),
                None => self.init_sub_buf(ty, *offset, init, rest, out),
            };
        }

        // Build a separate template so clearing a previous initialization
        // cannot invalidate the stores we're replicating.
        let span = init.span().clone();
        let mut tmp = InitBuf::default();
        if let Some(bits) = bits {
            self.init_bit_field(ty, 0, bits, init, &mut tmp.stores)?;
        } else {
            self.init_sub_buf(ty, 0, init, rest, &mut tmp)?;
        }
        // An automatic range evaluates its initializer once. Materialize
        // the value before the enclosing declaration, like a VLA bound.
        if self.static_init == StaticInit::None
            && let Some((func, _)) = self.current_func.clone()
        {
            let (qual_ty, obj_ty) =
                self.resolve_complete_object(ty.clone(), "range designator", &span)?;
            let obj = self
                .info
                .insert_local(func, String::new(), obj_ty.clone(), span.clone());
            self.qual_objs.insert(obj, qual_ty);
            let stores = std::mem::take(&mut tmp.stores);
            let place = Place::local(obj);
            let (decl, value) = match obj_ty {
                ObjectTy::Scalar(scalar) => {
                    let ty = scalar.scalar_ty();
                    let mut stores = stores.into_iter();
                    let Some((_, InitValue::Scalar(v) | InitValue::Bits(v, _))) = stores.next()
                    else {
                        unreachable!("a scalar range initializer takes one scalar store")
                    };
                    let load = ValExpr::load(place, ty, span.clone());
                    let value = match bits {
                        Some(bits) => InitValue::Bits(load, bits),
                        None => InitValue::Scalar(load),
                    };
                    (LocalDecl::scalar(obj, ty, Some(v), span.clone()), value)
                }
                ObjectTy::Array { layout, .. } | ObjectTy::Vector { layout, .. } => (
                    LocalDecl::array(obj, layout, Some(stores), span.clone()),
                    InitValue::Agg(AggExpr::place(place, layout, span.clone())),
                ),
                ObjectTy::Record { layout, .. } => (
                    LocalDecl::record(obj, layout, Some(stores), span.clone()),
                    InitValue::Agg(AggExpr::place(place, layout, span)),
                ),
                ObjectTy::RuntimeArray(_) => unreachable!("rejected as a runtime array"),
            };
            self.vla_bounds.push(decl);
            tmp.stores.push((0, value));
        }
        for offset in offsets {
            if bits.is_none() {
                out.clear_subobject(ty, offset);
            }
            for &(off, size, id, member) in &tmp.unions {
                out.unions.push((offset + off, size, id, member));
            }
            for (off, value) in &tmp.stores {
                out.stores.push((offset + off, value.clone()));
            }
        }
        Ok(())
    }

    /// A scalar initializer expression, converted as by assignment (6.7.10p12).
    fn init_scalar(&mut self, ty: &CType, expr: Expr) -> Result<ValExpr> {
        let v = self.check_val_as(expr, ty)?;
        Ok(self.convert_assign_ctx(ty, v, DiscardCtx::Init)?.val)
    }

    // Define a static object, zero-filled or from its initializer (N3220
    // 6.7.10p11), returning its type — complete now, or it is an error.
    fn define_static_obj(
        &mut self,
        id: GlobalId,
        ty: CType,
        init: Option<StaticObjectInit>,
        name: &str,
        span: &Span,
    ) -> Result<CType> {
        // An initializer cannot complete a record or enum type, and
        // flattening one would presuppose its layout: reject an
        // incomplete such type here, as the automatic-local path does,
        // before `static_initializer` runs. An unknown-bound array is
        // exempt: its initializer completes the bound (6.7.10p25).
        if init.is_some() {
            match ty.unatomic() {
                CType::Record(_) if ty.layout().is_none() => {
                    return Err(span.clone().into_error(anyhow!(
                        "storage size of `{name}` isn't known (incomplete type `{ty}`)"
                    )));
                }
                CType::Enum(e) if e.0.underlying().is_none() => {
                    return Err(span.clone().into_error(anyhow!(
                        "variable `{name}` declared with incomplete type `{ty}`"
                    )));
                }
                _ => {}
            }
        }
        let (ty, image) = match init {
            None => (ty, GlobalInit::Zero),
            Some(StaticObjectInit::Parsed(init)) => self.static_initializer(ty, init, name)?,
            Some(StaticObjectInit::Inferred(image)) => (ty, image),
        };
        let Some(layout) = ty.layout() else {
            return Err(incomplete_static_error(&ty, name, span));
        };
        // An initialized flexible tail makes the object larger than
        // sizeof(type); its allocation follows the image.
        let image_len = match &image {
            GlobalInit::Zero | GlobalInit::Common => layout.size,
            GlobalInit::Data { chunks, .. } => chunks.iter().map(|c| c.len() as u64).sum(),
        };
        let layout = Layout { size: layout.size.max(image_len), ..layout };
        let layout = self.aligned_layout(id, layout, span)?;
        let array = matches!(ty.unqual_top(), CType::Array(..));
        self.info.set_static_layout(id, Some(layout), array);
        self.info.define_static(id, image);
        Ok(ty)
    }

    // An initializer for an object of static storage duration must be a
    // constant expression (N3220 6.7.10p4): an arithmetic constant or an
    // address constant (6.6p7–p9), folded here into the object's bytes.
    fn static_initializer(
        &mut self,
        ty: CType,
        init: Initializer,
        name: &str,
    ) -> Result<(CType, GlobalInit)> {
        let previous = std::mem::replace(&mut self.fenv_access, false);
        let previous_init = std::mem::replace(&mut self.in_static_initializer, true);
        let result = self.check_static_initializer(ty, init, name);
        self.in_static_initializer = previous_init;
        self.fenv_access = previous;
        result
    }

    fn check_static_initializer(
        &mut self,
        ty: CType,
        init: Initializer,
        name: &str,
    ) -> Result<(CType, GlobalInit)> {
        let span = init.span().clone();
        let string = matches!(
            &init,
            Initializer::Expr(Expr { kind: ExprKind::StrLit { enc, .. }, .. })
                if can_init_array_from_string(&ty, *enc)
        );
        let init = match init {
            // a braced list, a string literal for a compatible array, or a
            // compound literal (whose own list `init_sub` flattens against
            // a scalar or record object) flattens as an automatic object's
            // does (6.7.10p11); every store must then be constant
            Initializer::Expr(e)
                if !string && !ty.is_complex() && !matches!(e.kind, ExprKind::CompoundLit(..)) =>
            {
                e
            }
            init => {
                let mut stores = Vec::new();
                let previous = std::mem::replace(&mut self.static_init, StaticInit::TopLevel);
                let ty = (|| -> Result<CType> {
                    match (ty.unqual_top(), init) {
                        (CType::Array(elem, None), init)
                            if matches!(
                                init,
                                Initializer::List { .. }
                                    | Initializer::Expr(Expr { kind: ExprKind::StrLit { .. }, .. })
                            ) =>
                        {
                            let len = match init {
                                Initializer::List { items, span } => {
                                    self.init_braced(&ty, 0, items, &span, &mut stores)?
                                }
                                Initializer::Expr(Expr {
                                    kind: ExprKind::StrLit { value, enc },
                                    span,
                                    ..
                                }) => self.init_string(&ty, 0, &value, enc, &span, &mut stores)?,
                                Initializer::Expr(_) => unreachable!("only a string flattens"),
                            };
                            if len == 0 {
                                self.warn_pedantic(
                                    span.clone(),
                                    format!("zero or negative size array `{name}`"),
                                );
                            }
                            Ok(CType::qualified(
                                ty.quals(),
                                CType::Array(elem.clone(), Some(len)),
                            ))
                        }
                        (
                            CType::Array(elem, None),
                            Initializer::Expr(Expr {
                                kind: ExprKind::CompoundLit(parsed, storage, cl_init),
                                span: cl_span,
                            }),
                        ) => {
                            let len = self.init_unsized_static_array_cl(
                                elem,
                                parsed,
                                storage,
                                *cl_init,
                                name,
                                &cl_span,
                                &mut stores,
                            )?;
                            Ok(CType::qualified(
                                ty.quals(),
                                CType::Array(elem.clone(), Some(len)),
                            ))
                        }
                        (_, init) => {
                            let mut rest = Vec::new().into_iter().peekable();
                            self.init_sub(&ty, 0, init, &mut rest, &mut stores)?;
                            Ok(ty)
                        }
                    }
                })();
                self.static_init = previous;
                let ty = ty?;
                // A static flexible-array tail extends past the type's
                // fixed size; the image covers the farthest store.
                let store_end = stores
                    .iter()
                    .map(|(off, v)| {
                        let (_, end) = v.bit_range(*off);
                        end.div_ceil(8) as u64
                    })
                    .max()
                    .unwrap_or(0);
                let size = layout_of(&ty).size.max(store_end);
                return Ok((ty, static_image(size, stores, self.info.statics(), &span)?));
            }
        };
        if let CType::Array(elem, _) = ty.unqual_top() {
            if matches!(init.kind, ExprKind::StrLit { .. }) {
                return Err(span.into_error(anyhow!(
                    "cannot initialize array of `{elem}` from a string literal"
                )));
            }
            return Err(span.into_error(anyhow!("invalid initializer for array `{name}`")));
        }
        // a structure's value is never an arithmetic or address constant
        if ty.record().is_some() {
            self.check_agg(init, &ty)?;
            return Err(span.into_error(anyhow!("initializer element is not constant")));
        }
        // initialization converts as assignment does (6.7.10p12)
        let init_val = self.check_val_as(init, &ty)?;
        let v = self.convert_assign_ctx(&ty, init_val, DiscardCtx::Init)?;
        let sty = v.scalar_ty();
        let value = match sty {
            ScalarTy::Int(_) => match v.const_val.into_ice()? {
                Some(c) => Some(StaticConst::Int(c)),
                None => static_const(&v.val, self.info.statics()),
            },
            ScalarTy::Ptr
            | ScalarTy::Float
            | ScalarTy::Double
            | ScalarTy::LongDouble
            | ScalarTy::Float32
            | ScalarTy::Float64
            | ScalarTy::Float32x
            | ScalarTy::Float64x
            | ScalarTy::Float128
            | ScalarTy::Float16 => static_const(&v.val, self.info.statics()),
        };
        let Some(value) = value else {
            return Err(span.into_error(anyhow!("initializer element is not constant")));
        };
        Ok((ty, scalar_image(sty, value)))
    }

    #[allow(clippy::too_many_arguments)]
    fn init_unsized_static_array_cl(
        &mut self,
        elem: &CType,
        parsed: ParsedType,
        storage: StorageSpecs,
        init: Initializer,
        name: &str,
        span: &Span,
        out: &mut Vec<(u64, InitValue)>,
    ) -> Result<u64> {
        let (cty, bounds) = self.resolve_type_name(parsed, span)?;
        if cty.is_runtime_array() {
            return Err(span.clone().into_error(anyhow!(
                "compound literal has variable length array type `{cty}`"
            )));
        }
        let (cl_static, _, _) = self.compound_literal_storage(storage, span)?;
        let static_storage = cl_static || storage == StorageSpecs::default();
        let CType::Array(celem, clen) = cty.unqual_top() else {
            return Err(span
                .clone()
                .into_error(anyhow!("invalid initializer for array `{name}`")));
        };
        if !static_storage
            || !bounds.is_empty()
            || !unqual_array_elem(elem).compatible(&unqual_array_elem(celem))
        {
            return Err(span
                .clone()
                .into_error(anyhow!("invalid initializer for array `{name}`")));
        }
        let Initializer::List { items, span: list_span } = init else {
            return Err(span
                .clone()
                .into_error(anyhow!("compound literal requires an initializer list")));
        };
        let count = self.init_braced(&cty, 0, items, &list_span, out)?;
        let len = clen.unwrap_or(count);
        if len == 0 {
            self.warn_pedantic(
                span.clone(),
                format!("zero or negative size array `{name}`"),
            );
        }
        Ok(len)
    }

    fn current_switch_mut(&mut self) -> Option<&mut SwitchAcc> {
        for entry in self.cf.iter_mut().rev() {
            match entry {
                CfEntry::Switch(acc) => return Some(acc),
                CfEntry::Loop(_) => {}
                CfEntry::StmtExpr => return None,
            }
        }
        None
    }

    fn eval_case_const(
        &mut self,
        value: Expr,
        switch_ty: IntTy,
        narrow: Option<NarrowBits>,
    ) -> Result<(i128, Span)> {
        // The label converts to the promoted controlling type, the type it
        // dispatches in (6.8.4.2p5), and must be an integer constant
        // expression (p3).
        let checked = self.check_unevaluated_val(value)?;
        let span = checked.span().clone();
        if checked.scalar_ty().int().is_none() {
            return Err(
                span.into_error(anyhow!("case label is not an integer constant expression"))
            );
        }
        let from_ty = checked.scalar_ty();
        let converted = checked.const_val.convert(from_ty, ScalarTy::Int(switch_ty));
        let converted = match (converted, narrow) {
            (ConstVal::Known(v), Some(n)) => ConstVal::Known(
                BitField { size: 16, shift: 0, width: n.width, signed: n.signed }.truncate_128(v),
            ),
            (other, _) => other,
        };
        let Some(v) = converted.into_ice()? else {
            return Err(
                span.into_error(anyhow!("case label is not an integer constant expression"))
            );
        };
        Ok((v, span))
    }

    fn check_label(&mut self, kind: ast::LabelKind, span: &Span) -> Result<Option<LabelKind>> {
        if !matches!(kind, ast::LabelKind::Named { .. }) {
            self.check_case_vm(span)?;
        }
        match kind {
            ast::LabelKind::Case(value) => {
                let Some(acc) = self.current_switch_mut().map(|acc| (acc.ty, acc.narrow)) else {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("`case` label not within a switch")));
                };
                let (switch_ty, narrow) = acc;
                let (v, val_span) = self.eval_case_const(value, switch_ty, narrow)?;
                let m = switch_order_key(v, switch_ty);
                let acc = self.current_switch_mut().unwrap();
                insert_case_range(acc, v, v, m, m, &val_span)?;
                Ok(Some(LabelKind::Case(v)))
            }
            ast::LabelKind::CaseRange(lo_expr, hi_expr) => {
                let Some(acc) = self.current_switch_mut().map(|acc| (acc.ty, acc.narrow)) else {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("`case` label not within a switch")));
                };
                let (switch_ty, narrow) = acc;
                let (lo, _) = self.eval_case_const(lo_expr, switch_ty, narrow)?;
                let (hi, _) = self.eval_case_const(hi_expr, switch_ty, narrow)?;
                let mlo = switch_order_key(lo, switch_ty);
                let mhi = switch_order_key(hi, switch_ty);
                // GNU accepts empty ranges (warning only) and never matches them.
                if mlo > mhi {
                    return Ok(None);
                }
                let acc = self.current_switch_mut().unwrap();
                insert_case_range(acc, lo, hi, mlo, mhi, span)?;
                if mlo == mhi {
                    Ok(Some(LabelKind::Case(lo)))
                } else {
                    Ok(Some(LabelKind::CaseRange(lo, hi)))
                }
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
                Ok(Some(LabelKind::Default))
            }
            ast::LabelKind::Named { name, id: occ } => {
                let id = self
                    .label_resolution(occ)
                    .or_else(|| self.labels.get(&name).copied())
                    .expect("collect_labels resolved every label");
                let ids = self.vm_live.iter().map(|&(id, _)| id).collect();
                let vlas = self.vm_live.iter().filter_map(|&(_, vla)| vla).collect();
                self.label_vm.insert(id, ids);
                self.info.set_label_vlas(id, vlas);
                self.info.set_label_cleanups(id, self.cleanup_live.clone());
                Ok(Some(LabelKind::Named(id)))
            }
        }
    }

    // A `switch` may not jump past a variably modified declaration into
    // its scope (6.8.4.2p2).
    fn check_case_vm(&mut self, span: &Span) -> Result<()> {
        let live = self.vm_live.len();
        match self.current_switch_mut() {
            Some(acc) if acc.vm_depth < live => Err(span.clone().into_error(anyhow!(
                "switch jumps into the scope of an identifier with variably modified type"
            ))),
            _ => Ok(()),
        }
    }

    fn check_stmt(
        &mut self,
        stmt: Stmt,
        func: FuncId,
        ret: Option<&CType>,
    ) -> Result<checked::Stmt> {
        let span = stmt.span;
        self.check_attrs(&stmt.attrs)?;
        match stmt.kind {
            StmtKind::FenvAccess(enabled) => {
                self.fenv_access = enabled;
                Ok(checked::Stmt::fenv_access(enabled, span))
            }
            StmtKind::Compound(stmts) => {
                // a block opens a scope; its declarations vanish at the `}`
                let vm_depth = self.vm_live.len();
                let cleanup_depth = self.cleanup_live.len();
                let checked = self.in_scope(|this| {
                    let mut out = Vec::with_capacity(stmts.len());
                    let mut iter = stmts.into_iter().peekable();
                    let mut flow_dead = false;
                    while let Some(stmt) = iter.next() {
                        if this.fallthrough_pending.is_some() {
                            if matches!(
                                stmt.kind,
                                StmtKind::Label {
                                    kind: ast::LabelKind::Case(_)
                                        | ast::LabelKind::CaseRange(_, _)
                                        | ast::LabelKind::Default,
                                    ..
                                }
                            ) {
                                this.fallthrough_pending = None;
                            } else {
                                let pend = this.fallthrough_pending.take().unwrap();
                                return Err(pend.into_error(anyhow!(
                                    "`fallthrough` attribute must directly precede a `case` or `default` label"
                                )));
                            }
                        }
                        if matches!(stmt.kind, StmtKind::Label { .. }) {
                            flow_dead = false;
                        }
                        let ends_flow = matches!(
                            stmt.kind,
                            StmtKind::Return(_)
                                | StmtKind::Break
                                | StmtKind::Continue
                                | StmtKind::Goto { .. }
                                | StmtKind::ComputedGoto(_)
                        );
                        if matches!(stmt.kind, StmtKind::AttrDecl)
                            && stmt.attrs.iter().any(|a| a.is_fallthrough())
                        {
                            // A fallthrough declaration is only in place
                            // directly before a switch label in this block.
                            let next_is_label = matches!(
                                iter.peek().map(|s| &s.kind),
                                Some(StmtKind::Label {
                                    kind: ast::LabelKind::Case(_)
                                        | ast::LabelKind::CaseRange(_, _)
                                        | ast::LabelKind::Default,
                                    ..
                                })
                            );
                            if next_is_label && this.in_switch() {
                                this.check_attrs(&stmt.attrs)?;
                                out.push(checked::Stmt::empty(stmt.span));
                                continue;
                            }
                            if iter.peek().is_none() && this.in_switch() {
                                // Last in this block: defer to the
                                // enclosing block's next sibling.
                                this.fallthrough_pending = Some(stmt.span.clone());
                                this.check_attrs(&stmt.attrs)?;
                                out.push(checked::Stmt::empty(stmt.span));
                                continue;
                            }
                            check_no_fallthrough(&stmt.attrs)?;
                        }
                        out.push(
                            this.with_dead(flow_dead, |this| this.check_stmt(stmt, func, ret))?,
                        );
                        if ends_flow {
                            flow_dead = true;
                        }
                    }
                    Ok(out)
                })?;
                self.vm_live.truncate(vm_depth);
                self.cleanup_live.truncate(cleanup_depth);
                Ok(checked::Stmt::compound(checked, span))
            }
            StmtKind::AttrDecl => {
                // `stmt.attrs` carries the declaration's attributes; a
                // fallthrough seen here was not directly before a switch
                // label (the compound arm above handles the valid place).
                check_no_fallthrough(&stmt.attrs)?;
                Ok(checked::Stmt::empty(span))
            }
            StmtKind::StaticAssert { expr, message } => {
                self.check_static_assert(expr, message, &span)?;
                Ok(checked::Stmt::empty(span))
            }
            StmtKind::TagDecl(spec) => {
                self.resolve_record(&spec, true, None)?;
                Ok(checked::Stmt::empty(span))
            }
            StmtKind::EnumDecl(spec) => {
                self.resolve_enum(&spec, true)?;
                Ok(checked::Stmt::empty(span))
            }
            StmtKind::Decl(decls, aligns) => {
                let locals = self.declare_locals(func, decls, aligns)?;
                if locals.is_empty() {
                    Ok(checked::Stmt::empty(span))
                } else {
                    Ok(checked::Stmt::decls(locals, span))
                }
            }
            StmtKind::Expr(expr) => Ok(checked::Stmt::expr(self.check_void(expr)?.expr, span)),
            StmtKind::If { cond, then, els } => {
                let cond = self.check_test(cond)?;
                let truth = cond.const_val.truth();
                let cond = cond.val;
                let then = self.with_dead(truth == Some(false), |this| {
                    this.check_stmt(*then, func, ret)
                })?;
                let els =
                    match els {
                        Some(e) => Some(self.with_dead(truth == Some(true), |this| {
                            this.check_stmt(*e, func, ret)
                        })?),
                        None => None,
                    };
                Ok(checked::Stmt::if_(cond, then, els, span))
            }
            StmtKind::While { cond, body } => {
                let id = self.next_loop_id();
                let cond = self.check_test(cond)?;
                let truth = cond.const_val.truth();
                let cond = cond.val;
                let body = self.with_dead(truth == Some(false), |this| {
                    this.check_loop_body(id, *body, func, ret)
                })?;
                Ok(checked::Stmt::while_(id, cond, body, span))
            }
            StmtKind::DoWhile { body, cond } => {
                let id = self.next_loop_id();
                // Body first (it always runs once), then the controlling
                // expression, which lives in the enclosing scope.
                let body = self.check_loop_body(id, *body, func, ret)?;
                let cond = self.check_test(cond)?.val;
                Ok(checked::Stmt::do_while(id, body, cond, span))
            }
            StmtKind::For { init, cond, step, body } => {
                self.check_for(init, cond, step, *body, func, ret, span)
            }
            StmtKind::Switch { disc, body } => self.check_switch(disc, *body, func, ret, span),
            StmtKind::Break => {
                let Some(target) = self.cf.iter().rev().find_map(|e| match e {
                    CfEntry::Loop(id) => Some(BreakTarget::Loop(*id)),
                    CfEntry::Switch(sw) => Some(BreakTarget::Switch(sw.id)),
                    CfEntry::StmtExpr => None,
                }) else {
                    return Err(span.into_error(anyhow!("`break` is not inside a loop or switch")));
                };
                Ok(checked::Stmt::break_(target, span))
            }
            StmtKind::Continue => {
                let Some(target) = self.cf.iter().rev().find_map(|e| match e {
                    CfEntry::Loop(id) => Some(*id),
                    CfEntry::Switch(_) | CfEntry::StmtExpr => None,
                }) else {
                    return Err(span.into_error(anyhow!("`continue` is not inside a loop")));
                };
                Ok(checked::Stmt::continue_(target, span))
            }
            StmtKind::Goto { label, id: occ } => {
                let Some(id) = self
                    .label_resolution(occ)
                    .or_else(|| self.labels.get(&label).copied())
                else {
                    return Err(span.into_error(anyhow!("use of undeclared label `{label}`")));
                };
                let ids = self.vm_live.iter().map(|&(id, _)| id).collect();
                self.pending_vm_gotos.push((id, ids, span.clone()));
                Ok(checked::Stmt::goto(id, span))
            }
            StmtKind::LocalLabels(_) => Ok(checked::Stmt::empty(span)),
            StmtKind::ComputedGoto(expr) => {
                let is_addr_of = matches!(expr.kind, ExprKind::AddrOf { .. });
                let v = match self.check_maybe_void(expr)? {
                    CheckedOptVal::Val(v) => v,
                    CheckedOptVal::Void(_) | CheckedOptVal::Agg(_) => {
                        return Err(span.into_error(anyhow!("computed goto must be pointer type")));
                    }
                };
                let target = if v.is_npc() {
                    ValExpr::convert(v.val, ScalarTy::Ptr, span.clone())
                } else if v.scalar_ty() == ScalarTy::Ptr
                    && !matches!(v.val.kind(), ValExprKind::ArrayDecay(_))
                    && (is_addr_of || !matches!(v.val.kind(), ValExprKind::FuncAddr(_)))
                {
                    v.val
                } else {
                    return Err(span.into_error(anyhow!("computed goto must be pointer type")));
                };
                Ok(checked::Stmt::computed_goto(target, span))
            }
            StmtKind::Label { kind, body } => {
                let kind = self.check_label(kind, &span)?;
                let body = match body {
                    Some(b) => Some(self.check_stmt(*b, func, ret)?),
                    None => None,
                };
                match kind {
                    Some(kind) => Ok(checked::Stmt::label(kind, body, span)),
                    None => Ok(body.unwrap_or_else(|| checked::Stmt::empty(span))),
                }
            }
            StmtKind::Return(expr) => {
                if self.info.funcs()[func].emission.noreturn {
                    self.warn(
                        span.clone(),
                        "function declared `noreturn` has a return statement",
                    );
                }
                self.check_return(expr, ret, span)
            }
            StmtKind::Asm(asm) => self.check_asm_stmt(asm, span),
            StmtKind::Empty => Ok(checked::Stmt::empty(span)),
        }
    }

    fn check_asm_stmt(&mut self, asm: crate::ast::AsmStmt, span: Span) -> Result<checked::Stmt> {
        use crate::types::{AsmClobbers, AsmDir, AsmOperandMeta, AsmRegClass, InlineAsmMeta, Type};

        let volatile = asm.volatile || !asm.extended || asm.outputs.is_empty() || asm.goto;
        if !asm.extended {
            return Ok(checked::Stmt::asm(
                checked::CheckedAsm {
                    meta: InlineAsmMeta {
                        template: asm.template,
                        extended: false,
                        volatile,
                        inline: asm.inline,
                        outputs: Vec::new(),
                        inputs: Vec::new(),
                        clobbers: AsmClobbers::default(),
                        goto_labels: Vec::new(),
                    },
                    args: Vec::new(),
                    goto_labels: Vec::new(),
                },
                span,
            ));
        }

        let mut names = FxHashSet::default();
        let mut outputs = Vec::with_capacity(asm.outputs.len());
        let mut inputs = Vec::with_capacity(asm.inputs.len());
        let mut args = Vec::with_capacity(asm.outputs.len() + asm.inputs.len());

        for op in asm.outputs {
            if let Some(ref name) = op.name
                && !names.insert(name.clone())
            {
                return Err(op
                    .span
                    .into_error(anyhow!("duplicate `asm` operand name `{name}`")));
            }
            let constraint = parse_asm_constraint(&op.constraint, true, &outputs, &op.span)?;
            let mut target = self.check_place(
                op.expr,
                "lvalue required in `asm` statement",
                &op.span,
                false,
            )?;
            if target.place.bits().is_some() {
                return Err(op
                    .span
                    .into_error(anyhow!("cannot use bit-field as `asm` output")));
            }
            if target.register && constraint.allow_reg.is_none() {
                return Err(op
                    .span
                    .into_error(anyhow!("address of a `register` object requested in `asm`")));
            }
            let is_scalar = matches!(target.ty, PlaceTy::Scalar(_));
            let place_ty = check_modifiable(&target)?;
            let ty = if constraint.allow_reg.is_some() {
                if !is_scalar {
                    return Err(op.span.into_error(anyhow!(
                        "non-scalar type `{place_ty}` cannot use register constraint in `asm`"
                    )));
                }
                asm_scalar_type(
                    scalar_ty_of(&place_ty),
                    constraint.allow_reg,
                    constraint.allow_mem,
                    &op.span,
                )?
            } else if is_scalar {
                asm_scalar_type(scalar_ty_of(&place_ty), None, true, &op.span).unwrap_or(Type::Void)
            } else {
                Type::Void
            };
            let prelude = std::mem::take(&mut target.prelude);
            let addr = wrap_val(
                prelude,
                ValExpr::addr_of(target.place, op.span.clone()),
                &op.span,
            );
            args.push(addr);
            outputs.push(AsmOperandMeta { name: op.name, constraint, ty, is_addr: true });
        }

        for op in asm.inputs {
            if let Some(ref name) = op.name
                && !names.insert(name.clone())
            {
                return Err(op
                    .span
                    .into_error(anyhow!("duplicate `asm` operand name `{name}`")));
            }
            let constraint = parse_asm_constraint(&op.constraint, false, &outputs, &op.span)?;
            let mem_only = constraint.allow_mem
                && constraint.allow_reg.is_none()
                && !constraint.allow_imm
                && constraint.tied_to.is_none();
            if mem_only {
                let mut target = self.check_place(
                    op.expr,
                    "memory input in `asm` must be an lvalue",
                    &op.span,
                    false,
                )?;
                if target.place.bits().is_some() {
                    return Err(op
                        .span
                        .into_error(anyhow!("cannot use bit-field as `asm` memory operand")));
                }
                if target.register {
                    return Err(op
                        .span
                        .into_error(anyhow!("address of a `register` object requested in `asm`")));
                }
                let ty = match &target.ty {
                    PlaceTy::Void => {
                        return Err(op
                            .span
                            .into_error(anyhow!("invalid use of void expression in `asm`")));
                    }
                    PlaceTy::Scalar(c) => {
                        asm_scalar_type(scalar_ty_of(c), None, true, &op.span).unwrap_or(Type::Void)
                    }
                    _ => Type::Void,
                };
                let prelude = std::mem::take(&mut target.prelude);
                let addr = wrap_val(
                    prelude,
                    ValExpr::addr_of(target.place, op.span.clone()),
                    &op.span,
                );
                args.push(addr);
                inputs.push(AsmOperandMeta { name: op.name, constraint, ty, is_addr: true });
            } else {
                let val = self.check_val(op.expr)?;
                let sty = val.val.ty();
                let ty =
                    asm_scalar_type(sty, constraint.allow_reg, constraint.allow_mem, &op.span)?;
                if constraint.imm_int_only
                    && constraint.allow_reg.is_none()
                    && !constraint.allow_mem
                    && matches!(ty, Type::F32 | Type::F64)
                {
                    return Err(op
                        .span
                        .into_error(anyhow!("non-integer operand for `n` constraint in `asm`")));
                }
                args.push(val.val);
                inputs.push(AsmOperandMeta { name: op.name, constraint, ty, is_addr: false });
            }
        }

        let mut clobbers = AsmClobbers::default();
        for (raw, cspan) in asm.clobbers {
            parse_asm_clobber(&raw, &mut clobbers, &cspan)?;
        }

        let mut out_fixed = 0u16;
        let mut early_fixed = 0u16;
        for out in &outputs {
            if let Some(AsmRegClass::Fixed(code)) = out.constraint.allow_reg {
                let bit = 1u16 << code;
                if clobbers.gpr_mask & bit != 0 {
                    return Err(span.into_error(anyhow!(
                        "`asm` clobber conflicts with fixed-register output"
                    )));
                }
                if out_fixed & bit != 0 {
                    return Err(
                        span.into_error(anyhow!("conflicting fixed-register outputs in `asm`"))
                    );
                }
                out_fixed |= bit;
                if out.constraint.earlyclobber {
                    early_fixed |= bit;
                }
            }
        }
        let mut in_fixed = 0u16;
        for inp in &inputs {
            if let Some(AsmRegClass::Fixed(code)) = inp.constraint.allow_reg {
                let bit = 1u16 << code;
                if clobbers.gpr_mask & bit != 0 {
                    return Err(span
                        .into_error(anyhow!("`asm` clobber conflicts with fixed-register input")));
                }
                if inp.constraint.tied_to.is_none() {
                    if in_fixed & bit != 0 {
                        return Err(
                            span.into_error(anyhow!("conflicting fixed-register inputs in `asm`"))
                        );
                    }
                    if early_fixed & bit != 0 {
                        return Err(span.into_error(anyhow!(
                            "earlyclobber output conflicts with fixed-register input in `asm`"
                        )));
                    }
                    in_fixed |= bit;
                }
            }
            if let Some(idx) = inp.constraint.tied_to
                && outputs[idx].constraint.dir != AsmDir::Out
            {
                return Err(span.into_error(anyhow!(
                    "matching constraint cannot reference `+` read-write output in `asm`"
                )));
            }
        }

        let mut goto_label_ids = Vec::with_capacity(asm.goto_labels.len());
        let mut goto_label_names = Vec::with_capacity(asm.goto_labels.len());
        for (label, occ, lspan) in asm.goto_labels {
            let Some(id) = self
                .label_resolution(occ)
                .or_else(|| self.labels.get(&label).copied())
            else {
                return Err(lspan.into_error(anyhow!("use of undeclared label `{label}`")));
            };
            let ids = self.vm_live.iter().map(|&(id, _)| id).collect();
            self.pending_vm_gotos.push((id, ids, lspan));
            goto_label_ids.push(id);
            goto_label_names.push(label);
        }

        Ok(checked::Stmt::asm(
            checked::CheckedAsm {
                meta: InlineAsmMeta {
                    template: asm.template,
                    extended: true,
                    volatile,
                    inline: asm.inline,
                    outputs,
                    inputs,
                    clobbers,
                    goto_labels: goto_label_names,
                },
                args,
                goto_labels: goto_label_ids,
            },
            span,
        ))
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
        let vm_depth = self.vm_live.len();
        let cleanup_depth = self.cleanup_live.len();
        // The for clause opens a scope enclosing cond, step, and body
        // (6.8.5.3); the body's own block still nests inside it.
        let res = self.in_scope(|this| {
            let init = match init {
                Some(init) => {
                    this.check_attrs(&init.attrs)?;
                    match init.kind {
                    StmtKind::StaticAssert { expr, message } => {
                        this.check_static_assert(expr, message, &init.span)?;
                        None
                    }
                    StmtKind::TagDecl(spec) => {
                        if this.mode.std < Std::C23 {
                            this.warn_pedantic(
                                init.span.clone(),
                                "ISO C forbids declaration of non-`auto`/`register` entity in `for` loop before C23",
                            );
                        }
                        this.resolve_record(&spec, true, None)?;
                        None
                    }
                    StmtKind::EnumDecl(spec) => {
                        if this.mode.std < Std::C23 {
                            this.warn_pedantic(
                                init.span.clone(),
                                "ISO C forbids declaration of non-`auto`/`register` entity in `for` loop before C23",
                            );
                        }
                        this.resolve_enum(&spec, true)?;
                        None
                    }
                    StmtKind::Decl(decls, aligns) => {
                        if this.mode.std < Std::C23 {
                            for item in &decls {
                                let bad_storage = item.storage.thread_local
                                    || item.storage.constexpr
                                    || matches!(
                                        item.storage.class,
                                        Some(
                                            StorageClass::Static
                                                | StorageClass::Extern
                                                | StorageClass::Typedef
                                        )
                                    );
                                let is_func = matches!(
                                    item.ty.derived.first(),
                                    Some(Derived::Func { .. })
                                ) || this.base_func_header(item).is_some();
                                if bad_storage || is_func {
                                    this.warn_pedantic(
                                        item.span.clone(),
                                        "ISO C forbids declaration of non-`auto`/`register` entity in `for` loop before C23",
                                    );
                                }
                            }
                        }
                        let locals = this.declare_locals(func, decls, aligns)?;
                        if locals.is_empty() {
                            None
                        } else {
                            Some(ForInit::Decls(locals))
                        }
                    }
                    StmtKind::Expr(expr) => Some(ForInit::Expr(this.check_void(expr)?.expr)),
                    StmtKind::AttrDecl => {
                        check_no_fallthrough(&init.attrs)?;
                        None
                    }
                    _ => unreachable!(
                        "parser builds only decl, expr, static_assert, or attr_decl for `for` init"
                    ),
                }
                },
                None => None,
            };
            let (cond, body_dead) = match cond {
                Some(c) => {
                    let c = this.check_test(c)?;
                    let dead = c.const_val.truth() == Some(false);
                    (Some(c.val), dead)
                }
                None => (None, false),
            };
            let step = match step {
                Some(s) => {
                    Some(this.with_dead(body_dead, |this| this.check_void(s))?.expr)
                }
                None => None,
            };
            let body = this.with_dead(body_dead, |this| this.check_loop_body(id, body, func, ret))?;
            Ok(checked::Stmt::for_(id, init, cond, step, body, span))
        });
        self.vm_live.truncate(vm_depth);
        self.cleanup_live.truncate(cleanup_depth);
        res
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
        let checked = self.check_val(disc)?;
        let Some(ity) = checked.scalar_ty().int() else {
            return Err(checked
                .span()
                .clone()
                .into_error(anyhow!("switch quantity is not an integer")));
        };
        // it undergoes the integer promotions (6.8.4.2p5); a wide
        // narrow type is unpromoted, so labels convert to it instead
        let narrow = checked.bit_field.filter(|n| n.width > 32);
        let promoted = ity.promote();
        let disc = convert_val(checked, CType::Int(promoted)).val;
        let id = self.next_switch_id();
        self.cf.push(CfEntry::Switch(SwitchAcc {
            id,
            ty: promoted,
            narrow,
            ranges: BTreeMap::new(),
            has_default: false,
            vm_depth: self.vm_live.len(),
        }));
        let body = self.check_stmt(body, func, ret);
        self.cf.pop();
        // A fallthrough as the switch body's last statement has no
        // following label; gcc accepts it silently.
        self.fallthrough_pending = None;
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
                // ISO C forbids an operand in a `void` function (6.8.6.4p1),
                // but GNU C accepts a `void` expression and evaluates it for
                // its side effects.
                let expr_span = expr.span.clone();
                match self.check_maybe_void(expr)? {
                    CheckedOptVal::Void(v) => Ok(checked::Stmt::ret_void(v.expr, span)),
                    CheckedOptVal::Val(_) | CheckedOptVal::Agg(_) => Err(expr_span.into_error(
                        anyhow!("`return` with a value in a function returning `void`"),
                    )),
                }
            }
            (Some(expr), Some(ret)) if ret.is_agg_value() => {
                Ok(checked::Stmt::ret_agg(self.check_agg(expr, ret)?, span))
            }
            (Some(expr), Some(ret)) => {
                let checked = self.check_val_as(expr, ret)?;
                // converts to the return type as if by assignment (6.8.6.4p3)
                Ok(checked::Stmt::ret(
                    Some(
                        self.convert_assign_ctx(ret, checked, DiscardCtx::Return)?
                            .val,
                    ),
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

    fn runtime_fenv(&self) -> bool {
        self.fenv_access
            && self.static_init == StaticInit::None
            && (!self.unevaluated || self.checking_constant_p)
    }

    /// Check an expression whose scalar value is used (N3220 6.3.2.2).
    fn check_unevaluated_val(&mut self, expr: Expr) -> Result<CheckedVal> {
        let previous = std::mem::replace(&mut self.unevaluated, true);
        let result = self.check_val(expr);
        self.unevaluated = previous;
        result
    }

    fn check_val(&mut self, expr: Expr) -> Result<CheckedVal> {
        let span = expr.span.clone();
        match self.check_maybe_void(expr)? {
            CheckedOptVal::Val(v) => Ok(v),
            CheckedOptVal::Void(_) => {
                Err(span.into_error(anyhow!("void value not ignored as it ought to be")))
            }
            CheckedOptVal::Agg(a) => {
                Err(span.into_error(anyhow!("`{}` value used where a scalar is required", a.ty)))
            }
        }
    }

    /// Check an expression initializing or assigned to an object of
    /// structure or union type `dst` (N3220 6.5.16.1p1, 6.7.10p13): it must
    /// have a compatible type.
    fn check_agg(&mut self, expr: Expr, dst: &CType) -> Result<AggExpr> {
        let span = expr.span.clone();
        // a complex `dst` takes any arithmetic value (6.5.16.1p1)
        if let Some(real) = dst.complex_real() {
            let real = scalar_ty_of(real);
            return match self.check_operand(expr)? {
                Operand::Real(v) if !v.is_arithmetic() => {
                    Err(span.into_error(incompatible_assign(&v.to_ctype(), dst)))
                }
                src => Ok(to_complex(src, real)),
            };
        }
        // a vector comparison result converts to any vector type of the
        // same byte size (gcc); see `expr_cmp_derived`
        let cmp_derived = self.expr_cmp_derived(&expr);
        let src = match self.check_maybe_void(expr)? {
            CheckedOptVal::Agg(a)
                if a.ty.compatible(dst.unatomic())
                    || (cmp_derived
                        && dst.vector().is_some_and(|(_, b)| {
                            a.ty.vector().is_some_and(|(_, ab)| ab == b)
                        })) =>
            {
                return Ok(a.expr);
            }
            other => opt_ctype(&other),
        };
        Err(span.into_error(incompatible_assign(&src, dst)))
    }

    /// Check an operand of an arithmetic or scalar operator: a real
    /// scalar, or a complex value (which is held in storage). Anything else
    /// is rejected as `check_val` rejects it.
    fn check_operand(&mut self, expr: Expr) -> Result<Operand> {
        let span = expr.span.clone();
        match self.check_maybe_void(expr)? {
            CheckedOptVal::Val(v) => Ok(Operand::Real(v)),
            CheckedOptVal::Agg(a) if a.ty.is_complex() => Ok(Operand::Complex(a)),
            CheckedOptVal::Void(_) => {
                Err(span.into_error(anyhow!("void value not ignored as it ought to be")))
            }
            CheckedOptVal::Agg(a) => {
                Err(span.into_error(anyhow!("`{}` value used where a scalar is required", a.ty)))
            }
        }
    }

    /// `check_val` for a value about to convert as if by assignment to
    /// `dst`: a complex value converts to a real or integer `dst` here
    /// (6.3.1.7p2).
    fn check_val_as(&mut self, expr: Expr, dst: &CType) -> Result<CheckedVal> {
        let operand = self.check_operand(expr)?;
        operand_as(operand, dst)
    }

    /// A scalar tested against zero: a controlling expression, or an
    /// operand of `!`, `&&`, `||` or `?:`. A complex one is false only if
    /// both its parts are zero (6.3.1.2).
    fn check_test(&mut self, expr: Expr) -> Result<CheckedVal> {
        Ok(operand_test(self.check_operand(expr)?))
    }

    /// A binary operator with a complex operand (6.5.5–6.5.9): `+ - * /`
    /// compute in the complex type of the operands' common real type
    /// (6.3.1.8p1, a real operand staying real), `==`/`!=` compare in it,
    /// and no other operator takes a complex operand.
    fn check_complex_binary(
        &mut self,
        op: BinOp,
        l: Operand,
        r: Operand,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let fop = match op {
            BinOp::Add => Some(FBinOp::Add),
            BinOp::Sub => Some(FBinOp::Sub),
            BinOp::Mul => Some(FBinOp::Mul),
            BinOp::Div => Some(FBinOp::Div),
            _ => None,
        };
        let compares = matches!(op, BinOp::Eq | BinOp::Ne);
        if !l.is_arithmetic() || !r.is_arithmetic() || (fop.is_none() && !compares) {
            return Err(span.into_error(anyhow!(
                "invalid operands to binary `{op}` (`{}` and `{}`)",
                l.ctype(),
                r.ctype()
            )));
        }
        let real = complex_common(
            matches!(l, Operand::Complex(_)),
            l.real_sty(),
            matches!(r, Operand::Complex(_)),
            r.real_sty(),
        );
        let (lhs, rhs) = (complex_operand(l, real), complex_operand(r, real));
        let Some(fop) = fop else {
            let const_val = if real.int().is_some()
                && let (Some((a, b)), Some((c, d))) =
                    (ice_complex_operand(&lhs), ice_complex_operand(&rhs))
            {
                let eq = a == c && b == d;
                ConstVal::Known(i128::from(eq != (op == BinOp::Ne)))
            } else {
                ConstVal::NotIce
            };
            let val = ValExpr::complex_cmp(op == BinOp::Ne, lhs, rhs, real, span);
            return Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)));
        };
        let expr = AggExpr::complex(ComplexKind::Bin { op: fop, lhs, rhs }, real, span);
        Ok(CheckedOptVal::Agg(CheckedAgg {
            expr,
            ty: complex_of(real),
        }))
    }

    /// `+z`, `-z`, and GNU `~z` (the conjugate); `!z` is `check_test`'s.
    fn check_complex_unary(
        &mut self,
        op: UnOp,
        c: CheckedAgg,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let real = complex_real_sty(&c.ty);
        let expr = match op {
            UnOp::Plus => c.expr.with_span(span),
            UnOp::Neg => AggExpr::complex(ComplexKind::Neg(c.expr), real, span),
            UnOp::BitNot => {
                self.warn_pedantic(
                    span.clone(),
                    "ISO C does not support `~` for complex conjugation",
                );
                AggExpr::complex(ComplexKind::Conj(c.expr), real, span)
            }
            UnOp::Not => unreachable!("`!` tests its operand"),
        };
        Ok(CheckedOptVal::Agg(CheckedAgg { expr, ty: c.ty }))
    }

    // `lhs op= rhs`, `++lhs`, `lhs--`, ... where the place or `rhs` is
    // complex (6.5.16.2p3): the update computes in the complex type of the
    // two sides' common real type, and stores the result converted to the
    // place's type. An `_Atomic` place updates in a compare-exchange loop,
    // as an atomic float does.
    fn build_complex_update(
        &mut self,
        target: CheckedPlace,
        op: BinOp,
        rhs: Operand,
        yield_val: UpdateYield,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let place_ty = check_modifiable(&target)?;
        let value_ty = place_ty.unatomic().clone();
        let fop = match op {
            BinOp::Add => Some(FBinOp::Add),
            BinOp::Sub => Some(FBinOp::Sub),
            BinOp::Mul => Some(FBinOp::Mul),
            BinOp::Div => Some(FBinOp::Div),
            _ => None,
        };
        let (Some(fop), true, true) = (fop, rhs.is_arithmetic(), value_ty.is_arithmetic()) else {
            return Err(span.into_error(anyhow!(
                "invalid operands to `{op}=` (`{place_ty}` and `{}`)",
                rhs.ctype()
            )));
        };
        let place_real = value_ty.complex_real().map(scalar_ty_of);
        let place_sty = place_real.unwrap_or_else(|| scalar_ty_of(&value_ty));
        let comp = complex_common(
            place_real.is_some(),
            place_sty,
            matches!(rhs, Operand::Complex(_)),
            rhs.real_sty(),
        );
        let bits = target.place.bits();
        let CheckedPlace { place, prelude, .. } = target;
        match place_real {
            Some(real) => {
                let rhs = complex_operand(rhs, comp);
                let update = ComplexKind::Update { lhs: place, op: fop, comp, rhs, yield_val };
                let expr = AggExpr::complex(update, real, span.clone());
                Ok(CheckedOptVal::Agg(CheckedAgg {
                    expr: wrap_agg(prelude, expr, &span),
                    ty: value_ty,
                }))
            }
            None => {
                let rhs = to_complex(rhs, comp);
                let place_sty = scalar_ty_of(&place_ty);
                let val = ValExpr::complex_update(
                    place,
                    place_sty,
                    fop,
                    comp,
                    rhs,
                    yield_val,
                    span.clone(),
                );
                let val = wrap_val(prelude, val, &span);
                Ok(CheckedOptVal::Val(match bits {
                    Some(bits) => bit_field_value(val, &place_ty, bits),
                    None => CheckedVal::from_scalar(val, value_ty, ConstVal::NotIce),
                }))
            }
        }
    }

    // GNU `__real__ e` / `__imag__ e` of an lvalue: the part of a complex
    // object, an lvalue of its real type; `__real__` of a real lvalue is
    // that lvalue.
    fn check_part_place(
        &mut self,
        imag: bool,
        expr: Expr,
        span: Span,
        non_lvalue_msg: &str,
        outer_span: &Span,
    ) -> Result<CheckedPlace> {
        let base = self.check_place(expr, non_lvalue_msg, outer_span, false)?;
        match &base.ty {
            PlaceTy::Complex(ty) => {
                let real = ty.complex_real().expect("a complex place").clone();
                let offset = if imag { layout_of(&real).size } else { 0 };
                let part = CType::qualified(ty.quals(), real);
                Ok(CheckedPlace {
                    place: Place::member(base.place, offset),
                    ty: PlaceTy::Scalar(part),
                    span,
                    ..base
                })
            }
            PlaceTy::Scalar(ty) if !imag && ty.is_arithmetic() => Ok(base),
            _ => Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}"))),
        }
    }

    // A call of <complex.h>'s `creal`, `cimag` or `conj` (of real type
    // `real`), which gcc expands inline: the argument converts to the
    // parameter's complex type, then yields its part or its conjugate.
    fn check_complex_part_call(
        &mut self,
        part: PartFn,
        real: ScalarTy,
        arg: Expr,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let ty = complex_of(real);
        let expr = self.check_agg(arg, &ty)?;
        let offset = match part {
            PartFn::Conj => {
                let expr = AggExpr::complex(ComplexKind::Conj(expr), real, span);
                return Ok(CheckedOptVal::Agg(CheckedAgg { expr, ty }));
            }
            PartFn::Real => 0,
            PartFn::Imag => complex_layout(real).size / 2,
        };
        let val = ValExpr::load(Place::member(Place::agg(expr), offset), real, span);
        Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
            val,
            float_ctype(real),
            ConstVal::NotIce,
        )))
    }

    // `__real__ e` / `__imag__ e` as a value: a part of a complex value, or
    // a real (arithmetic) value itself or a zero of its type.
    fn check_part(&mut self, imag: bool, expr: Expr, span: Span) -> Result<CheckedOptVal> {
        let which = if imag { "__imag__" } else { "__real__" };
        match self.check_operand(expr)? {
            Operand::Complex(c) => {
                let real = complex_real_sty(&c.ty);
                let const_val = if real.int().is_some()
                    && let Some((re, im)) = ice_complex(&c.expr)
                {
                    ConstVal::Known(if imag { im } else { re })
                } else {
                    ConstVal::NotIce
                };
                let offset = if imag {
                    complex_layout(real).size / 2
                } else {
                    0
                };
                let place = Place::member(Place::agg(c.expr), offset);
                let val = ValExpr::load(place, real, span);
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    real_ctype(real),
                    const_val,
                )))
            }
            Operand::Real(v) if !v.is_arithmetic() => Err(span.into_error(anyhow!(
                "wrong type argument to `{which}` (have `{}`)",
                v.to_ctype()
            ))),
            Operand::Real(v) if !imag => Ok(CheckedOptVal::Val(CheckedVal {
                val: ValExpr::with_span(v.val, span),
                ..v
            })),
            Operand::Real(v) => {
                let ty = v.to_ctype().without_top_quals();
                let zero = match v.scalar_ty() {
                    ScalarTy::Int(i) => ValExpr::int_lit(0, i, span.clone()),
                    real => zero_of(real, &span),
                };
                let lhs = VoidExpr::discard(v.val, span.clone());
                let val = ValExpr::comma(lhs, zero, span);
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    ty,
                    ConstVal::NotIce,
                )))
            }
        }
    }

    /// Check an expression evaluated strictly for its side effects (N3220 6.3.2.2).
    // Warn on a call to a `nodiscard`/`warn_unused_result` function
    // whose result is discarded here (a statement, a comma operand):
    // casts to void do not recurse, so `(void)f()` stays silent.
    fn check_discarded_nodiscard(&mut self, expr: &Expr) {
        if self.nodiscard_suppress > 0 {
            return;
        }
        match &expr.kind {
            ExprKind::Call { callee, .. } => {
                let name_id = match &callee.kind {
                    ExprKind::Ident { name } => Some((name.clone(), name.as_str())),
                    ExprKind::AddrOf { expr: inner } => match &inner.kind {
                        ExprKind::Ident { name } => Some((name.clone(), name.as_str())),
                        _ => None,
                    },
                    _ => None,
                };
                let hit = name_id.and_then(|(owned, name)| match self.scopes.lookup(name) {
                    Some(ScopeEntry::Func { id, .. }) => self.info.funcs()[*id]
                        .nodiscard
                        .as_ref()
                        .map(|(a, msg)| (owned, *a, msg.clone())),
                    _ => None,
                });
                if let Some((name, attr, msg)) = hit {
                    let suffix = match msg {
                        Some(msg) => format!(": {msg}"),
                        None => String::new(),
                    };
                    self.warn(
                        expr.span.clone(),
                        format!(
                            "ignoring return value of `{name}`, declared with attribute `{attr}`{suffix}"
                        ),
                    );
                }
            }
            ExprKind::Comma { rhs, .. } => self.check_discarded_nodiscard(rhs),
            _ => {}
        }
    }

    fn check_void(&mut self, expr: Expr) -> Result<CheckedVoid> {
        self.check_discarded_nodiscard(&expr);
        match self.check_maybe_void(expr)? {
            CheckedOptVal::Void(v) => Ok(v),
            CheckedOptVal::Agg(a) => {
                let span = a.expr.span.clone();
                Ok(CheckedVoid {
                    expr: VoidExpr::discard_agg(a.expr, span),
                    const_void: ConstVoid::NotIce,
                })
            }
            CheckedOptVal::Val(v) => {
                let const_void = if v.const_val.is_ice_syntax() {
                    ConstVoid::Valid
                } else {
                    ConstVoid::NotIce
                };
                let span = v.span().clone();
                Ok(CheckedVoid { expr: VoidExpr::discard(v.val, span), const_void })
            }
        }
    }

    /// Check an expression that must designate an lvalue (N3220 6.3.2.1): the
    /// operand of `&`, `=`, `op=`, or `++`/`--`. Does not perform lvalue
    /// conversion or array decay. Function designators are not lvalues
    /// (6.3.2.1p1), though `&` accepts them (6.5.4.2p1).
    fn check_place(
        &mut self,
        expr: Expr,
        non_lvalue_msg: &str,
        outer_span: &Span,
        allow_func: bool,
    ) -> Result<CheckedPlace> {
        let expr = self.resolve_selection(expr)?;
        let span = expr.span;
        let target = match expr.kind {
            ExprKind::Ident { name } => match self.scopes.lookup(&name) {
                Some(ScopeEntry::Func { .. }) if !allow_func => {
                    return Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}")));
                }
                Some(ScopeEntry::Enum { .. }) => {
                    return Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}")));
                }
                _ => self.check_ident(&name, span)?,
            },
            ExprKind::Deref { expr: inner } => {
                match self.check_vector_subscript_place((*inner).clone(), span.clone())? {
                    Some(place) => place,
                    None => self.check_deref(*inner, span)?,
                }
            }
            ExprKind::Member { expr: inner, name, arrow } => {
                let place = self.check_member(*inner, &name, arrow, span)?;
                if !place.lvalue {
                    return Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}")));
                }
                place
            }
            ExprKind::StrLit { value, enc } => self.string_literal(value, enc, span),
            ExprKind::CompoundLit(ty, storage, init) => {
                self.check_compound_place(ty, storage, *init, span)?
            }
            ExprKind::Part { imag, expr: inner } => {
                self.check_part_place(imag, *inner, span, non_lvalue_msg, outer_span)?
            }
            // a statement expression is an lvalue when its tail is one
            // (gcc): check the leading statements, then place the tail
            ExprKind::StmtExpr { stmts } => {
                self.check_stmt_expr_place(stmts, span, non_lvalue_msg, outer_span, allow_func)?
            }
            _ => return Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}"))),
        };
        if !allow_func && matches!(target.ty, PlaceTy::Func(_)) {
            return Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}")));
        }
        let mut target = target;
        target.place.set_volatile(target.ty.volatile());
        target.place.set_atomic(target.ty.atomic());
        Ok(target)
    }

    // `v[i]` on a vector (GNU): an element place, stepped from the
    // vector's address the way pointer arithmetic steps an array.
    // `None` when the base is not a vector (the ordinary deref path).
    fn check_vector_subscript_place(
        &mut self,
        inner: Expr,
        span: Span,
    ) -> Result<Option<CheckedPlace>> {
        let ExprKind::Binary { op, lhs, rhs } = &inner.kind else {
            return Ok(None);
        };
        if !matches!(op, BinOp::Add | BinOp::Sub) {
            return Ok(None);
        }
        let is_vector = |this: &mut Self, e: &Expr| {
            this.generic_ctrl_ty(e.clone())
                .ok()
                .and_then(|r| r.ok())
                .is_some_and(|t| t.is_vector())
        };
        let (vec_expr, idx_expr, subtract) = if is_vector(self, lhs) {
            ((**lhs).clone(), (**rhs).clone(), matches!(op, BinOp::Sub))
        } else if matches!(op, BinOp::Add) && is_vector(self, rhs) {
            ((**rhs).clone(), (**lhs).clone(), false)
        } else {
            return Ok(None);
        };
        // The vector base as a place (an rvalue vector rides a synthetic
        // aggregate place, like a member of one).
        let (base_place, prelude, vec_ty) = match self.check_place(
            vec_expr.clone(),
            "subscripted value is not a vector",
            &span,
            false,
        ) {
            Ok(mut place) => {
                let ty = match &place.ty {
                    PlaceTy::Scalar(t)
                    | PlaceTy::Record(t)
                    | PlaceTy::Complex(t)
                    | PlaceTy::Array(t)
                    | PlaceTy::Vector(t) => t.clone(),
                    PlaceTy::Func(sig) => CType::Func(Box::new(sig.clone())),
                    PlaceTy::Void => CType::Void,
                };
                (place.place.clone(), std::mem::take(&mut place.prelude), ty)
            }
            Err(_) => match self.check_maybe_void(vec_expr)? {
                CheckedOptVal::Agg(a) if a.ty.is_vector() => {
                    let ty = a.ty.clone();
                    (Place::agg(a.expr), Vec::new(), ty)
                }
                _ => return Ok(None),
            },
        };
        let (elem, _) = vec_ty.vector().expect("checked vector base");
        let elem = elem.clone();
        let idx_span = idx_expr.span.clone();
        let index = self.check_val(idx_expr)?;
        if index.scalar_ty().int().is_none() {
            return Err(idx_span.into_error(anyhow!("array subscript is not an integer")));
        }
        let (index, elem_size) = self.ptr_stride(&elem, index.val, &span)?;
        let addr = wrap_val(prelude, ValExpr::addr_of(base_place, span.clone()), &span);
        let dir = if subtract {
            PtrStepDir::Sub
        } else {
            PtrStepDir::Add
        };
        let stepped = ValExpr::ptr_step(addr, index, dir, elem_size, false, span.clone());
        Ok(Some(CheckedPlace {
            place: Place::deref(stepped),
            ty: PlaceTy::from_pointee(elem),
            span,
            prelude: Vec::new(),
            register: false,
            lvalue: true,
        }))
    }

    // `s.name` / `p->name` (N3220 6.5.3.4): the member of a structure or
    // union designated by an lvalue, a non-lvalue, or a pointer, qualified
    // by the qualifiers of the record it is accessed through (p3, p4).
    fn check_member(
        &mut self,
        base: Expr,
        name: &str,
        arrow: bool,
        span: Span,
    ) -> Result<CheckedPlace> {
        self.check_member_with_align(base, name, arrow, span)
            .map(|(place, _)| place)
    }

    fn check_member_with_align(
        &mut self,
        base: Expr,
        name: &str,
        arrow: bool,
        span: Span,
    ) -> Result<(CheckedPlace, Option<u64>)> {
        let not_record = |ty: &dyn std::fmt::Display| {
            span.clone().into_error(anyhow!(
                "request for member `{name}` in something not a structure or union (have `{ty}`)"
            ))
        };
        let base = if arrow {
            let ptr = match self.check_maybe_void(base)? {
                CheckedOptVal::Val(v) => v,
                other => {
                    return Err(span.clone().into_error(anyhow!(
                        "invalid type argument of `->` (have `{}`)",
                        opt_ctype(&other)
                    )));
                }
            };
            let ty = ptr.to_ctype();
            match ptr.into_ptr() {
                Ok((_, pointee)) if pointee.is_atomic() && pointee.record().is_some() => {
                    return Err(span.into_error(anyhow!(
                        "cannot access member `{name}` of atomic type `{pointee}`"
                    )));
                }
                Ok((val, pointee))
                    if pointee.record().is_some() || *pointee.unqual_top() == CType::VaListTag =>
                {
                    CheckedPlace {
                        place: Place::deref(val),
                        ty: PlaceTy::Record(pointee),
                        span: span.clone(),
                        prelude: Vec::new(),
                        register: false,
                        lvalue: true,
                    }
                }
                _ => {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("invalid type argument of `->` (have `{ty}`)")));
                }
            }
        } else {
            let base = self.resolve_selection(base)?;
            let base_span = base.span.clone();
            match base.kind {
                ExprKind::Ident { .. }
                | ExprKind::Deref { .. }
                | ExprKind::CompoundLit(..)
                | ExprKind::StmtExpr { .. } => self.check_place(
                    base,
                    "request for member in something not a structure or union",
                    &base_span,
                    false,
                )?,
                ExprKind::Member { expr, name, arrow } => {
                    self.check_member(*expr, &name, arrow, base_span)?
                }
                kind => match self.check_maybe_void(Expr { kind, span: base_span.clone() })? {
                    CheckedOptVal::Agg(a) if a.ty.record().is_some() => CheckedPlace {
                        place: Place::agg(a.expr),
                        ty: PlaceTy::Record(a.ty),
                        span: base_span,
                        prelude: Vec::new(),
                        register: false,
                        lvalue: false,
                    },
                    other => return Err(not_record(&opt_ctype(&other))),
                },
            }
        };
        let PlaceTy::Record(rty) = &base.ty else {
            return Err(not_record(&base.ty.into_ctype()));
        };
        if rty.is_atomic() {
            return Err(span.into_error(anyhow!(
                "cannot access member `{name}` of atomic type `{rty}`"
            )));
        }
        // a `__va_list_tag` place has no record definition; its four
        // fields are the builtin tag layout (24 bytes, psABI \u00a73.2.3)
        if *rty.unqual_top() == CType::VaListTag {
            let (mty, offset) = match name {
                "gp_offset" => (CType::Int(IntTy::UInt), 0),
                "fp_offset" => (CType::Int(IntTy::UInt), 4),
                "overflow_arg_area" => (CType::Ptr(Box::new(CType::Void)), 8),
                "reg_save_area" => (CType::Ptr(Box::new(CType::Void)), 16),
                _ => {
                    return Err(span.into_error(anyhow!("`{rty}` has no member named `{name}`")));
                }
            };
            let mty = mty.add_quals(rty.quals());
            let place = if self.optimize {
                Place::sized_member(base.place, offset, mty.layout().map(|l| l.size))
            } else {
                Place::member(base.place, offset)
            };
            return Ok((
                CheckedPlace {
                    place,
                    ty: PlaceTy::from_object(&mty),
                    span,
                    prelude: base.prelude,
                    register: base.register,
                    lvalue: base.lvalue,
                },
                None,
            ));
        }
        let record = rty.record().expect("a record place has record type");
        if record.0.def().is_none() {
            return Err(span.into_error(anyhow!("invalid use of incomplete type `{rty}`")));
        }
        let Some(found) = record.0.member(name) else {
            return Err(span.into_error(anyhow!("`{rty}` has no member named `{name}`")));
        };
        let mty = found.ty.add_quals(rty.quals());
        let place = match found.bits {
            Some(bits) => Place::bit_field(base.place, found.offset, bits),
            None if self.optimize => {
                Place::sized_member(base.place, found.offset, mty.layout().map(|l| l.size))
            }
            None => Place::member(base.place, found.offset),
        };
        Ok((
            CheckedPlace {
                place,
                ty: PlaceTy::from_object(&mty),
                span,
                prelude: base.prelude,
                register: base.register,
                lvalue: base.lvalue,
            },
            found.align,
        ))
    }

    // The predefined identifiers of 6.4.2.2p2 (and gcc's `__FUNCTION__` /
    // `__PRETTY_FUNCTION__`, which name the same string in C): inside a
    // function body each behaves as a `static const char name[]` holding
    // the function's name, declared at the body's start. Returns the
    // owning function, the contents, and that array's type; outside a
    // function body gcc diagnoses the use, and so does this.
    fn func_name_ty(&self, ident: &str, span: &Span) -> Result<Option<(FuncId, String, CType)>> {
        if !matches!(ident, "__func__" | "__FUNCTION__" | "__PRETTY_FUNCTION__") {
            return Ok(None);
        }
        let Some((func, _)) = self.current_func else {
            return Err(span.clone().into_error(anyhow!(
                "`{ident}` is not defined outside of function scope"
            )));
        };
        let contents = self.info.funcs()[func].name().to_owned();
        let ty = CType::Array(
            Box::new(CType::qualified(Quals::CONST, CType::Int(IntTy::Char))),
            Some(contents.len() as u64 + 1),
        );
        Ok(Some((func, contents, ty)))
    }

    fn func_name_place(&mut self, ident: &str, span: Span) -> Result<Option<CheckedPlace>> {
        let spelling: &'static str = match ident {
            "__func__" => "__func__",
            "__FUNCTION__" => "__FUNCTION__",
            "__PRETTY_FUNCTION__" => "__PRETTY_FUNCTION__",
            _ => return Ok(None),
        };
        let Some((func, contents, ty)) = self.func_name_ty(ident, &span)? else {
            return Ok(None);
        };
        // An unevaluated use (`sizeof`, a `_Generic` controlling
        // expression) needs only the type: the placeholder place is
        // confined to discarded expressions, exactly like a prototype
        // parameter's below, so no string is emitted for it. A constancy
        // probe needs the actual object's identity.
        if self.unevaluated && !self.checking_constant_p {
            return Ok(Some(CheckedPlace {
                place: Place::deref(ValExpr::convert(
                    ValExpr::int_lit(0, IntTy::Int, span.clone()),
                    ScalarTy::Ptr,
                    span.clone(),
                )),
                ty: PlaceTy::from_object(&ty),
                span,
                prelude: Vec::new(),
                register: false,
                lvalue: true,
            }));
        }
        // One object per (function, spelling), and never pooled with an
        // identical string literal: gcc keeps `__func__` distinct from
        // `"main"` even where their contents agree.
        let id = match self.func_name_strs.get(&(func, spelling)) {
            Some(id) => *id,
            None => {
                let symbol = format!(".Lstr.{}", self.info.statics().next_id().index());
                let id = self.info.insert_static(
                    None,
                    symbol,
                    Linkage::Internal,
                    true,
                    false,
                    false,
                    span.clone(),
                );
                self.deferred_symbols.push((id, ".Lfunc".to_owned()));
                self.info.set_static_layout(id, ty.layout(), true);
                let mut bytes = contents.into_bytes();
                bytes.push(0);
                self.info
                    .define_static(id, GlobalInit::bytes(bytes, Vec::new()));
                self.func_name_strs.insert((func, spelling), id);
                id
            }
        };
        Ok(Some(CheckedPlace {
            place: Place::static_(id),
            ty: PlaceTy::from_object(&ty),
            span,
            prelude: Vec::new(),
            register: false,
            lvalue: true,
        }))
    }

    fn check_ident(&mut self, ident: &str, span: Span) -> Result<CheckedPlace> {
        if let Some(place) = self.func_name_place(ident, span.clone())? {
            return Ok(place);
        }
        let Some(entry) = self.scopes.lookup(ident).cloned() else {
            return Err(span.into_error(anyhow!("use of undeclared identifier `{ident}`")));
        };
        let deprecated = match &entry {
            ScopeEntry::Func { id, .. } => self.info.funcs()[*id].deprecated().cloned(),
            ScopeEntry::Obj(obj) => self.deprecated_objs.get(obj).cloned(),
            ScopeEntry::Static { id, .. } => self.deprecated_statics.get(id).cloned(),
            _ => None,
        };
        if let Some(msg) = &deprecated {
            self.warn_deprecated(span.clone(), ident, msg);
        }
        match entry {
            ScopeEntry::Typedef(_) => {
                Err(span.into_error(anyhow!("`{ident}` is a typedef name, not an object")))
            }
            ScopeEntry::Enum { .. } => {
                Err(span.into_error(anyhow!("enumerator `{ident}` is not an lvalue")))
            }
            ScopeEntry::AutoSelf => Err(span.into_error(anyhow!(
                "cannot use `auto` object `{ident}` in its own initializer"
            ))),

            // A designator's place is the dereferenced address of the
            // function, so `&f`, `*f`, and decay need no case of their own.
            ScopeEntry::Func { id, ref ty } => {
                Ok(CheckedPlace {
                    place: Place::deref(ValExpr::func_addr(id, span.clone())),
                    ty: PlaceTy::Func(ty.func_ty()),
                    span,
                    prelude: Vec::new(),
                    register: false,
                    // a function designator is not an lvalue (6.3.2.1p1)
                    lvalue: false,
                })
            }
            ScopeEntry::Obj(obj_id) => {
                let ty = PlaceTy::from_object(&self.qual_objs[&obj_id]);
                let register = self.register_objs.contains(&obj_id);
                Ok(CheckedPlace {
                    place: Place::local(obj_id),
                    ty,
                    span,
                    prelude: Vec::new(),
                    register,
                    lvalue: true,
                })
            }
            ScopeEntry::Static { id, ref ty } => Ok(CheckedPlace {
                place: Place::static_(id),
                ty: PlaceTy::from_object(ty),
                span,
                prelude: Vec::new(),
                register: false,
                lvalue: true,
            }),
            ScopeEntry::ProtoParam(decl_id) => {
                assert!(
                    self.unevaluated,
                    "prototype parameters are out of scope in function bodies"
                );
                let register = self.register_decls.contains(&decl_id);
                Ok(CheckedPlace {
                    // This placeholder is confined to discarded expressions.
                    place: Place::deref(ValExpr::convert(
                        ValExpr::int_lit(0, IntTy::Int, span.clone()),
                        ScalarTy::Ptr,
                        span.clone(),
                    )),
                    ty: PlaceTy::from_object(&self.qual_decls[&decl_id]),
                    span,
                    prelude: Vec::new(),
                    register,
                    lvalue: true,
                })
            }
        }
    }

    // A string literal is an lvalue designating a static array of its element
    // type holding its encoded code units and a null terminator (N3220 6.4.5p6):
    // one read-only object per distinct (encoding, contents) in the TU.
    fn string_literal(&mut self, mut value: Vec<u8>, enc: StrEnc, span: Span) -> CheckedPlace {
        let ty = string_literal_type(&value, enc, self.mode);
        value.resize(value.len() + enc.unit_bytes(), 0);
        let key = (enc, value);
        let id = match self.string_literals.get(&key) {
            Some(id) => *id,
            None => {
                let symbol = format!(".Lstr.{}", self.info.statics().next_id().index());
                let id = self.info.insert_static(
                    None,
                    symbol,
                    Linkage::Internal,
                    true,
                    false,
                    false,
                    span.clone(),
                );
                self.deferred_symbols.push((id, ".Lstr".to_owned()));
                self.info.static_mut(id).mark_string_literal();
                self.info.set_static_layout(id, ty.layout(), true);
                self.info
                    .define_static(id, GlobalInit::bytes(key.1.clone(), Vec::new()));
                self.string_literals.insert(key, id);
                id
            }
        };
        CheckedPlace {
            place: Place::static_(id),
            ty: PlaceTy::from_object(&ty),
            span,
            prelude: Vec::new(),
            register: false,
            lvalue: true,
        }
    }

    fn builtin_source_string(&mut self, value: Vec<u8>, span: &Span) -> CheckedOptVal {
        let literal = self.string_literal(value, StrEnc::Plain, span.clone());
        let ptr = ValExpr::array_decay(literal.place, span.clone());
        let char_const = CType::qualified(Quals::CONST, CType::Int(IntTy::Char));
        CheckedOptVal::Val(CheckedVal::ptr(ptr, char_const, false))
    }

    // A compound literal (N3220 6.5.2.5): resolve its type name in the
    // enclosing scope, then build the designated object.
    fn check_compound_place(
        &mut self,
        parsed: ParsedType,
        storage: StorageSpecs,
        init: Initializer,
        span: Span,
    ) -> Result<CheckedPlace> {
        let (ty, bounds) = self.resolve_type_name(parsed, &span)?;
        if ty.is_runtime_array() {
            return Err(span.into_error(anyhow!(
                "compound literal has variable length array type `{ty}`"
            )));
        }
        let mut place = self.compound_place(ty, storage, init, &span)?;
        if !bounds.is_empty() {
            let mut prelude = vec![checked::Stmt::decls(bounds, span)];
            prelude.append(&mut place.prelude);
            place.prelude = prelude;
        }
        Ok(place)
    }

    /// Validate a compound literal's storage-class specifiers (C23 6.5.2.5)
    /// and return `(static_storage, thread_local, register)` for the literal
    /// object itself.
    fn compound_literal_storage(
        &self,
        storage: StorageSpecs,
        span: &Span,
    ) -> Result<(bool, bool, bool)> {
        if storage == StorageSpecs::default() {
            return Ok((self.current_func.is_none(), false, false));
        }
        if storage.constexpr && storage.thread_local {
            return Err(span.clone().into_error(anyhow!(
                "`constexpr` cannot be combined with `_Thread_local`"
            )));
        }
        if storage.class == Some(StorageClass::Register) {
            if self.mode.std < Std::C23 {
                return Err(span
                    .clone()
                    .into_error(anyhow!("`register` compound literal requires C23")));
            }
            if self.current_func.is_none() {
                return Err(span.clone().into_error(anyhow!(
                    "`register` storage class is not allowed at file scope"
                )));
            }
            return Ok((false, false, true));
        }
        if storage.constexpr {
            if self.mode.std < Std::C23 {
                return Err(span
                    .clone()
                    .into_error(anyhow!("`constexpr` compound literals require C23")));
            }
            return Ok((true, false, false));
        }
        if storage.class.is_none() && storage.thread_local && self.current_func.is_some() {
            // `_Thread_local` alone cannot override the implicit `auto` of
            // a block-scope literal, as gcc diagnoses it
            Err(span.clone().into_error(anyhow!(
                "compound literal implicitly auto and declared `_Thread_local`"
            )))
        } else if self.mode.std < Std::C23
            && !(self.mode.gnu && storage.class == Some(StorageClass::Static))
        {
            // GNU modes accept `static` (and `static _Thread_local`)
            // compound literals before C23, as gcc does
            let what = match storage.class {
                Some(class) => class.name(),
                None => "thread_local",
            };
            Err(span
                .clone()
                .into_error(anyhow!("`{what}` compound literal requires C23")))
        } else {
            match storage.class {
                Some(StorageClass::Static) | None => Ok((true, storage.thread_local, false)),
                Some(class) => Err(span.clone().into_error(anyhow!(
                    "storage class `{}` is not allowed on a compound literal",
                    class.name()
                ))),
            }
        }
    }

    // Build a compound literal's object from its resolved type and braced
    // initializer: automatic storage inside a function body, static
    // storage outside one (6.5.2.5p6), or as a C23 storage-class specifier
    // dictates. The initializer flattens exactly as an object's does, an
    // unknown array bound completed by its element count (6.7.10p25).
    fn compound_place(
        &mut self,
        ty: CType,
        storage: StorageSpecs,
        init: Initializer,
        span: &Span,
    ) -> Result<CheckedPlace> {
        let (static_storage, thread_local, register) =
            self.compound_literal_storage(storage, span)?;
        let ty = if storage.constexpr {
            CType::qualified(Quals::CONST, ty)
        } else {
            ty
        };
        match ty.unatomic() {
            CType::Void => {
                return Err(span
                    .clone()
                    .into_error(anyhow!("compound literal of `void` type")));
            }
            CType::Func(_) => {
                return Err(span
                    .clone()
                    .into_error(anyhow!("compound literal of function type `{ty}`")));
            }
            CType::Record(_) | CType::Enum(_) if ty.layout().is_none() => {
                return Err(span
                    .clone()
                    .into_error(anyhow!("compound literal of incomplete type `{ty}`")));
            }
            CType::Array(elem, _) if elem.layout().is_none() => {
                return Err(span
                    .clone()
                    .into_error(anyhow!("compound literal of incomplete type `{ty}`")));
            }
            _ => {}
        }
        if !supported_object(&ty) {
            return Err(span.clone().into_error(anyhow!(
                "compound literal of type `{ty}` is not yet supported (TBD)"
            )));
        }
        let Initializer::List { items, span: init_span } = init else {
            return Err(span
                .clone()
                .into_error(anyhow!("compound literal requires an initializer list")));
        };
        let mut stores = Vec::new();
        let next_static = if static_storage {
            StaticInit::Braced
        } else {
            StaticInit::None
        };
        let previous = std::mem::replace(&mut self.static_init, next_static);
        let ty = (|| -> Result<CType> {
            match ty.unqual_top().clone() {
                CType::Array(elem, None) => {
                    let count = self.init_braced(&ty, 0, items, &init_span, &mut stores)?;
                    if count == 0 {
                        self.warn_pedantic(
                            span.clone(),
                            "zero or negative size array `compound literal`",
                        );
                    }
                    Ok(CType::qualified(
                        ty.quals(),
                        CType::Array(elem, Some(count)),
                    ))
                }
                _ => {
                    self.init_braced(&ty, 0, items, &init_span, &mut stores)?;
                    Ok(ty)
                }
            }
        })();
        self.static_init = previous;
        let ty = ty?;
        if static_storage {
            let layout = ty.layout().expect("compound literal type is complete");
            let symbol = format!(".Lcl.{}", self.info.statics().next_id().index());
            let id = self.info.insert_static(
                None,
                symbol,
                Linkage::Internal,
                is_readonly(&ty),
                thread_local,
                false,
                span.clone(),
            );
            self.deferred_symbols.push((id, ".Lcl".to_owned()));
            let array = matches!(ty.unqual_top(), CType::Array(..));
            self.info.set_static_layout(id, Some(layout), array);
            let statics = self.info.statics();
            let image = static_image(layout.size, stores, statics, span)?;
            self.info.define_static(id, image);
            return Ok(CheckedPlace {
                place: Place::static_(id),
                ty: PlaceTy::from_object(&ty),
                span: span.clone(),
                prelude: Vec::new(),
                register: false,
                lvalue: true,
            });
        }
        let Some((func, _)) = self.current_func.clone() else {
            return Err(span
                .clone()
                .into_error(anyhow!("automatic compound literal outside a function")));
        };
        let (qual_ty, obj_ty) = self.resolve_complete_object(ty, "compound literal", span)?;
        let obj = self
            .info
            .insert_local(func, String::new(), obj_ty.clone(), span.clone());
        let align = qual_ty.explicit_align();
        if let Some(a) = align {
            self.local_aligns.insert(obj, a);
        }
        self.qual_objs.insert(obj, qual_ty.clone());
        let decl = match obj_ty {
            ObjectTy::Scalar(scalar) => {
                let mut rest = stores.into_iter();
                let value = match rest.next() {
                    Some((_, InitValue::Scalar(value))) => value,
                    _ => unreachable!("a scalar compound literal takes one scalar store"),
                };
                LocalDecl::scalar(obj, scalar.scalar_ty(), Some(value), span.clone())
            }
            ObjectTy::Array { layout, .. } | ObjectTy::Vector { layout, .. } => {
                LocalDecl::array(obj, layout, Some(stores), span.clone())
            }
            ObjectTy::Record { layout, .. } => {
                LocalDecl::record(obj, layout, Some(stores), span.clone())
            }
            ObjectTy::RuntimeArray(_) => unreachable!("rejected as variably modified"),
        }
        .with_align(align)
        .with_volatile(is_volatile_object(&qual_ty));
        Ok(CheckedPlace {
            place: Place::local(obj),
            ty: PlaceTy::from_object(&qual_ty),
            span: span.clone(),
            prelude: vec![checked::Stmt::decls(vec![decl], span.clone())],
            register,
            lvalue: true,
        })
    }

    fn check_deref(&mut self, inner: Expr, span: Span) -> Result<CheckedPlace> {
        // `*a` on an array is `*&a[0]`: the operand has decayed
        let ptr = self.check_val(inner)?;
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
                place: Place::deref(ptr_val),
                ty: PlaceTy::from_pointee(pointee),
                span,
                prelude: Vec::new(),
                register: false,
                lvalue: true,
            }),
            Err(other) => Err(span.into_error(anyhow!(
                "invalid type argument of unary `*` (have `{other}`)"
            ))),
        }
    }

    /// Check an expression that may yield either a scalar value or `void`
    /// (N3220 6.3.2.2). Lvalues undergo explicit lvalue conversion or array
    /// decay (6.3.2.1p2–p3) in one place here.
    fn check_maybe_void(&mut self, expr: Expr) -> Result<CheckedOptVal> {
        let expr = self.resolve_selection(expr)?;
        let span = expr.span;
        match expr.kind {
            ExprKind::Nullptr => {
                let val = ValExpr::convert(
                    ValExpr::int_lit(0, IntTy::Int, span.clone()),
                    ScalarTy::Ptr,
                    span,
                );
                Ok(CheckedOptVal::Val(CheckedVal::nullptr(val)))
            }
            ExprKind::LabelAddr { name, id: occ } => {
                let Some((func, _)) = self.current_func else {
                    return Err(span
                        .into_error(anyhow!("label `{name}` referenced outside of any function")));
                };
                let Some(id) = self
                    .label_resolution(occ)
                    .or_else(|| self.labels.get(&name).copied())
                else {
                    return Err(span.into_error(anyhow!("use of undeclared label `{name}`")));
                };
                if !self.unevaluated {
                    self.info.mark_label_addr_taken(id);
                }
                let val = ValExpr::label_addr(func, id, span);
                Ok(CheckedOptVal::Val(CheckedVal::ptr(val, CType::Void, false)))
            }
            ExprKind::IntLit { value, ty } => {
                let v = i128::from(value);
                Ok(CheckedOptVal::Val(CheckedVal::int(
                    ValExpr::int_lit(v, ty, span),
                    ConstVal::Known(v),
                )))
            }
            // A floating constant is no integer constant expression on its own
            // (6.6p6); `check_cast` folds the one form that is.
            ExprKind::FloatLit { value, ty } => {
                let val = ValExpr::float_lit(value, scalar_ty_of(&ty), span);
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    ty,
                    ConstVal::NotIce,
                )))
            }
            ExprKind::Float128Lit { bits } => {
                let val = ValExpr::float128_lit(bits, span);
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    CType::Float128,
                    ConstVal::NotIce,
                )))
            }
            ExprKind::Float16Lit { bits } => {
                let val = ValExpr::float16_lit(bits, span);
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    CType::Float16,
                    ConstVal::NotIce,
                )))
            }
            ExprKind::Ident { name } => {
                // A library builtin used as a value designates the plain
                // function it lowers to (unless the name is declared)
                if self.scopes.lookup(&name).is_none()
                    && let Some((plain, qsig)) = Self::library_builtin(&name)
                {
                    let (id, visible) = self.builtin_func_id(plain, &qsig, &span);
                    let place = CheckedPlace {
                        place: Place::deref(ValExpr::func_addr(id, span.clone())),
                        ty: PlaceTy::Func(visible.func_ty()),
                        span: span.clone(),
                        prelude: Vec::new(),
                        register: false,
                        lvalue: false,
                    };
                    return rvalue_conversion(place);
                }
                let enum_deprecated = match self.scopes.lookup(&name) {
                    Some(ScopeEntry::Enum { deprecated, .. }) => deprecated.clone(),
                    _ => None,
                };
                if let Some(msg) = &enum_deprecated {
                    self.warn_deprecated(span.clone(), &name, msg);
                }
                // A `constexpr` object's use folds to its constant value
                // in every rvalue context (loads through the place path
                // are unaffected: `&cx` and assignments still see it).
                let cx_const = match self.scopes.lookup(&name) {
                    Some(ScopeEntry::Obj(id)) => self.constexpr_objs.get(id).copied(),
                    Some(ScopeEntry::Static { id, .. }) => self.constexpr_statics.get(id).copied(),
                    _ => None,
                };
                if let Some(cx) = cx_const {
                    return Ok(CheckedOptVal::Val(match cx {
                        CxConst::Int(v, ty) => {
                            let v = if ty == IntTy::Bool {
                                i128::from(v != 0)
                            } else {
                                ty.wrap_const(v)
                            };
                            CheckedVal::int(ValExpr::int_lit(v, ty, span), ConstVal::Known(v))
                        }
                        CxConst::Null => CheckedVal::nullptr(ValExpr::convert(
                            ValExpr::int_lit(0, IntTy::Int, span.clone()),
                            ScalarTy::Ptr,
                            span,
                        )),
                    }));
                }
                match self.scopes.lookup(&name) {
                    // An enumerator designates a constant, never storage: its
                    // value is a literal of its (settled) integer type.
                    Some(ScopeEntry::Enum { value, ty, deprecated: _ }) => {
                        let (value, ty) = (*value, *ty);
                        let v = ty.wrap_const(value);
                        Ok(CheckedOptVal::Val(CheckedVal::int(
                            ValExpr::int_lit(v, ty, span),
                            ConstVal::Known(v),
                        )))
                    }
                    _ => Ok(rvalue_conversion(self.check_ident(&name, span)?)?),
                }
            }
            ExprKind::StrLit { value, enc } => {
                Ok(rvalue_conversion(self.string_literal(value, enc, span))?)
            }
            ExprKind::LongDoubleLit { value, ty } => {
                let val = if ty == CType::Float64x {
                    ValExpr::f64x_lit(value, span)
                } else {
                    ValExpr::long_double_lit(value, span)
                };
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    ty.clone(),
                    ConstVal::NotIce,
                )))
            }
            // `0 + real·i`, of the complex type of `real`'s type
            ExprKind::Imaginary { real, extension } => {
                if !extension {
                    self.warn_pedantic(span.clone(), "imaginary constants are a GNU extension");
                }
                let im = self.check_val(*real)?;
                let real = im.scalar_ty();
                let re = zero_of(real, &span);
                let make = ComplexKind::Make { re, im: im.val };
                let expr = AggExpr::complex(make, real, span);
                Ok(CheckedOptVal::Agg(CheckedAgg {
                    expr,
                    ty: complex_of(real),
                }))
            }
            ExprKind::Part { imag, expr: inner } => self.check_part(imag, *inner, span),
            ExprKind::Deref { expr: inner } => {
                match self.check_vector_subscript_place((*inner).clone(), span.clone())? {
                    Some(place) => Ok(rvalue_conversion(place)?),
                    None => Ok(rvalue_conversion(self.check_deref(*inner, span)?)?),
                }
            }
            ExprKind::AddrOf { expr: inner } => {
                // `&` needs an lvalue or function designator (6.5.4.2p1). `&*p`
                // cancels without an access (p3); an array operand keeps its type.
                let mut target =
                    self.check_place(*inner, "lvalue required as unary `&` operand", &span, true)?;
                if target.register {
                    return Err(
                        span.into_error(anyhow!("address of a `register` object requested"))
                    );
                }
                if target.place.bits().is_some() {
                    return Err(span.into_error(anyhow!("cannot take the address of a bit-field")));
                }
                // `&f` is the pointer a designator decays to anyway (p3)
                if matches!(target.ty, PlaceTy::Func(_)) {
                    return rvalue_conversion(CheckedPlace { span, ..target });
                }
                let pointee = target.ty.into_ctype();
                let prelude = std::mem::take(&mut target.prelude);
                let val = wrap_val(prelude, ValExpr::addr_of(target.place, span.clone()), &span);
                Ok(CheckedOptVal::Val(CheckedVal::ptr(val, pointee, false)))
            }
            ExprKind::Call { callee, args } => self.check_call(*callee, args, span),
            ExprKind::Cond { cond, then, els } => match then {
                Some(then) => {
                    let cond = self.check_test(*cond)?;
                    let truth = cond.const_val.truth();
                    let then =
                        self.with_dead(truth == Some(false), |this| this.check_maybe_void(*then))?;
                    let els =
                        self.with_dead(truth == Some(true), |this| this.check_maybe_void(*els))?;
                    self.check_cond(cond.val, cond.const_val, then, els, span)
                }
                None => self.check_omitted_cond(*cond, *els, span),
            },
            ExprKind::Comma { lhs, rhs } => {
                // `lhs` is evaluated and discarded; the result is `rhs` (6.5.17)
                let lhs = self.check_void(*lhs)?;
                match self.check_maybe_void(*rhs)? {
                    CheckedOptVal::Void(rhs) => {
                        let const_void = match (lhs.const_void, rhs.const_void) {
                            (ConstVoid::Valid, ConstVoid::Valid) => ConstVoid::Valid,
                            _ => ConstVoid::NotIce,
                        };
                        Ok(CheckedOptVal::Void(CheckedVoid {
                            expr: VoidExpr::comma(lhs.expr, rhs.expr, span),
                            const_void,
                        }))
                    }
                    CheckedOptVal::Val(rhs) => {
                        let const_val = ConstVal::comma(lhs.const_void, rhs.const_val);
                        let ptr = rhs.ptr;
                        let quals = rhs.quals;
                        let bit_field = rhs.bit_field;
                        let val = ValExpr::comma(lhs.expr, rhs.val, span);
                        Ok(CheckedOptVal::Val(CheckedVal {
                            val,
                            ptr,
                            quals,
                            const_val,
                            bit_field,
                        }))
                    }
                    CheckedOptVal::Agg(rhs) => Ok(CheckedOptVal::Agg(CheckedAgg {
                        expr: AggExpr::comma(lhs.expr, rhs.expr, span),
                        ty: rhs.ty,
                    })),
                }
            }
            ExprKind::Member { expr: inner, name, arrow } => Ok(rvalue_conversion(
                self.check_member(*inner, &name, arrow, span)?,
            )?),
            ExprKind::Offsetof { ty, path } => self.check_offsetof(ty, path, span),
            ExprKind::TypesCompatible { lhs, rhs } => {
                // gcc: 1 iff the types are compatible, ignoring top-level
                // qualifiers on each. Type names resolve as cast targets
                // do, so a variably-modified bound is accepted in block
                // scope (compared, never laid out).
                let (lhs, _) = self.resolve_type_name(lhs, &span)?;
                let rhs = self.resolve_type_name(rhs, &span)?.0;
                let compatible = lhs.without_top_quals().compatible(&rhs.without_top_quals());
                let v = i128::from(compatible);
                Ok(CheckedOptVal::Val(CheckedVal::int(
                    ValExpr::int_lit(v, IntTy::Int, span),
                    ConstVal::Known(v),
                )))
            }
            ExprKind::LocationBuiltin(_) => {
                Err(span.into_error(anyhow!("builtin must be called directly")))
            }
            ExprKind::ClassifyType(ty) => {
                let (ty, _) = self.resolve_type_name(ty, &span)?;
                Ok(classify_type(&ty, true, span))
            }
            ExprKind::ConvertVector { expr, ty } => self.check_convertvector(*expr, ty, span),
            ExprKind::Assign { lhs, rhs } => {
                let mut target =
                    self.check_place(*lhs, "left operand of `=` is not assignable", &span, false)?;
                if let PlaceTy::Record(_) | PlaceTy::Complex(_) | PlaceTy::Vector(_) = target.ty {
                    // structure assignment copies the whole object (6.5.16.1p2);
                    // a complex one stores the value converted to its type
                    let place_ty = check_modifiable(&target)?;
                    let rhs = self.check_agg(*rhs, &place_ty)?;
                    let prelude = std::mem::take(&mut target.prelude);
                    let agg = wrap_agg(
                        prelude,
                        AggExpr::assign(target.place, rhs, span.clone()),
                        &span,
                    );
                    return Ok(CheckedOptVal::Agg(CheckedAgg {
                        expr: agg,
                        ty: place_ty.unatomic().clone(),
                    }));
                }
                let rhs = self.check_operand(*rhs)?;
                let place_ty = check_modifiable(&target)?;
                let rhs = operand_as(rhs, &place_ty)?;
                let rhs = self.convert_assign_ctx(&place_ty, rhs, DiscardCtx::Assign)?;
                let bits = target.place.bits();
                let prelude = std::mem::take(&mut target.prelude);
                let val = wrap_val(
                    prelude,
                    ValExpr::assign(target.place, rhs.val, span.clone()),
                    &span,
                );
                // a bit-field yields the value it now holds, truncated
                if let Some(bits) = bits {
                    return Ok(CheckedOptVal::Val(bit_field_value(val, &place_ty, bits)));
                }
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    place_ty.unatomic().clone(),
                    ConstVal::NotIce,
                )))
            }
            ExprKind::CompoundAssign { op, lhs, rhs } => {
                self.check_compound_assign(op, *lhs, *rhs, span)
            }
            ExprKind::IncDec { pre, inc, expr: inner } => {
                self.check_inc_dec(pre, inc, *inner, span)
            }
            ExprKind::Unary { op, expr: inner } => self.check_unary(op, *inner, span),
            ExprKind::Cast { ty, expr: inner } => self.check_cast(ty, *inner, span),
            ExprKind::CompoundLit(ty, storage, init) => Ok(rvalue_conversion(
                self.check_compound_place(ty, storage, *init, span)?,
            )?),
            ExprKind::Binary { op, lhs, rhs } => self.check_binary(op, *lhs, *rhs, span),
            ExprKind::SizeofExpr { expr: inner } => self.check_sizeof_expr(*inner, span, false),
            ExprKind::AlignofExpr { expr: inner } => self.check_sizeof_expr(*inner, span, true),
            ExprKind::SizeofType { ty } => self.check_sizeof_or_alignof_type(ty, false, span),
            ExprKind::Alignof { ty } => self.check_sizeof_or_alignof_type(ty, true, span),
            ExprKind::StmtExpr { stmts } => self.check_stmt_expr(stmts, span),
            ExprKind::VaArg { ap, ty } => self.check_va_arg(*ap, ty, span),
            ExprKind::Generic { .. } => unreachable!("selection resolved above"),
        }
    }

    fn check_stmt_expr(&mut self, mut stmts: Vec<Stmt>, span: Span) -> Result<CheckedOptVal> {
        let Some((func, ret)) = self.current_func.clone() else {
            return Err(span.into_error(anyhow!(
                "statement expression is not allowed outside a function"
            )));
        };
        let tail = match stmts.last() {
            Some(s) if matches!(s.kind, StmtKind::Expr(_)) => stmts.pop(),
            _ => None,
        };
        self.cf.push(CfEntry::StmtExpr);
        let vm_depth = self.vm_live.len();
        let cleanup_depth = self.cleanup_live.len();
        let res = self.in_scope(|this| {
            let mut checked = Vec::with_capacity(stmts.len());
            let mut flow_dead = false;
            for stmt in stmts {
                if matches!(stmt.kind, StmtKind::Label { .. }) {
                    flow_dead = false;
                }
                let ends_flow = matches!(
                    stmt.kind,
                    StmtKind::Return(_)
                        | StmtKind::Break
                        | StmtKind::Continue
                        | StmtKind::Goto { .. }
                        | StmtKind::ComputedGoto(_)
                );
                checked.push(
                    this.with_dead(flow_dead, |this| this.check_stmt(stmt, func, ret.as_ref()))?,
                );
                if ends_flow {
                    flow_dead = true;
                }
            }
            if let Some(tail_stmt) = tail {
                this.check_attrs(&tail_stmt.attrs)?;
                let StmtKind::Expr(tail_expr) = tail_stmt.kind else {
                    unreachable!("tail checked as StmtKind::Expr");
                };
                match this.with_dead(flow_dead, |this| this.check_maybe_void(tail_expr))? {
                    CheckedOptVal::Val(v) => Ok(CheckedOptVal::Val(CheckedVal {
                        val: ValExpr::stmt_expr(checked, v.val, span),
                        ptr: v.ptr,
                        quals: v.quals,
                        const_val: ConstVal::NotIce,
                        bit_field: v.bit_field,
                    })),
                    CheckedOptVal::Void(v) => {
                        checked.push(checked::Stmt::expr(v.expr, tail_stmt.span));
                        Ok(CheckedOptVal::Void(CheckedVoid {
                            expr: VoidExpr::stmt_expr(checked, span),
                            const_void: ConstVoid::NotIce,
                        }))
                    }
                    CheckedOptVal::Agg(a) => Ok(CheckedOptVal::Agg(CheckedAgg {
                        expr: AggExpr::stmt_expr(checked, Box::new(a.expr), span),
                        ty: a.ty,
                    })),
                }
            } else {
                Ok(CheckedOptVal::Void(CheckedVoid {
                    expr: VoidExpr::stmt_expr(checked, span),
                    const_void: ConstVoid::NotIce,
                }))
            }
        });
        self.vm_live.truncate(vm_depth);
        self.cleanup_live.truncate(cleanup_depth);
        self.cf.pop();
        res
    }

    // The place form of a statement expression: the leading statements
    // become the tail place's prelude, evaluated before it is used.
    fn check_stmt_expr_place(
        &mut self,
        mut stmts: Vec<Stmt>,
        span: Span,
        non_lvalue_msg: &str,
        outer_span: &Span,
        allow_func: bool,
    ) -> Result<CheckedPlace> {
        let Some((func, ret)) = self.current_func.clone() else {
            return Err(span.into_error(anyhow!(
                "statement expression is not allowed outside a function"
            )));
        };
        let Some(tail) = stmts.pop() else {
            return Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}")));
        };
        let StmtKind::Expr(tail_expr) = tail.kind else {
            return Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}")));
        };
        // gcc: a statement expression is an lvalue only when it is a
        // single expression statement — any leading statement (even a
        // declaration or a call) makes it a value only
        if !stmts.is_empty() {
            return Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}")));
        }
        self.cf.push(CfEntry::StmtExpr);
        let vm_depth = self.vm_live.len();
        let cleanup_depth = self.cleanup_live.len();
        let res = self.in_scope(|this| {
            let mut checked = Vec::with_capacity(stmts.len());
            let mut flow_dead = false;
            for stmt in stmts {
                if matches!(stmt.kind, StmtKind::Label { .. }) {
                    flow_dead = false;
                }
                let ends_flow = matches!(
                    stmt.kind,
                    StmtKind::Return(_)
                        | StmtKind::Break
                        | StmtKind::Continue
                        | StmtKind::Goto { .. }
                        | StmtKind::ComputedGoto(_)
                );
                checked.push(
                    this.with_dead(flow_dead, |this| this.check_stmt(stmt, func, ret.as_ref()))?,
                );
                if ends_flow {
                    flow_dead = true;
                }
            }
            let mut place = this.with_dead(flow_dead, |this| {
                this.check_place(tail_expr, non_lvalue_msg, outer_span, allow_func)
            })?;
            if !place.lvalue {
                return Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}")));
            }
            checked.extend(place.prelude);
            place.prelude = checked;
            Ok(place)
        });
        self.vm_live.truncate(vm_depth);
        self.cleanup_live.truncate(cleanup_depth);
        self.cf.pop();
        res
    }

    // A `va_list` operand of a `__builtin_va_*`: the array decays (or the
    // adjusted parameter already is) to a pointer to its `__va_list_tag`.
    fn check_va_list(&mut self, ap: Expr, builtin: &str) -> Result<ValExpr> {
        let span = ap.span.clone();
        let ap = self.check_val(ap)?;
        match ap.to_ctype().unqual_top() {
            CType::Ptr(tag) if *tag.unqual_top() == CType::VaListTag => Ok(ap.val),
            other => Err(span.into_error(anyhow!(
                "argument to `{builtin}` has type `{other}`, not `va_list`"
            ))),
        }
    }

    fn check_va_arg(&mut self, ap: Expr, parsed: ParsedType, span: Span) -> Result<CheckedOptVal> {
        let ap = self.check_va_list(ap, "__builtin_va_arg")?;
        let (ty, bounds) = self.resolve_type_name(parsed, &span)?;
        let ty = ty.without_top_quals();
        // a structure, union or complex value arrives as itself (by value,
        // 6.5.2.2p7)
        if ty.is_agg_value() {
            let Some(layout) = record_value_layout(&ty) else {
                return Err(span.into_error(anyhow!("`va_arg` of incomplete type `{ty}`")));
            };
            let expr = AggExpr::va_arg(ap, ty.clone(), layout, span);
            return Ok(CheckedOptVal::Agg(CheckedAgg { expr, ty }));
        }
        let ty = into_supported_scalar(ty).map_err(|ty| {
            span.clone().into_error(anyhow!(
                "`va_arg` of type `{ty}` is not yet supported (TBD)"
            ))
        })?;
        let sty = scalar_ty_of(&ty);
        // A type the default argument promotions change never arrives through
        // `...`: gcc compiles such a `va_arg` to a trap (7.16.2.2p2 UB), so
        // unexecuted calls (e.g. `if (0) va_arg(ap, char)`) still compile.
        let promoted = match sty {
            ScalarTy::Int(i) => i.promote() != i,
            ScalarTy::Float => true,
            _ => false,
        };
        if promoted {
            let zero = match sty {
                ScalarTy::Int(i) => ValExpr::int_lit(0, i, span.clone()),
                ScalarTy::Float => ValExpr::float_lit(0.0, ScalarTy::Float, span.clone()),
                _ => unreachable!("only narrow ints and float promote"),
            };
            let stmts = vec![
                checked::Stmt::expr(VoidExpr::discard(ap, span.clone()), span.clone()),
                checked::Stmt::expr(VoidExpr::trap(span.clone()), span.clone()),
            ];
            let val = ValExpr::stmt_expr(stmts, zero, span);
            return Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                val,
                ty,
                ConstVal::NotIce,
            )));
        }
        let val = with_bounds(bounds, ValExpr::va_arg(ap, sty, span.clone()), &span);
        Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
            val,
            ty,
            ConstVal::NotIce,
        )))
    }

    // `__builtin_va_start`/`__builtin_c23_va_start`/`__builtin_va_end`/
    // `__builtin_va_copy` (7.16.1), or `None` for any other callee name.
    fn check_va_builtin(
        &mut self,
        name: &str,
        args: Vec<Expr>,
        span: &Span,
    ) -> Option<Result<CheckedOptVal>> {
        let arity = match name {
            "__builtin_va_start" => 2..=2,
            // C23 `va_start(ap, ...)`: anything after `ap` is ignored
            "__builtin_c23_va_start" => 1..=2,
            "__builtin_va_end" => 1..=1,
            "__builtin_va_copy" => 2..=2,
            _ => return None,
        };
        Some(self.check_va_builtin_call(name, arity, args, span.clone()))
    }

    fn check_va_builtin_call(
        &mut self,
        name: &str,
        arity: std::ops::RangeInclusive<usize>,
        args: Vec<Expr>,
        span: Span,
    ) -> Result<CheckedOptVal> {
        if !arity.contains(&args.len()) {
            return Err(span.into_error(anyhow!(
                "`{name}` takes {} argument(s), but {} given",
                arity.end(),
                args.len()
            )));
        }
        let mut args = args.into_iter();
        let ap = self.check_va_list(args.next().unwrap(), name)?;
        let expr = match name {
            "__builtin_va_end" => VoidExpr::discard(ap, span),
            "__builtin_va_copy" => {
                let src = self.check_va_list(args.next().unwrap(), name)?;
                VoidExpr::va_copy(ap, src, span)
            }
            _ => {
                if !self.variadic_body {
                    return Err(span.into_error(anyhow!(
                        "`va_start` used in a function with fixed parameters"
                    )));
                }
                // the last named parameter is only a marker, never evaluated
                if let Some(last) = args.next() {
                    self.check_unevaluated_val(last)?;
                }
                VoidExpr::va_start(ap, span)
            }
        };
        Ok(CheckedOptVal::Void(CheckedVoid {
            expr,
            const_void: ConstVoid::NotIce,
        }))
    }

    // A gcc library builtin that simply calls the plain library function
    // (e.g. `__builtin_memcpy` -> `memcpy`), with the plain function's
    // prototype: `None` for any other name.
    fn library_builtin(name: &str) -> Option<(&'static str, QFuncTy)> {
        use IntTy::*;
        let q = |ret: Option<CType>, params: Vec<CType>, varargs: bool| QFuncTy {
            ret,
            params,
            varargs,
            prototyped: true,
            kr: false,
        };
        let int = |t: IntTy| CType::Int(t);
        let ptr = |t: CType| CType::Ptr(Box::new(t));
        let cptr = |t: CType| ptr(CType::qualified(Quals::CONST, t));
        let void = CType::Void;
        let size = int(ULong);
        let (plain, ty) = match name {
            "__builtin_abort" => ("abort", q(None, vec![], false)),
            "__builtin_exit" => ("exit", q(None, vec![int(Int)], false)),
            _ if let Some((symbol, ty, _)) = nan_builtin(name) => (
                symbol,
                q(Some(float_ctype(ty)), vec![cptr(int(Char))], false),
            ),
            "__builtin_memcpy" => (
                "memcpy",
                q(
                    Some(ptr(void.clone())),
                    vec![ptr(void.clone()), cptr(void.clone()), size.clone()],
                    false,
                ),
            ),
            "__builtin_memmove" => (
                "memmove",
                q(
                    Some(ptr(void.clone())),
                    vec![ptr(void.clone()), cptr(void.clone()), size.clone()],
                    false,
                ),
            ),
            "__builtin_memset" => (
                "memset",
                q(
                    Some(ptr(void.clone())),
                    vec![ptr(void.clone()), int(Int), size.clone()],
                    false,
                ),
            ),
            "__builtin_memcmp" => (
                "memcmp",
                q(
                    Some(int(Int)),
                    vec![cptr(void.clone()), cptr(void.clone()), size.clone()],
                    false,
                ),
            ),
            "__builtin_memchr" => (
                "memchr",
                q(
                    Some(ptr(void.clone())),
                    vec![cptr(void.clone()), int(Int), size.clone()],
                    false,
                ),
            ),
            "__builtin_bcmp" => (
                "bcmp",
                q(
                    Some(int(Int)),
                    vec![cptr(void.clone()), cptr(void.clone()), size.clone()],
                    false,
                ),
            ),
            "__builtin_bcopy" => (
                "bcopy",
                q(
                    None,
                    vec![cptr(void.clone()), ptr(void.clone()), size.clone()],
                    false,
                ),
            ),
            "__builtin_bzero" => (
                "bzero",
                q(None, vec![ptr(void.clone()), size.clone()], false),
            ),
            "__builtin_strlen" => (
                "strlen",
                q(Some(size.clone()), vec![cptr(int(Char))], false),
            ),
            "__builtin_strnlen" => (
                "strnlen",
                q(
                    Some(size.clone()),
                    vec![cptr(int(Char)), size.clone()],
                    false,
                ),
            ),
            "__builtin_strncmp" => (
                "strncmp",
                q(
                    Some(int(Int)),
                    vec![cptr(int(Char)), cptr(int(Char)), size.clone()],
                    false,
                ),
            ),
            "__builtin_strcmp" => (
                "strcmp",
                q(
                    Some(int(Int)),
                    vec![cptr(int(Char)), cptr(int(Char))],
                    false,
                ),
            ),
            "__builtin_strcpy" => (
                "strcpy",
                q(
                    Some(ptr(int(Char))),
                    vec![ptr(int(Char)), cptr(int(Char))],
                    false,
                ),
            ),
            "__builtin_strncpy" => (
                "strncpy",
                q(
                    Some(ptr(int(Char))),
                    vec![ptr(int(Char)), cptr(int(Char)), size.clone()],
                    false,
                ),
            ),
            "__builtin_strcat" => (
                "strcat",
                q(
                    Some(ptr(int(Char))),
                    vec![ptr(int(Char)), cptr(int(Char))],
                    false,
                ),
            ),
            "__builtin_strncat" => (
                "strncat",
                q(
                    Some(ptr(int(Char))),
                    vec![ptr(int(Char)), cptr(int(Char)), size.clone()],
                    false,
                ),
            ),
            "__builtin_strchr" | "__builtin_strrchr" | "__builtin_index" | "__builtin_rindex" => {
                let plain = match name {
                    "__builtin_strchr" => "strchr",
                    "__builtin_strrchr" => "strrchr",
                    "__builtin_index" => "index",
                    _ => "rindex",
                };
                (
                    plain,
                    q(Some(ptr(int(Char))), vec![cptr(int(Char)), int(Int)], false),
                )
            }
            "__builtin_strstr" | "__builtin_strpbrk" => (
                if name == "__builtin_strstr" {
                    "strstr"
                } else {
                    "strpbrk"
                },
                q(
                    Some(ptr(int(Char))),
                    vec![cptr(int(Char)), cptr(int(Char))],
                    false,
                ),
            ),
            "__builtin_strspn" | "__builtin_strcspn" => (
                if name == "__builtin_strspn" {
                    "strspn"
                } else {
                    "strcspn"
                },
                q(
                    Some(size.clone()),
                    vec![cptr(int(Char)), cptr(int(Char))],
                    false,
                ),
            ),
            "__builtin_strdup" => (
                "strdup",
                q(Some(ptr(int(Char))), vec![cptr(int(Char))], false),
            ),
            "__builtin_strndup" => (
                "strndup",
                q(
                    Some(ptr(int(Char))),
                    vec![cptr(int(Char)), size.clone()],
                    false,
                ),
            ),
            "__builtin_printf" => ("printf", q(Some(int(Int)), vec![cptr(int(Char))], true)),
            "__builtin___printf_chk" => (
                "__printf_chk",
                q(Some(int(Int)), vec![int(Int), cptr(int(Char))], true),
            ),
            "__builtin___fprintf_chk" => (
                "__fprintf_chk",
                q(
                    Some(int(Int)),
                    vec![ptr(void.clone()), int(Int), cptr(int(Char))],
                    true,
                ),
            ),
            "__builtin___vprintf_chk" => (
                "__vprintf_chk",
                q(
                    Some(int(Int)),
                    vec![int(Int), cptr(int(Char)), ptr(CType::VaListTag)],
                    false,
                ),
            ),
            "__builtin___vfprintf_chk" => (
                "__vfprintf_chk",
                q(
                    Some(int(Int)),
                    vec![
                        ptr(void.clone()),
                        int(Int),
                        cptr(int(Char)),
                        ptr(CType::VaListTag),
                    ],
                    false,
                ),
            ),
            "__builtin_puts" => ("puts", q(Some(int(Int)), vec![cptr(int(Char))], false)),
            "__builtin_putchar" => ("putchar", q(Some(int(Int)), vec![int(Int)], false)),
            "__builtin_sprintf" => (
                "sprintf",
                q(Some(int(Int)), vec![ptr(int(Char)), cptr(int(Char))], true),
            ),
            "__builtin_snprintf" => (
                "snprintf",
                q(
                    Some(int(Int)),
                    vec![ptr(int(Char)), size.clone(), cptr(int(Char))],
                    true,
                ),
            ),
            "__builtin_mempcpy" => (
                "mempcpy",
                q(
                    Some(ptr(void.clone())),
                    vec![ptr(void.clone()), cptr(void.clone()), size.clone()],
                    false,
                ),
            ),
            "__builtin_stpcpy" => (
                "stpcpy",
                q(
                    Some(ptr(int(Char))),
                    vec![ptr(int(Char)), cptr(int(Char))],
                    false,
                ),
            ),
            "__builtin_stpncpy" => (
                "stpncpy",
                q(
                    Some(ptr(int(Char))),
                    vec![ptr(int(Char)), cptr(int(Char)), size.clone()],
                    false,
                ),
            ),
            "__builtin_vprintf" => (
                "vprintf",
                q(
                    Some(int(Int)),
                    vec![cptr(int(Char)), ptr(CType::VaListTag)],
                    false,
                ),
            ),
            "__builtin_vfprintf" => (
                "vfprintf",
                q(
                    Some(int(Int)),
                    vec![ptr(void.clone()), cptr(int(Char)), ptr(CType::VaListTag)],
                    false,
                ),
            ),
            "__builtin_vsprintf" => (
                "vsprintf",
                q(
                    Some(int(Int)),
                    vec![ptr(int(Char)), cptr(int(Char)), ptr(CType::VaListTag)],
                    false,
                ),
            ),
            "__builtin_vsnprintf" => (
                "vsnprintf",
                q(
                    Some(int(Int)),
                    vec![
                        ptr(int(Char)),
                        size.clone(),
                        cptr(int(Char)),
                        ptr(CType::VaListTag),
                    ],
                    false,
                ),
            ),
            "__builtin_malloc" => (
                "malloc",
                q(Some(ptr(void.clone())), vec![size.clone()], false),
            ),
            "__builtin_calloc" => (
                "calloc",
                q(
                    Some(ptr(void.clone())),
                    vec![size.clone(), size.clone()],
                    false,
                ),
            ),
            "__builtin_free" => ("free", q(None, vec![ptr(void.clone())], false)),
            "__builtin_realloc" => (
                "realloc",
                q(
                    Some(ptr(void.clone())),
                    vec![ptr(void.clone()), size.clone()],
                    false,
                ),
            ),
            "__builtin_aligned_alloc" => (
                "aligned_alloc",
                q(
                    Some(ptr(void.clone())),
                    vec![size.clone(), size.clone()],
                    false,
                ),
            ),
            "__builtin_abs" => ("abs", q(Some(int(Int)), vec![int(Int)], false)),
            "__builtin_labs" => ("labs", q(Some(int(Long)), vec![int(Long)], false)),
            "__builtin_llabs" => ("llabs", q(Some(int(LongLong)), vec![int(LongLong)], false)),
            "__builtin_fabs" => ("fabs", q(Some(CType::Double), vec![CType::Double], false)),
            "__builtin_fabsf" => ("fabsf", q(Some(CType::Float), vec![CType::Float], false)),
            "__builtin_fabsl" => (
                "fabsl",
                q(Some(CType::LongDouble), vec![CType::LongDouble], false),
            ),
            "__builtin_sqrt" => ("sqrt", q(Some(CType::Double), vec![CType::Double], false)),
            // glibc's `signbit` macro expands to these; the plain names
            // have no library function, only the `__signbit` forms
            "__builtin_signbit" => ("__signbit", q(Some(int(Int)), vec![CType::Double], false)),
            "__builtin_signbitf" => ("__signbitf", q(Some(int(Int)), vec![CType::Float], false)),
            "__builtin_signbitl" => (
                "__signbitl",
                q(Some(int(Int)), vec![CType::LongDouble], false),
            ),
            _ => return Self::math_builtin(name),
        };
        Some((plain, ty))
    }

    // gcc's `__builtin_` spellings of <math.h>'s `fmax`/`fmin` and of
    // <complex.h>'s library functions, in all three precisions (no stem
    // ends in `f` or `l`, so the last letter tells the precision)
    fn math_builtin(name: &str) -> Option<(&'static str, QFuncTy)> {
        const REAL_PAIR: [&str; 6] = ["fmax", "fmaxf", "fmaxl", "fmin", "fminf", "fminl"];
        const TO_REAL: [&str; 6] = ["cabs", "cabsf", "cabsl", "carg", "cargf", "cargl"];
        const PAIR: [&str; 3] = ["cpow", "cpowf", "cpowl"];
        const UNARY: [&str; 48] = [
            "cexp", "cexpf", "cexpl", "clog", "clogf", "clogl", "csqrt", "csqrtf", "csqrtl",
            "csin", "csinf", "csinl", "ccos", "ccosf", "ccosl", "ctan", "ctanf", "ctanl", "casin",
            "casinf", "casinl", "cacos", "cacosf", "cacosl", "catan", "catanf", "catanl", "csinh",
            "csinhf", "csinhl", "ccosh", "ccoshf", "ccoshl", "ctanh", "ctanhf", "ctanhl", "casinh",
            "casinhf", "casinhl", "cacosh", "cacoshf", "cacoshl", "catanh", "catanhf", "catanhl",
            "cproj", "cprojf", "cprojl",
        ];
        let plain = name.strip_prefix("__builtin_")?;
        let real = match plain.as_bytes().last() {
            Some(b'f') => CType::Float,
            Some(b'l') => CType::LongDouble,
            _ => CType::Double,
        };
        let complex = CType::Complex(Box::new(real.clone()));
        let find = |table: &[&'static str]| table.iter().copied().find(|n| *n == plain);
        let (plain, ret, params) = if let Some(n) = find(&["sqrtf", "sqrtl"]) {
            (n, real.clone(), vec![real])
        } else if let Some(n) = find(&["copysign", "copysignf", "copysignl"]) {
            (n, real.clone(), vec![real; 2])
        } else if let Some(n) = find(&["fma", "fmaf", "fmal"]) {
            (n, real.clone(), vec![real; 3])
        } else if let Some(n) = find(&REAL_PAIR) {
            (n, real.clone(), vec![real; 2])
        } else if let Some(n) = find(&TO_REAL) {
            (n, real, vec![complex])
        } else if let Some(n) = find(&PAIR) {
            (n, complex.clone(), vec![complex; 2])
        } else {
            (find(&UNARY)?, complex.clone(), vec![complex])
        };
        let ty = QFuncTy {
            ret: Some(ret),
            params,
            varargs: false,
            prototyped: true,
            kr: false,
        };
        Some((plain, ty))
    }

    pub(crate) fn is_builtin_name(name: &str) -> bool {
        Self::library_builtin(name).is_some()
            || Self::int_builtin_spec(name).is_some()
            || generic_bit_builtin(name).is_some()
            || Self::overflow_builtin_spec(name).is_some()
            || fp_class_builtin(name).is_some()
            || matches!(
                name,
                "__builtin_expect"
                    | "__builtin_LINE"
                    | "__builtin_FILE"
                    | "__builtin_FUNCTION"
                    | "__builtin_classify_type"
                    | "__builtin_expect_with_probability"
                    | "__builtin_assume_aligned"
                    | "__builtin_speculation_safe_value"
                    | "__builtin_clear_padding"
                    | "__builtin_unreachable"
                    | "__builtin_trap"
                    | "__builtin_constant_p"
                    | "__builtin_choose_expr"
                    | "__builtin_prefetch"
                    | "__builtin_frame_address"
                    | "__builtin_return_address"
                    | "__builtin_extract_return_addr"
                    | "__builtin_alloca"
                    | "__builtin_alloca_with_align"
                    | "__builtin_alloca_with_align_and_max"
                    | "__builtin_inf"
                    | "__builtin_inff"
                    | "__builtin_infl"
                    | "__builtin_huge_val"
                    | "__builtin_huge_valf"
                    | "__builtin_huge_vall"
                    | "__builtin_isgreater"
                    | "__builtin_isgreaterequal"
                    | "__builtin_isless"
                    | "__builtin_islessequal"
                    | "__builtin_islessgreater"
                    | "__builtin_isunordered"
                    | "__builtin_complex"
                    | "__builtin_shuffle"
                    | "__builtin_shufflevector"
                    | "__builtin_object_size"
                    | "__builtin_dynamic_object_size"
                    | "__builtin___memcpy_chk"
                    | "__builtin___memmove_chk"
                    | "__builtin___mempcpy_chk"
                    | "__builtin___memset_chk"
                    | "__builtin___strcpy_chk"
                    | "__builtin___stpcpy_chk"
                    | "__builtin___strncpy_chk"
                    | "__builtin___stpncpy_chk"
                    | "__builtin___strcat_chk"
                    | "__builtin___strncat_chk"
                    | "__builtin___sprintf_chk"
                    | "__builtin___snprintf_chk"
                    | "__builtin___vsprintf_chk"
                    | "__builtin___vsnprintf_chk"
            )
            || name
                .strip_prefix("__builtin_")
                .and_then(complex_part_fn)
                .is_some()
    }

    fn overflow_builtin_spec(name: &str) -> Option<(OverflowOp, bool, Option<IntTy>)> {
        let name = name.strip_prefix("__builtin_")?;
        let (stem, predicate) = if let Some(stem) = name.strip_suffix("_overflow_p") {
            (stem, true)
        } else {
            (name.strip_suffix("_overflow")?, false)
        };
        let (op, ty) = match stem {
            "add" => (OverflowOp::Add, None),
            "sub" => (OverflowOp::Sub, None),
            "mul" => (OverflowOp::Mul, None),
            _ if predicate => return None,
            _ => {
                // The typed variants take ordinary function parameter conversions.
                let (signed, rest) = match stem.as_bytes().split_first()? {
                    (b's', rest) => (true, rest),
                    (b'u', rest) => (false, rest),
                    _ => return None,
                };
                let (op, suffix) = match rest {
                    [b'a', b'd', b'd', suffix @ ..] => (OverflowOp::Add, suffix),
                    [b's', b'u', b'b', suffix @ ..] => (OverflowOp::Sub, suffix),
                    [b'm', b'u', b'l', suffix @ ..] => (OverflowOp::Mul, suffix),
                    _ => return None,
                };
                let ty = match suffix {
                    b"" => IntTy::Int,
                    b"l" => IntTy::Long,
                    b"ll" => IntTy::LongLong,
                    _ => return None,
                };
                (op, Some(if signed { ty } else { ty.to_unsigned() }))
            }
        };
        Some((op, predicate, ty))
    }

    fn check_overflow_builtin(
        &mut self,
        name: &str,
        args: Vec<Expr>,
        op: OverflowOp,
        predicate: bool,
        param: Option<IntTy>,
        span: &Span,
    ) -> Result<CheckedOptVal> {
        let Ok([lhs, rhs, third]) = <[Expr; 3]>::try_from(args) else {
            return Err(span
                .clone()
                .into_error(anyhow!("`{name}` requires three arguments")));
        };
        let operand = |this: &mut Self, arg: Expr| {
            let span = arg.span.clone();
            if let Some(param) = param {
                let ty = CType::Int(param);
                let arg = this.check_val_as(arg, &ty)?;
                return this.convert_assign(&ty, arg);
            }
            let arg = this.check_val(arg)?;
            if arg.scalar_ty().int().is_none() {
                return Err(span.into_error(anyhow!("operands to `{name}` must have integer type")));
            }
            Ok(arg)
        };
        let lhs = operand(self, lhs)?;
        let rhs = operand(self, rhs)?;
        let third_span = third.span.clone();
        let bad_third = || {
            third_span.clone().into_error(if predicate {
                anyhow!("third argument to `{name}` must have non-boolean, non-enum integer type")
            } else {
                anyhow!("third argument to `{name}` must point to a writable, non-atomic integer other than bool or enum")
            })
        };
        let target = if predicate {
            let previous = std::mem::replace(&mut self.unevaluated, true);
            let target_ty = self.generic_ctrl_ty(third.clone());
            self.unevaluated = previous;
            let (bits, signed) = match target_ty? {
                Err(narrow) => (narrow.width, narrow.signed),
                Ok(ty) => {
                    let Some(int) = ty.int().filter(|i| *i != IntTy::Bool) else {
                        return Err(bad_third());
                    };
                    if ty.enumeration().is_some() {
                        return Err(bad_third());
                    }
                    (int.precision(), int.is_signed())
                }
            };
            let effect = self.check_val(third)?.val;
            let effect = overflow_type_has_effects(&effect).then_some(effect);
            if effect.is_none()
                && let (ConstVal::Known(a), ConstVal::Known(b)) = (&lhs.const_val, &rhs.const_val)
            {
                let fits = overflow_const_fits(
                    op,
                    *a,
                    lhs.scalar_ty().is_signed(),
                    *b,
                    rhs.scalar_ty().is_signed(),
                    bits,
                    signed,
                );
                let overflow = i128::from(!fits);
                return Ok(CheckedOptVal::Val(CheckedVal::int(
                    ValExpr::int_lit(overflow, IntTy::Bool, span.clone()),
                    ConstVal::Known(overflow),
                )));
            }
            OverflowTarget::Test { bits, signed, effect }
        } else {
            let third = self.check_val(third)?;
            let (ptr, pointee) = if let Some(param) = param {
                let ty = CType::Int(param);
                let ptr_ty = CType::Ptr(Box::new(ty.clone()));
                (self.convert_assign(&ptr_ty, third)?.val, ty)
            } else {
                third.into_ptr().map_err(|_| bad_third())?
            };
            let Some(ty) = pointee.int().filter(|i| *i != IntTy::Bool) else {
                return Err(bad_third());
            };
            if pointee.enumeration().is_some()
                || pointee.is_atomic()
                || pointee.quals().contains(Quals::CONST)
            {
                return Err(bad_third());
            }
            let mut place = Place::deref(ptr);
            place.set_volatile(pointee.quals().contains(Quals::VOLATILE));
            OverflowTarget::Store { place, ty }
        };
        Ok(CheckedOptVal::Val(CheckedVal::int(
            ValExpr::overflow(op, [lhs.val, rhs.val], target, span.clone()),
            ConstVal::NotIce,
        )))
    }

    // gcc's -Wstringop-overflow for the string/memory builtins (and
    // their `_chk` forms): warn when the destination's remaining size
    // and the write length are both statically known and the write
    // overflows. `snprintf` instead warns on an oversized bound.
    fn warn_string_overflow(&mut self, name: &str, args: &[Expr], span: &Span) {
        let (len, is_bound) = match name {
            "__builtin_memcpy"
            | "__builtin_memmove"
            | "__builtin_mempcpy"
            | "__builtin_memset"
            | "__builtin___memcpy_chk"
            | "__builtin___memmove_chk"
            | "__builtin___mempcpy_chk"
            | "__builtin___memset_chk"
            | "__builtin_strncpy"
            | "__builtin___strncpy_chk"
            | "__builtin_stpncpy"
            | "__builtin___stpncpy_chk"
            | "memcpy"
            | "memmove"
            | "mempcpy"
            | "memset"
            | "strncpy"
            | "stpncpy" => (args.get(2).and_then(|a| self.bos_const(a)), false),
            "__builtin_strcpy"
            | "__builtin_stpcpy"
            | "__builtin___strcpy_chk"
            | "__builtin___stpcpy_chk"
            | "strcpy"
            | "stpcpy" => {
                let len = match args.get(1).map(|a| &a.kind) {
                    Some(ExprKind::StrLit { value, enc }) => {
                        string_literal_type(value, *enc, self.mode)
                            .layout()
                            .map(|l| l.size)
                    }
                    _ => None,
                };
                (len, false)
            }
            "__builtin_snprintf"
            | "__builtin_vsnprintf"
            | "__builtin___snprintf_chk"
            | "__builtin___vsnprintf_chk"
            | "snprintf"
            | "vsnprintf" => (args.get(1).and_then(|a| self.bos_const(a)), true),
            _ => return,
        };
        let (Some(len), Some(dest)) = (len, args.first()) else {
            return;
        };
        let size = bos_bits(&self.bos_ptr(dest), 0);
        if size < 0 || len <= size as u64 {
            return;
        }
        let msg = if is_bound {
            format!("`{name}` specified bound {len} exceeds destination size {size}")
        } else {
            format!(
                "`{name}` writing {len} bytes into a region of size {size} overflows the destination"
            )
        };
        self.warn(span.clone(), msg);
    }

    // The statically known write length for a `_chk` call (the same
    // quantities `warn_string_overflow` uses), for the plain-call
    // folding decision in `check_chk_builtin`.
    fn chk_len(&mut self, name: &str, args: &[Expr]) -> Option<u64> {
        match name {
            "__builtin___memcpy_chk"
            | "__builtin___memmove_chk"
            | "__builtin___mempcpy_chk"
            | "__builtin___memset_chk"
            | "__builtin___strncpy_chk"
            | "__builtin___strncat_chk" => args.get(2).and_then(|a| self.bos_const(a)),
            "__builtin___strcpy_chk" | "__builtin___stpcpy_chk" => {
                match args.get(1).map(|a| &a.kind) {
                    Some(ExprKind::StrLit { value, enc }) => {
                        string_literal_type(value, *enc, self.mode)
                            .layout()
                            .map(|l| l.size)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    // A `_chk` builtin (gcc's fortified forms): lower to the glibc
    // `__*_chk` symbol with the size argument, or to the plain function
    // when gcc folds the check away — a literal (size_t)-1 size, or a
    // known size the known length fits (an unknown
    // `__builtin_object_size` stays checked, as in gcc).
    fn check_chk_builtin(
        &mut self,
        name: &str,
        args: Vec<Expr>,
        span: &Span,
    ) -> Result<CheckedOptVal> {
        let (symbol, plain_builtin, osz_idx, drops, inserts) =
            chk_spec(name).expect("chk dispatch");
        let (plain_name, plain_sig) = Self::library_builtin(plain_builtin).expect("plain sig");
        // The decision needs the size argument; a short argument list
        // falls through to the checked call, which reports the arity.
        let drop_to_plain = args.get(osz_idx).is_some_and(|osz| {
            let len = self.chk_len(name, &args);
            // gcc folds to the plain function when the size is a plain
            // (size_t)-1 constant, or a known size the known length fits;
            // an unknown `__builtin_object_size` stays a checked call.
            enum SizeArg {
                Known(u64),
                FoldsToPlain,
                Checked,
            }
            let size_arg = {
                let is_osize_call = matches!(
                    &osz.kind,
                    ExprKind::Call { callee, args: call_args }
                        if matches!(&callee.kind, ExprKind::Ident { name } if name == "__builtin_object_size" || name == "__builtin_dynamic_object_size")
                            && call_args.len() >= 2
                );
                if is_osize_call {
                    let ExprKind::Call { args: call_args, .. } = &osz.kind else {
                        unreachable!()
                    };
                    let otype = self.bos_const(&call_args[1]).unwrap_or(0);
                    match bos_bits(&self.bos_ptr(&args[0]), otype) {
                        bits if bits >= 0 => SizeArg::Known(bits as u64),
                        _ => SizeArg::Checked,
                    }
                } else {
                    match self.bos_const(osz) {
                        Some(u64::MAX) => SizeArg::FoldsToPlain,
                        Some(v) => SizeArg::Known(v),
                        None => SizeArg::Checked,
                    }
                }
            };
            match size_arg {
                SizeArg::FoldsToPlain => true,
                SizeArg::Known(size) => len.is_some_and(|l| l <= size),
                SizeArg::Checked => false,
            }
        });
        let (symbol, sig, args) = if drop_to_plain {
            let plain_args: Vec<Expr> = args
                .into_iter()
                .enumerate()
                .filter(|(i, _)| !drops.contains(i))
                .map(|(_, a)| a)
                .collect();
            (plain_name, plain_sig, plain_args)
        } else {
            let mut sig = plain_sig.clone();
            for (pos, ty) in inserts {
                sig.params.insert(pos, CType::Int(ty));
            }
            (symbol, sig, args)
        };
        let (id, visible) = self.builtin_func_id(symbol, &sig, span);
        let mut fsig = visible.func_ty();
        fsig.varargs = fsig.varargs || !visible.prototyped;
        if visible.kr && visible.prototyped {
            fsig.params = fsig.params.iter().map(promoted_param_ty).collect();
        }
        let what = format!("`{name}`");
        let call_ty = erase_func_ty(&visible);
        self.finish_call(
            Callee::Direct(id, call_ty),
            &fsig,
            &what,
            args,
            span.clone(),
            None,
        )
    }

    // The `type` operand of `__builtin_object_size`: an integer constant
    // expression in 0..=3, as gcc requires.
    fn object_size_type(&mut self, name: &str, arg: Expr, span: &Span) -> Result<u64> {
        let checked = self.check_unevaluated_val(arg)?;
        let value = (checked.scalar_ty().int().is_some())
            .then(|| checked.const_val.into_ice().ok().flatten())
            .flatten();
        match value {
            Some(v) if (0..=3).contains(&v) => Ok(v as u64),
            _ => Err(span.clone().into_error(anyhow!(
                "last argument of `{name}` is not integer constant between 0 and 3"
            ))),
        }
    }

    // Keep the front-end answer in constant expressions. An unresolved
    // runtime query can learn its argument from a caller after inlining.
    // Neither builtin evaluates pointer side effects.
    fn check_object_size(
        &mut self,
        ptr: Expr,
        otype: u64,
        span: &Span,
        dynamic: bool,
    ) -> Result<CheckedOptVal> {
        let info = self.bos_ptr(&ptr);
        let remaining = if dynamic && matches!(info, BosPtr::Unknown) {
            self.bos_vla_remaining(&ptr, span)
        } else {
            None
        };
        let ptr = self.check_unevaluated_val(ptr)?.val;
        if let Some(remaining) = remaining {
            return Ok(CheckedOptVal::Val(CheckedVal::int(
                remaining,
                ConstVal::NotIce,
            )));
        }
        let bits = i128::from(bos_bits(&info, otype));
        let unresolved = matches!(info, BosPtr::Unknown)
            || matches!(info, BosPtr::Known { ref place, .. } if otype & 1 != 0 && place.sub.is_none());
        if self.optimize
            && (!self.unevaluated || (self.checking_constant_p && self.inline_builtin_context()))
            && self.static_init == StaticInit::None
            && unresolved
            && ptr.ty() == ScalarTy::Ptr
            && object_size_operand(&ptr)
        {
            return Ok(CheckedOptVal::Val(CheckedVal::int(
                ValExpr::object_size(ptr, otype as u8, dynamic, span.clone()),
                ConstVal::NotIce,
            )));
        }
        Ok(CheckedOptVal::Val(CheckedVal::int(
            ValExpr::int_lit(bits, SIZE_T, span.clone()),
            ConstVal::Known(bits),
        )))
    }

    // The remaining runtime size of a VLA pointer expression (a whole
    // VLA, or one stepped by a constant index), for
    // `__builtin_dynamic_object_size`.
    fn bos_vla_remaining(&mut self, expr: &Expr, span: &Span) -> Option<ValExpr> {
        fn vla_of(ty: &CType) -> Option<(CType, ObjId)> {
            match ty.unqual_top() {
                CType::Vla(elem, Some(bound)) => Some((*elem.clone(), *bound)),
                _ => None,
            }
        }
        let ulong = ScalarTy::Int(IntTy::ULong);
        let remaining =
            |this: &mut Self, elem: &CType, bound: ObjId, index: i128| -> Option<ValExpr> {
                let count = ValExpr::load(Place::local(bound), ulong, span.clone());
                let elem_size = if elem.is_runtime_array() {
                    this.runtime_size(elem, span).ok()?
                } else {
                    ValExpr::int_lit(i128::from(elem.layout()?.size), IntTy::ULong, span.clone())
                };
                let count = if index == 0 {
                    count
                } else if index > 0 {
                    ValExpr::int_bin(
                        IBinOp::Sub,
                        count,
                        ValExpr::int_lit(index, IntTy::ULong, span.clone()),
                        span.clone(),
                    )
                } else {
                    ValExpr::int_bin(
                        IBinOp::Add,
                        count,
                        ValExpr::int_lit(-index, IntTy::ULong, span.clone()),
                        span.clone(),
                    )
                };
                Some(ValExpr::int_bin(
                    IBinOp::Mul,
                    count,
                    elem_size,
                    span.clone(),
                ))
            };
        match &expr.kind {
            ExprKind::Ident { name } => {
                let ty = match self.scopes.lookup(name)? {
                    ScopeEntry::Obj(id) => self.qual_objs.get(&id)?.clone(),
                    ScopeEntry::Static { ty, .. } => ty.clone(),
                    _ => return None,
                };
                let (elem, bound) = vla_of(&ty)?;
                remaining(self, &elem, bound, 0)
            }
            ExprKind::Cast { expr: inner, .. } => self.bos_vla_remaining(inner, span),
            ExprKind::AddrOf { expr: inner } => match &inner.kind {
                ExprKind::Deref { expr: ptr } => self.bos_vla_remaining(ptr, span),
                _ => None,
            },
            ExprKind::Deref { expr: ptr } => self.bos_vla_remaining(ptr, span),
            ExprKind::Binary { op, lhs, rhs } => {
                let (ptr_expr, idx_expr, sign) = match op {
                    BinOp::Add => (lhs.as_ref(), rhs.as_ref(), 1i128),
                    BinOp::Sub => (lhs.as_ref(), rhs.as_ref(), -1i128),
                    _ => return None,
                };
                let index = self.bos_const(idx_expr)? as i128 * sign;
                let (ptr_expr, index) =
                    if matches!(op, BinOp::Add) && self.bos_vla_remaining(rhs, span).is_some() {
                        (rhs.as_ref(), index)
                    } else {
                        (ptr_expr, index)
                    };
                let base = match &ptr_expr.kind {
                    ExprKind::AddrOf { expr: inner } => inner.as_ref(),
                    _ => ptr_expr,
                };
                let ExprKind::Ident { name } = &base.kind else {
                    return None;
                };
                let ty = match self.scopes.lookup(name)? {
                    ScopeEntry::Obj(id) => self.qual_objs.get(&id)?.clone(),
                    ScopeEntry::Static { ty, .. } => ty.clone(),
                    _ => return None,
                };
                let (elem, bound) = vla_of(&ty)?;
                remaining(self, &elem, bound, index)
            }
            _ => None,
        }
    }

    // An integer constant expression's value, for designator-style index
    // analysis; `None` when not a nonnegative constant.
    fn bos_const(&mut self, expr: &Expr) -> Option<u64> {
        let checked = self.check_unevaluated_val(expr.clone()).ok()?;
        let ity = checked.scalar_ty().int()?;
        let value = checked.const_val.into_ice().ok()??;
        if ity.is_signed() && value < 0 {
            return None;
        }
        Some(value as u64)
    }

    fn bos_whole(ty: CType) -> Option<BosPlace> {
        let layout = ty.layout()?;
        Some(BosPlace { total: layout.size, offset: 0, sub: Some((0, layout.size)), ty })
    }

    // The array being indexed bounds the subobject, even when it is
    // itself a row. One past that array can still be inside the object.
    fn bos_index(place: BosPlace, index: u64) -> Option<BosPlace> {
        let CType::Array(elem, len) = place.ty.unqual_top().clone() else {
            return None;
        };
        if len.is_some_and(|len| index > len) {
            return Some(BosPlace { ty: *elem, offset: place.total, ..place });
        }
        let elem_size = elem.layout()?.size;
        let sub = match len {
            Some(len) => Some((place.offset, place.offset.checked_add(len * elem_size)?)),
            None => place.sub,
        };
        let offset = place.offset.checked_add(index.checked_mul(elem_size)?)?;
        Some(BosPlace { offset, sub, ty: *elem, ..place })
    }

    fn bos_member(place: BosPlace, name: &str) -> Option<BosPlace> {
        let member = place.ty.record()?.0.member(name)?;
        if member.bits.is_some() {
            return None;
        }
        let size = member.ty.layout()?.size;
        let start = place.offset + member.offset;
        Some(BosPlace {
            offset: start,
            sub: Some((start, start + size)),
            ty: member.ty.clone(),
            ..place
        })
    }

    // Step a known object by `index` elements of `pointee` (signed), for
    // pointer arithmetic spellings: the subobject start is lost.
    fn bos_step(place: BosPlace, pointee: &CType, index: i128) -> BosPlace {
        let elem_size = match pointee.unqual_top() {
            CType::Void | CType::Func(_) => 1,
            other => other.layout().map_or(0, |l| l.size),
        };
        let delta = index * elem_size as i128;
        let offset = (place.offset as i128 + delta).clamp(0, place.total as i128) as u64;
        BosPlace { offset, sub: None, ..place }
    }

    // The object an lvalue expression denotes, when it is a named object
    // or a spelled path (member/subscript/address-of) into one.
    fn bos_place(&mut self, expr: &Expr) -> Option<BosPlace> {
        match &expr.kind {
            ExprKind::StrLit { value, enc } => {
                Self::bos_whole(string_literal_type(value, *enc, self.mode))
            }
            ExprKind::Ident { name } => match self.scopes.lookup(name)? {
                ScopeEntry::Obj(id) => Self::bos_whole(self.qual_objs.get(&id)?.clone()),
                ScopeEntry::Static { ty, .. } => Self::bos_whole(ty.clone()),
                ScopeEntry::ProtoParam(decl) => {
                    let ty = self.qual_decls.get(&decl)?.clone();
                    // an array parameter is adjusted to a pointer: unknown
                    if matches!(ty.unqual_top(), CType::Ptr(_)) {
                        None
                    } else {
                        Self::bos_whole(ty)
                    }
                }
                _ => None,
            },
            ExprKind::Member { expr: base, name, arrow } => {
                let place = if *arrow {
                    match &base.kind {
                        ExprKind::AddrOf { expr: inner } => self.bos_place(inner)?,
                        _ => return None,
                    }
                } else {
                    self.bos_place(base)?
                };
                Self::bos_member(place, name)
            }
            ExprKind::Deref { expr: inner } => match &inner.kind {
                ExprKind::AddrOf { expr: place_expr } => self.bos_place(place_expr),
                ExprKind::Binary { op, lhs, rhs } => {
                    // `base[idx]` / `*(base + idx)` spelled through a place
                    let (ptr_expr, idx_expr, subtract) = match op {
                        BinOp::Add => (lhs.as_ref(), rhs.as_ref(), false),
                        BinOp::Sub => (lhs.as_ref(), rhs.as_ref(), true),
                        _ => return None,
                    };
                    let (ptr_expr, idx_expr) =
                        if matches!(op, BinOp::Add) && self.bos_place(idx_expr).is_some() {
                            (idx_expr, ptr_expr)
                        } else {
                            (ptr_expr, idx_expr)
                        };
                    let index = self.bos_const(idx_expr)?;
                    // A pointer variable's storage says nothing about the
                    // object it points to. Follow the pointer expression,
                    // retaining the array bounds for direct subscripting.
                    let BosPtr::Known { place, pointee } = self.bos_ptr(ptr_expr) else {
                        return None;
                    };
                    if !subtract
                        && matches!(place.ty.unqual_top(), CType::Array(..))
                        && !matches!(
                            ptr_expr.kind,
                            ExprKind::AddrOf { .. }
                                | ExprKind::Cast { .. }
                                | ExprKind::Binary { .. }
                        )
                    {
                        return Self::bos_index(place, index);
                    }
                    let delta = i128::from(index) * if subtract { -1 } else { 1 };
                    let place = if delta == 0 {
                        place
                    } else {
                        Self::bos_step(place, &pointee, delta)
                    };
                    Some(BosPlace { ty: pointee, ..place })
                }
                _ => match self.bos_ptr(inner) {
                    BosPtr::Known { place, .. } => Some(place),
                    _ => None,
                },
            },
            ExprKind::CompoundLit(parsed, _, _) => {
                let (ty, _) = self.resolve_type_name(parsed.clone(), &expr.span).ok()?;
                Self::bos_whole(ty)
            }
            _ => None,
        }
    }

    // The object a pointer-valued expression denotes, when statically
    // known (see `bos_place`); arithmetic spellings lose subobject starts.
    fn bos_ptr(&mut self, expr: &Expr) -> BosPtr {
        match &expr.kind {
            ExprKind::AddrOf { expr: inner } => match self.bos_place(inner) {
                Some(place) => {
                    let pointee = place.ty.clone();
                    BosPtr::Known { place, pointee }
                }
                None => BosPtr::Unknown,
            },
            ExprKind::IntLit { value, .. } if *value == 0 => BosPtr::Null,
            ExprKind::Nullptr => BosPtr::Null,
            ExprKind::Cast { ty: parsed, expr: inner } => {
                let mut known = self.bos_ptr(inner);
                if let BosPtr::Known { pointee, .. } = &mut known
                    && let Ok((target, _)) = self.resolve_type_name(parsed.clone(), &expr.span)
                    && let CType::Ptr(inner_ty) = target.unqual_top().clone()
                {
                    *pointee = *inner_ty;
                }
                known
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let (ptr_expr, idx_expr, sign) = match op {
                    BinOp::Add => (lhs.as_ref(), rhs.as_ref(), 1i128),
                    BinOp::Sub => (lhs.as_ref(), rhs.as_ref(), -1i128),
                    _ => return BosPtr::Unknown,
                };
                let swapped = matches!(op, BinOp::Add) && self.bos_ptr(rhs).is_known();
                let (ptr_expr, idx_expr, sign) = if swapped {
                    (rhs.as_ref(), lhs.as_ref(), sign)
                } else {
                    (ptr_expr, idx_expr, sign)
                };
                let Some(index) = self.bos_const(idx_expr).map(|i| i as i128 * sign) else {
                    return BosPtr::Unknown;
                };
                match self.bos_ptr(ptr_expr) {
                    BosPtr::Known { place, pointee } => {
                        BosPtr::Known { place: Self::bos_step(place, &pointee, index), pointee }
                    }
                    other => other,
                }
            }
            // a decayed array place (identifier, member, or subscript)
            _ => match self.bos_place(expr) {
                Some(place) => match place.ty.unqual_top().clone() {
                    CType::Array(elem, _) => BosPtr::Known { place, pointee: *elem },
                    _ => BosPtr::Unknown,
                },
                None => BosPtr::Unknown,
            },
        }
    }

    // The entity a `__builtin_` call lowers to: the plain function (or the
    // libgcc helper behind a bit builtin), created on first use with the
    // builtin's prototype so a later user declaration composites with it.
    fn builtin_func_id(&mut self, plain: &str, sig: &QFuncTy, span: &Span) -> (FuncId, QFuncTy) {
        if let Some(&id) = self.extern_funcs.get(plain) {
            let ty = self
                .qual_funcs
                .get(&id)
                .cloned()
                .unwrap_or_else(|| sig.clone());
            return (id, ty);
        }
        let (_, id) = self.info.insert_func(
            plain.to_owned(),
            erase_func_ty(sig),
            Linkage::External,
            false,
            false,
            true,
            false,
            span.clone(),
        );
        self.extern_funcs.insert(plain.to_owned(), id);
        self.qual_funcs.insert(id, sig.clone());
        (id, sig.clone())
    }

    // `__builtin_bswap16/32/64` and `__builtin_clz/ctz/ffs/popcount/parity`
    // (+ `l`/`ll`): (parameter type, return type, inline op).
    fn int_builtin_spec(name: &str) -> Option<(IntTy, IntTy, BitOp)> {
        use BitOp::*;
        use IntTy::*;
        Some(match name {
            "__builtin_bswap16" => (UShort, UShort, Bswap16),
            "__builtin_bswap32" => (UInt, UInt, Bswap32),
            "__builtin_bswap64" => (ULong, ULong, Bswap64),
            "__builtin_bswap128" => (UInt128, UInt128, Bswap128),
            "__builtin_clz" => (UInt, Int, Clz32),
            "__builtin_clzl" => (ULong, Int, Clz64),
            "__builtin_clzll" => (ULongLong, Int, Clz64),
            "__builtin_ctz" => (UInt, Int, Ctz32),
            "__builtin_ctzl" => (ULong, Int, Ctz64),
            "__builtin_ctzll" => (ULongLong, Int, Ctz64),
            "__builtin_ffs" => (Int, Int, Ffs32),
            "__builtin_ffsl" => (Long, Int, Ffs64),
            "__builtin_ffsll" => (LongLong, Int, Ffs64),
            "__builtin_popcount" => (UInt, Int, Popcount32),
            "__builtin_popcountl" => (ULong, Int, Popcount64),
            "__builtin_popcountll" => (ULongLong, Int, Popcount64),
            "__builtin_parity" => (UInt, Int, Parity32),
            "__builtin_parityl" => (ULong, Int, Parity64),
            "__builtin_parityll" => (ULongLong, Int, Parity64),
            _ => return None,
        })
    }

    fn eval_bit_op(op: BitOp, param_ty: IntTy, v: i128) -> Option<i128> {
        let width = param_ty.bits();
        let mask = if width >= 64 {
            u64::MAX
        } else {
            (1u64 << width) - 1
        };
        let x = (v as u64) & mask;
        Some(match op {
            BitOp::Bswap16 => i128::from(((x & 0xff) << 8) | ((x >> 8) & 0xff)),
            BitOp::Bswap32 => i128::from((x as u32).swap_bytes()),
            BitOp::Bswap64 => i128::from(x.swap_bytes()),
            BitOp::Bswap128 => (v as u128).swap_bytes() as i128,
            BitOp::Clz32 | BitOp::Clz64 => {
                if x == 0 {
                    return None;
                }
                i128::from(width) - i128::from(64 - x.leading_zeros())
            }
            BitOp::Ctz32 | BitOp::Ctz64 => {
                if x == 0 {
                    return None;
                }
                i128::from(x.trailing_zeros())
            }
            BitOp::Ffs32 | BitOp::Ffs64 => {
                if x == 0 {
                    0
                } else {
                    i128::from(x.trailing_zeros()) + 1
                }
            }
            BitOp::Popcount32 | BitOp::Popcount64 => i128::from(x.count_ones()),
            BitOp::Parity32 | BitOp::Parity64 => i128::from(x.count_ones() % 2),
        })
    }

    fn check_int_builtin(
        &mut self,
        name: &str,
        args: Vec<Expr>,
        span: &Span,
    ) -> Result<CheckedOptVal> {
        let (param_ty, ret_ty, op) =
            Self::int_builtin_spec(name).expect("is_builtin_name gates dispatch");
        if args.len() != 1 {
            return Err(span.clone().into_error(anyhow!(
                "`{name}` takes 1 argument(s), but {} given",
                args.len()
            )));
        }
        let raw = self.check_val(args.into_iter().next().unwrap())?;
        let folded = match &raw.const_val {
            ConstVal::Known(v) => Self::eval_bit_op(op, param_ty, *v),
            _ => None,
        };
        if let Some(v) = folded
            && (!self.runtime_fenv() || matches!(raw.val.kind(), ValExprKind::IntLit(_)))
        {
            return Ok(CheckedOptVal::Val(CheckedVal::int(
                ValExpr::int_lit(v, ret_ty, span.clone()),
                ConstVal::Known(v),
            )));
        }
        // Convert the argument to the builtin's own parameter type first so
        // any wider argument's high bits are dropped.
        let param = self.convert_assign(&CType::Int(param_ty), raw)?;
        let result = ValExpr::bit_op(op, param.val, ret_ty, span.clone());
        Ok(CheckedOptVal::Val(CheckedVal::int(
            result,
            folded.map_or(ConstVal::NotIce, ConstVal::Known),
        )))
    }

    // gcc's pure and constant builtins, and the library builtins of
    // `library_builtin` (dispatched by `check_call`); `is_builtin_name`
    // gates entry so unknown `__builtin_` names stay undeclared calls.
    fn check_generic_bit_builtin(
        &mut self,
        name: &str,
        op: GenericBitBuiltin,
        args: Vec<Expr>,
        span: &Span,
    ) -> Result<CheckedOptVal> {
        use GenericBitBuiltin::*;
        let stdc = name.starts_with("__builtin_stdc_");
        let rotation = matches!(op, RotateLeft | RotateRight);
        let optional = !stdc && matches!(op, Clz | Ctz);
        let count = if rotation { 2 } else { 1 };
        if args.len() != count && !(optional && args.len() == 2) {
            return Err(span
                .clone()
                .into_error(anyhow!("wrong number of arguments to `{name}`")));
        }
        let mut args = args.into_iter();
        let fixed = match name {
            "__builtin_clrsb" => Some(IntTy::Int),
            "__builtin_clrsbl" => Some(IntTy::Long),
            "__builtin_clrsbll" => Some(IntTy::LongLong),
            _ => None,
        };
        let arg = self.resolve_selection(args.next().unwrap())?;
        // Enum identity is erased when a scalar value is loaded. Check
        // the type of a place or explicit cast before that conversion.
        if fixed.is_none() {
            let declared_ty = match &arg.kind {
                ExprKind::Ident { .. }
                | ExprKind::Deref { .. }
                | ExprKind::Member { .. }
                | ExprKind::CompoundLit(..) => {
                    let previous = std::mem::replace(&mut self.unevaluated, true);
                    let ty = self.type_uneval_operand(arg.clone(), "typeof");
                    self.unevaluated = previous;
                    ty.ok()
                }
                ExprKind::Cast { ty, .. } => Some(self.resolve_type_name(ty.clone(), &arg.span)?.0),
                _ => None,
            };
            if declared_ty.is_some_and(|ty| matches!(ty.unatomic(), CType::Enum(_))) {
                return Err(span.clone().into_error(anyhow!(
                    "argument 1 in call to `{name}` has enumerated type"
                )));
            }
        }
        let mut x = self.check_val(arg)?;
        let signed = matches!(op, Clrsb | Ffs);
        let ty = if let Some(ty) = fixed {
            x = self.convert_assign(&CType::Int(ty), x)?;
            ty
        } else {
            let error = |reason| {
                span.clone()
                    .into_error(anyhow!("argument 1 in call to `{name}` {reason}"))
            };
            let CType::Int(ty) = x.to_ctype() else {
                return Err(error("does not have integral type"));
            };
            if ty == IntTy::Bool {
                return Err(error("has boolean type"));
            }
            if x.bit_field.map_or(ty.is_signed(), |bits| bits.signed) != signed {
                return Err(error(if signed {
                    "has unsigned type"
                } else {
                    "has signed type"
                }));
            }
            ty
        };
        let extra = args
            .next()
            .map(|arg| {
                let v = self.check_val(arg)?;
                if v.scalar_ty().int().is_none() {
                    return Err(span.clone().into_error(anyhow!(
                        "argument 2 in call to `{name}` does not have integral type"
                    )));
                }
                Ok(convert_val(
                    v,
                    CType::Int(if rotation { IntTy::ULong } else { IntTy::Int }),
                ))
            })
            .transpose()?;
        let ret = match op {
            RotateLeft | RotateRight | Ceil | Floor => ty,
            Single => IntTy::Bool,
            _ if stdc => IntTy::UInt,
            _ => IntTy::Int,
        };
        let width = x.bit_field.map_or(ty.precision(), |bits| bits.width);
        let x = convert_val(x, CType::Int(ty.to_unsigned()));
        let is_known = |arg: &CheckedVal| matches!(arg.const_val, ConstVal::Known(_));
        let mut declarations = Vec::new();
        let mut prepare = |arg: CheckedVal| {
            if let ConstVal::Known(n) = arg.const_val
                && !self.runtime_fenv()
            {
                return ValExpr::int_lit(n, arg.scalar_ty().int().unwrap(), span.clone());
            }
            if let Some((func, _)) = self.current_func {
                let scalar = arg.scalar_ty();
                let obj = self.info.insert_local(
                    func,
                    String::new(),
                    ObjectTy::Scalar(erase_scalar(&arg.to_ctype())),
                    span.clone(),
                );
                declarations.push(LocalDecl::scalar(obj, scalar, Some(arg.val), span.clone()));
                return ValExpr::load(Place::local(obj), scalar, span.clone());
            }
            arg.val
        };
        let fold = is_known(&x) && extra.as_ref().is_none_or(is_known);
        let x = prepare(x);
        let extra = extra.map(prepare);
        let val = generic_bit_expr(op, x, extra, width, ret, stdc, span);
        if fold
            && declarations.is_empty()
            && let Some(StaticConst::Int(n)) = static_const(&val, self.info.statics())
        {
            return Ok(CheckedOptVal::Val(CheckedVal::int(
                ValExpr::int_lit(n, ret, span.clone()),
                ConstVal::Known(n),
            )));
        }
        Ok(CheckedOptVal::Val(CheckedVal::int(
            with_bounds(declarations, val, span),
            ConstVal::NotIce,
        )))
    }

    fn check_fp_class(
        &mut self,
        builtin: FpClassBuiltin,
        codes: [i128; 5],
        arg: CheckedVal,
        span: &Span,
    ) -> Result<CheckedOptVal> {
        let ty = arg.scalar_ty();
        // x86-64 floating object representations, split at the upper word
        // for x87 extended and IEEE binary128. The x87 integer bit is implicit
        // in the classification of valid values, so exclude it from the fraction.
        let (word, offset, exp, fraction, low_fraction): (IntTy, u64, u64, u64, u64) = match ty {
            ScalarTy::Float16 => (IntTy::UShort, 0, 0x7c00, 0x03ff, 0),
            ScalarTy::Float | ScalarTy::Float32 => (IntTy::UInt, 0, 0x7f80_0000, 0x007f_ffff, 0),
            ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => (
                IntTy::ULong,
                0,
                0x7ff0_0000_0000_0000,
                0x000f_ffff_ffff_ffff,
                0,
            ),
            ScalarTy::LongDouble | ScalarTy::Float64x => {
                (IntTy::UShort, 8, 0x7fff, 0, 0x7fff_ffff_ffff_ffff)
            }
            ScalarTy::Float128 => (
                IntTy::ULong,
                8,
                0x7fff_0000_0000_0000,
                0x0000_ffff_ffff_ffff,
                u64::MAX,
            ),
            _ => unreachable!("validated floating argument"),
        };
        let result = |n| {
            Ok(CheckedOptVal::Val(CheckedVal::int(
                ValExpr::int_lit(n, IntTy::Int, span.clone()),
                ConstVal::Known(n),
            )))
        };
        let bits = match static_const(&arg.val, self.info.statics()) {
            Some(StaticConst::Float(x)) => Some(match ty {
                ScalarTy::Float16 => u128::from(crate::types::F16::from_f64(x).0),
                ScalarTy::Float | ScalarTy::Float32 => u128::from((x as f32).to_bits()),
                _ => u128::from(x.to_bits()),
            }),
            Some(StaticConst::LongDouble(x)) => {
                Some((u128::from(x.sign_exp) << 64) | u128::from(x.mant))
            }
            Some(StaticConst::Float128(x)) => Some(x),
            _ => None,
        };
        let sign = 1u64 << (word.bits() - 1);
        if let Some(bits) = bits {
            let upper = (bits >> (8 * offset)) as u64;
            let exponent = upper & exp;
            let has_fraction = (upper & fraction) | (bits as u64 & low_fraction) != 0;
            let class = match (exponent, has_fraction) {
                (e, true) if e == exp => 0,
                (e, false) if e == exp => 1,
                (_, _) if exponent != 0 => 2,
                (0, true) => 3,
                _ => 4,
            };
            return result(match builtin {
                FpClassBuiltin::Classify => codes[class],
                FpClassBuiltin::Nan => i128::from(class == 0),
                FpClassBuiltin::Inf | FpClassBuiltin::InfSign => {
                    i128::from(class == 1) * if upper & sign == 0 { 1 } else { -1 }
                }
                FpClassBuiltin::Finite => i128::from(class >= 2),
                FpClassBuiltin::Normal => i128::from(class == 2),
            });
        }
        let Some((func, _)) = self.current_func else {
            let effects = VoidExpr::discard(arg.val, span.clone());
            let zero = ValExpr::int_lit(0, IntTy::Int, span.clone());
            return Ok(CheckedOptVal::Val(CheckedVal::int(
                ValExpr::comma(effects, zero, span.clone()),
                ConstVal::NotIce,
            )));
        };
        let obj = self.info.insert_local(
            func,
            String::new(),
            ObjectTy::Scalar(erase_scalar(&arg.to_ctype())),
            span.clone(),
        );
        let decl = LocalDecl::scalar(obj, ty, Some(arg.val), span.clone());
        let load = |offset, ty| {
            ValExpr::load(
                Place::member(Place::local(obj), offset),
                ScalarTy::Int(ty),
                span.clone(),
            )
        };
        let masked_cmp = |raw: ValExpr, mask: u64, pred, bound| {
            let ty = raw.ty().int().unwrap();
            let literal = |n: u64| ValExpr::int_lit(i128::from(n), ty, span.clone());
            let masked = ValExpr::int_bin(IBinOp::And, raw, literal(mask), span.clone());
            ValExpr::cmp(pred, masked, literal(bound), span.clone())
        };
        let high = || load(offset, word);
        let special = || masked_cmp(high(), exp, IPred::Eq, exp);
        let tiny = || masked_cmp(high(), exp, IPred::Eq, 0);
        let mantissa = || {
            if low_fraction == 0 {
                masked_cmp(high(), fraction, IPred::Ne, 0)
            } else {
                let low = masked_cmp(load(0, IntTy::ULong), low_fraction, IPred::Ne, 0);
                if fraction == 0 {
                    low
                } else {
                    let high = masked_cmp(high(), fraction, IPred::Ne, 0);
                    ValExpr::logic(LogicOp::Or, high, low, span.clone())
                }
            }
        };
        let lit = |n| ValExpr::int_lit(n, IntTy::Int, span.clone());
        let cond = |test, yes, no| ValExpr::cond(test, yes, no, span.clone());
        let tail = match builtin {
            FpClassBuiltin::Classify => {
                let special_code = cond(mantissa(), lit(codes[0]), lit(codes[1]));
                let tiny_code = cond(mantissa(), lit(codes[3]), lit(codes[4]));
                cond(
                    special(),
                    special_code,
                    cond(tiny(), tiny_code, lit(codes[2])),
                )
            }
            FpClassBuiltin::Nan => cond(special(), mantissa(), lit(0)),
            FpClassBuiltin::Inf => cond(special(), cond(mantissa(), lit(0), lit(1)), lit(0)),
            FpClassBuiltin::InfSign => {
                let negative = masked_cmp(high(), sign, IPred::Ne, 0);
                cond(
                    special(),
                    cond(mantissa(), lit(0), cond(negative, lit(-1), lit(1))),
                    lit(0),
                )
            }
            FpClassBuiltin::Finite => cond(special(), lit(0), lit(1)),
            FpClassBuiltin::Normal => cond(special(), lit(0), cond(tiny(), lit(0), lit(1))),
        };
        Ok(CheckedOptVal::Val(CheckedVal::int(
            with_bounds(vec![decl], tail, span),
            ConstVal::NotIce,
        )))
    }

    fn check_clear_padding(&mut self, arg: Expr, span: &Span) -> Result<CheckedOptVal> {
        let ptr = self.check_val(arg)?;
        let error = |reason| {
            span.clone()
                .into_error(anyhow!("argument 1 to `__builtin_clear_padding` {reason}"))
        };
        let CType::Ptr(target) = ptr.to_ctype() else {
            return Err(error("must be a pointer"));
        };
        let mut elem = &*target;
        while let CType::Array(inner, _) | CType::Vla(inner, _) = elem.unqual_top() {
            if elem.quals().contains(Quals::CONST) {
                return Err(error("points to a const-qualified type"));
            }
            elem = inner;
        }
        if elem.quals().contains(Quals::CONST) {
            return Err(error("points to a const-qualified type"));
        }
        if elem.is_atomic() {
            return Err(error("points to an atomic type"));
        }
        if elem.layout().is_none()
            || matches!(
                target.unqual_top(),
                CType::Array(_, None) | CType::Vla(_, None)
            )
        {
            return Err(error("points to incomplete type"));
        }
        padding_validate_type(&target, span)?;

        let expr = if let Some((func, _)) = self.current_func {
            let obj = self.info.insert_local(
                func,
                String::new(),
                ObjectTy::Scalar(erase_scalar(&CType::Ptr(target.clone()))),
                span.clone(),
            );
            let addr = ValExpr::load(Place::local(obj), ScalarTy::Ptr, span.clone());
            let mut stmts = self.clear_padding_stmts(func, &target, addr, false, span)?;
            if stmts.is_empty() {
                VoidExpr::discard(ptr.val, span.clone())
            } else {
                let decl = LocalDecl::scalar(obj, ScalarTy::Ptr, Some(ptr.val), span.clone());
                stmts.insert(0, checked::Stmt::decls(vec![decl], span.clone()));
                VoidExpr::stmt_expr(stmts, span.clone())
            }
        } else {
            // File scope can see a void expression in an unevaluated context.
            VoidExpr::discard(ptr.val, span.clone())
        };
        Ok(CheckedOptVal::Void(CheckedVoid {
            expr,
            const_void: ConstVoid::NotIce,
        }))
    }

    fn clear_padding_stmts(
        &mut self,
        func: FuncId,
        ty: &CType,
        addr: ValExpr,
        volatile: bool,
        span: &Span,
    ) -> Result<Vec<checked::Stmt>> {
        let volatile = volatile || ty.quals().contains(Quals::VOLATILE);
        if padding_has_full_representation(ty) {
            return Ok(Vec::new());
        }
        let size_ty = ScalarTy::Int(SIZE_T);
        let size_lit = |size: u64| ValExpr::int_lit(i128::from(size), SIZE_T, span.clone());
        let repeat = match ty.unqual_top() {
            CType::Array(elem, Some(n)) => Some((elem, size_lit(*n))),
            CType::Vla(elem, Some(bound)) => Some((
                elem,
                ValExpr::load(Place::local(*bound), size_ty, span.clone()),
            )),
            _ => None,
        };
        if let Some((elem, count)) = repeat {
            return self.padding_loop(func, count, span, |this, index| {
                let stride = this.runtime_size(elem, span)?;
                let off = ValExpr::int_bin(IBinOp::Mul, index, stride, span.clone());
                let element = padding_address(&addr, off, span);
                this.clear_padding_stmts(func, elem, element, volatile, span)
            });
        }

        let mut stmts = Vec::new();
        let mut live = Vec::new();
        if let CType::Record(record) = ty.unqual_top()
            && record.0.kind == RecordKind::Struct
        {
            for member in &record.0.def().unwrap().members {
                let start = u128::from(member.offset) * 8;
                if let Some(bits) = member.bits {
                    if !member.is_unnamed_bit_field() {
                        let start = start + u128::from(bits.shift);
                        live.push((start, start + u128::from(bits.width)));
                    }
                } else {
                    let member_addr = padding_address(&addr, size_lit(member.offset), span);
                    stmts.extend(self.clear_padding_stmts(
                        func,
                        &member.ty,
                        member_addr,
                        volatile,
                        span,
                    )?);
                    live.push((start, start + padding_object_bits(&member.ty)));
                }
            }
        } else {
            padding_live_bits(ty, 0, &mut live);
        }

        // Merge gaps touching the same byte so every partial byte is
        // read and written once, even with several adjacent bit-fields.
        let mut masks = BTreeMap::<u64, u8>::new();
        let mut cursor = 0;
        live.sort_unstable();
        let end = padding_object_bits(ty);
        for (next, covered) in live.into_iter().chain([(end, end)]) {
            let mut lo = cursor;
            cursor = cursor.max(covered);
            if lo >= next {
                continue;
            }
            if lo % 8 != 0 {
                let hi = next.min(lo.next_multiple_of(8));
                *masks.entry((lo / 8) as u64).or_default() |=
                    (((1u16 << (hi - lo)) - 1) << (lo % 8)) as u8;
                lo = hi;
            }
            let full_end = next / 8 * 8;
            if lo < full_end {
                let start = (lo / 8) as u64;
                let count = ((full_end - lo) / 8) as u64;
                if count <= 8 {
                    stmts.extend((start..start + count).map(|offset| {
                        padding_store(
                            padding_address(&addr, size_lit(offset), span),
                            0xff,
                            volatile,
                            span,
                        )
                    }));
                } else {
                    let base = padding_address(&addr, size_lit(start), span);
                    stmts.extend(self.padding_loop(func, size_lit(count), span, |_, index| {
                        Ok(vec![padding_store(
                            padding_address(&base, index, span),
                            0xff,
                            volatile,
                            span,
                        )])
                    })?);
                }
                lo = full_end;
            }
            if lo < next {
                *masks.entry((lo / 8) as u64).or_default() |= ((1u16 << (next - lo)) - 1) as u8;
            }
        }
        stmts.extend(masks.into_iter().map(|(offset, mask)| {
            padding_store(
                padding_address(&addr, size_lit(offset), span),
                mask,
                volatile,
                span,
            )
        }));
        Ok(stmts)
    }

    fn padding_loop(
        &mut self,
        func: FuncId,
        count: ValExpr,
        span: &Span,
        body: impl FnOnce(&mut Self, ValExpr) -> Result<Vec<checked::Stmt>>,
    ) -> Result<Vec<checked::Stmt>> {
        let ty = ScalarTy::Int(SIZE_T);
        let obj = self.info.insert_local(
            func,
            String::new(),
            ObjectTy::Scalar(ScalarCType::Int(SIZE_T)),
            span.clone(),
        );
        let index = || ValExpr::load(Place::local(obj), ty, span.clone());
        let body = body(self, index())?;
        if body.is_empty() {
            return Ok(body);
        }
        let lit = |n| ValExpr::int_lit(n, SIZE_T, span.clone());
        let init = LocalDecl::scalar(obj, ty, Some(lit(0)), span.clone());
        let cond = ValExpr::cmp(IPred::ULt, index(), count, span.clone());
        let next = ValExpr::int_bin(IBinOp::Add, index(), lit(1), span.clone());
        let update = ValExpr::assign(Place::local(obj), next, span.clone());
        let step = VoidExpr::discard(update, span.clone());
        Ok(vec![checked::Stmt::for_(
            self.next_loop_id(),
            Some(ForInit::Decls(vec![init])),
            Some(cond),
            Some(step),
            checked::Stmt::compound(body, span.clone()),
            span.clone(),
        )])
    }

    fn check_builtin_call(
        &mut self,
        name: &str,
        args: Vec<Expr>,
        span: &Span,
    ) -> Result<CheckedOptVal> {
        if let Some((op, predicate, param)) = Self::overflow_builtin_spec(name) {
            return self.check_overflow_builtin(name, args, op, predicate, param, span);
        }
        self.warn_string_overflow(name, &args, span);
        if let Some(op) = generic_bit_builtin(name) {
            return self.check_generic_bit_builtin(name, op, args, span);
        }
        let arity = |want: usize, args: &[Expr]| -> Result<()> {
            if args.len() != want {
                return Err(span.clone().into_error(anyhow!(
                    "`{name}` takes {want} argument(s), but {} given",
                    args.len()
                )));
            }
            Ok(())
        };
        if let Some((class, fixed)) = fp_class_builtin(name) {
            let classify = class == FpClassBuiltin::Classify;
            arity(if classify { 6 } else { 1 }, &args)?;
            let mut args = args.into_iter();
            let mut codes = [0; 5];
            if classify {
                for (i, code) in codes.iter_mut().enumerate() {
                    let arg = self.check_unevaluated_val(args.next().unwrap())?;
                    let arg = self.convert_assign(&CType::Int(IntTy::Int), arg)?;
                    let n = match arg.const_val {
                        ConstVal::Known(n) => Some(n),
                        _ => match static_const(&arg.val, self.info.statics()) {
                            Some(StaticConst::Int(n)) => Some(n),
                            _ => None,
                        },
                    };
                    *code = n.ok_or_else(|| {
                        span.clone().into_error(anyhow!(
                            "non-const integer argument {} in call to `{name}`",
                            i + 1
                        ))
                    })?;
                }
            }
            let mut arg = self.check_val(args.next().unwrap())?;
            if let Some(ty) = fixed {
                arg = self.convert_assign(&float_ctype(ty), arg)?;
            } else if !arg.scalar_ty().is_float() {
                return Err(span
                    .clone()
                    .into_error(anyhow!("non-floating-point argument in call to `{name}`")));
            }
            return self.check_fp_class(class, codes, arg, span);
        }
        match name {
            "__builtin_classify_type" => {
                if args.is_empty() {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("`{name}` requires an operand")));
                }
                let unevaluated = self.unevaluated || args.len() == 1;
                let previous = std::mem::replace(&mut self.unevaluated, unevaluated);
                let checked: Result<Vec<_>> = args
                    .into_iter()
                    .map(|arg| self.check_maybe_void(arg))
                    .collect();
                self.unevaluated = previous;
                let checked = checked?;
                if checked
                    .iter()
                    .any(|arg| matches!(arg, CheckedOptVal::Void(_)))
                {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("invalid use of void expression")));
                }
                let mut result = classify_type(&opt_ctype(&checked[0]), false, span.clone());
                if !unevaluated {
                    let CheckedOptVal::Val(v) = &mut result else {
                        unreachable!()
                    };
                    for arg in checked.into_iter().rev() {
                        let effect = match arg {
                            CheckedOptVal::Val(v) => VoidExpr::discard(v.val, span.clone()),
                            CheckedOptVal::Agg(a) => VoidExpr::discard_agg(a.expr, span.clone()),
                            CheckedOptVal::Void(_) => unreachable!(),
                        };
                        v.val = ValExpr::comma(effect, v.val.clone(), span.clone());
                    }
                    v.const_val = ConstVal::NotIce;
                }
                Ok(result)
            }
            "__builtin_FUNCTION" => {
                arity(0, &args)?;
                let value = self.current_func.as_ref().map_or_else(Vec::new, |(id, _)| {
                    self.info.funcs()[*id].name().as_bytes().to_vec()
                });
                Ok(self.builtin_source_string(value, span))
            }
            "__builtin_speculation_safe_value" => {
                if !(1..=2).contains(&args.len()) {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("`{name}` takes one or two arguments")));
                }
                let mut args = args.into_iter();
                let mut value = self.check_val(args.next().unwrap())?;
                let mode = |v: &CheckedVal| match v.val_ty() {
                    ValTy::Int(i) if i != IntTy::Bool => Some((i.precision(), i.is_signed())),
                    _ => None,
                };
                let pointer = |v: &CheckedVal| matches!(v.to_ctype(), CType::Ptr(_));
                if !pointer(&value) && mode(&value).is_none() {
                    return Err(span.clone().into_error(anyhow!(
                        "argument 1 to `{name}` must have pointer or integer type"
                    )));
                }
                let fallback = args
                    .next()
                    .map(|expr| {
                        let fallback = self.check_val(expr)?;
                        if !(pointer(&value) && pointer(&fallback)
                            || mode(&value).is_some_and(|m| mode(&fallback) == Some(m)))
                        {
                            return Err(span.clone().into_error(anyhow!(
                                "both arguments to `{name}` must be compatible"
                            )));
                        }
                        Ok(fallback.val)
                    })
                    .transpose()?;
                value.val = ValExpr::speculation_safe(value.val, fallback, span.clone());
                value.const_val = ConstVal::NotIce;
                value.bit_field = None;
                Ok(CheckedOptVal::Val(value))
            }
            "__builtin_clear_padding" => {
                arity(1, &args)?;
                self.check_clear_padding(args.into_iter().next().unwrap(), span)
            }
            "__builtin_object_size" => {
                arity(2, &args)?;
                let mut args = args.into_iter();
                let ptr = args.next().unwrap();
                let otype = self.object_size_type(name, args.next().unwrap(), span)?;
                self.check_object_size(ptr, otype, span, false)
            }
            "__builtin_dynamic_object_size" => {
                if !(1..=2).contains(&args.len()) {
                    return Err(span.clone().into_error(anyhow!(
                        "`{name}` takes 1 or 2 argument(s), but {} given",
                        args.len()
                    )));
                }
                let mut args = args.into_iter();
                let ptr = args.next().unwrap();
                let otype = match args.next() {
                    Some(otype) => self.object_size_type(name, otype, span)?,
                    None => 0,
                };
                self.check_object_size(ptr, otype, span, true)
            }
            "__builtin___memcpy_chk"
            | "__builtin___memmove_chk"
            | "__builtin___mempcpy_chk"
            | "__builtin___memset_chk"
            | "__builtin___strcpy_chk"
            | "__builtin___stpcpy_chk"
            | "__builtin___strncpy_chk"
            | "__builtin___stpncpy_chk"
            | "__builtin___strcat_chk"
            | "__builtin___strncat_chk"
            | "__builtin___sprintf_chk"
            | "__builtin___snprintf_chk"
            | "__builtin___vsprintf_chk"
            | "__builtin___vsnprintf_chk" => self.check_chk_builtin(name, args, span),
            "__builtin_shuffle" => self.check_shuffle(args, span),
            "__builtin_shufflevector" => self.check_shufflevector(args, span),
            "__builtin_prefetch" => {
                let mut args = args.into_iter();
                let Some(addr) = args.next() else {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("`{name}` requires an address")));
                };
                let addr = self.check_val(addr)?;
                let addr = if addr.scalar_ty() == ScalarTy::Ptr {
                    addr
                } else {
                    self.convert_assign(&CType::Ptr(Box::new(CType::Void)), addr)?
                };
                for (idx, hint) in args.enumerate() {
                    let hint = self.check_unevaluated_val(hint)?;
                    if idx < 2 {
                        let (Some(_), Some(value)) =
                            (hint.scalar_ty().int(), hint.const_val.into_ice()?)
                        else {
                            return Err(span.clone().into_error(anyhow!(
                                "argument {} to `{name}` must be an integer constant",
                                idx + 2
                            )));
                        };
                        let max = if idx == 0 { 1 } else { 3 };
                        if !(0..=max).contains(&value) {
                            self.warn_always(
                                span.clone(),
                                format!("argument {} to `{name}` is out of range", idx + 2),
                            );
                        }
                    }
                }
                Ok(CheckedOptVal::Void(CheckedVoid {
                    expr: VoidExpr::discard(addr.val, span.clone()),
                    const_void: ConstVoid::NotIce,
                }))
            }
            "__builtin_frame_address" | "__builtin_return_address" => {
                arity(1, &args)?;
                let depth = self.check_unevaluated_val(args.into_iter().next().unwrap())?;
                let depth = self.convert_assign(&CType::Int(IntTy::UInt), depth)?;
                let Some(depth) = depth.const_val.into_ice()? else {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("depth of `{name}` must be an integer constant")));
                };
                if depth != 0 {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("only depth zero is supported for `{name}`")));
                }
                let mut addr = ValExpr::frame_addr(span.clone());
                if name == "__builtin_return_address" {
                    // The SysV x86-64 prologue saves rbp just below the return address.
                    let offset = ValExpr::int_lit(8, PTRDIFF, span.clone());
                    let slot =
                        ValExpr::ptr_step(addr, offset, PtrStepDir::Add, 1, false, span.clone());
                    addr = ValExpr::load(Place::deref(slot), ScalarTy::Ptr, span.clone());
                }
                Ok(CheckedOptVal::Val(CheckedVal::ptr(
                    addr,
                    CType::Void,
                    false,
                )))
            }
            "__builtin_extract_return_addr" => {
                arity(1, &args)?;
                let addr = self.check_val(args.into_iter().next().unwrap())?;
                // On x86-64 the saved program counter needs no decoding.
                let addr = self.convert_assign(&CType::Ptr(Box::new(CType::Void)), addr)?;
                Ok(CheckedOptVal::Val(addr))
            }
            "__builtin_expect" => {
                arity(2, &args)?;
                let mut args = args.into_iter();
                let value = self.check_val(args.next().unwrap())?;
                let expected = self.check_val(args.next().unwrap())?;
                let value = self.convert_assign(&CType::Int(IntTy::Long), value)?;
                let _ = self.convert_assign(&CType::Int(IntTy::Long), expected)?;
                Ok(CheckedOptVal::Val(value))
            }
            // Identity with a promise: the result is the first argument
            // unchanged; the alignment argument is only type-checked
            // (gcc accepts any integer there, const or not). No codegen
            // consumes the alignment fact today.
            "__builtin_assume_aligned" => {
                arity(2, &args)?;
                let mut args = args.into_iter();
                let value = self.check_val(args.next().unwrap())?;
                let align = self.check_val(args.next().unwrap())?;
                let _ = self.convert_assign(&CType::Int(IntTy::Long), align)?;
                let is_ptr = value.val.ty() == ScalarTy::Ptr;
                if is_ptr {
                    Ok(CheckedOptVal::Val(value))
                } else {
                    let _ = self.convert_assign(&CType::Ptr(Box::new(CType::Void)), value)?;
                    unreachable!("converting a non-pointer to void* must error")
                }
            }
            "__builtin_expect_with_probability" => {
                arity(3, &args)?;
                let mut args = args.into_iter();
                let value = self.check_val(args.next().unwrap())?;
                let expected = self.check_val(args.next().unwrap())?;
                let prob = self.check_val(args.next().unwrap())?;
                let value = self.convert_assign(&CType::Int(IntTy::Long), value)?;
                let _ = self.convert_assign(&CType::Int(IntTy::Long), expected)?;
                let _ = self.convert_assign(&CType::Double, prob)?;
                Ok(CheckedOptVal::Val(value))
            }
            "__builtin_unreachable" | "__builtin_trap" => {
                arity(0, &args)?;
                Ok(CheckedOptVal::Void(CheckedVoid {
                    expr: VoidExpr::trap(span.clone()),
                    const_void: ConstVoid::NotIce,
                }))
            }
            "__builtin_constant_p" => {
                arity(1, &args)?;
                let arg = args.into_iter().next().unwrap();
                // the operand is unevaluated: checking it must not emit it
                let float_const = matches!(
                    arg.kind,
                    ExprKind::FloatLit { .. }
                        | ExprKind::LongDoubleLit { .. }
                        | ExprKind::Imaginary { .. }
                );
                let previous = std::mem::replace(&mut self.unevaluated, true);
                let previous_probe = std::mem::replace(&mut self.checking_constant_p, true);
                // GCC folds literal element loads in optimized runtime code.
                let probe = ConstantProbe {
                    fold_string_loads: self.optimize
                        && !previous
                        && !self.in_static_initializer
                        && self.static_init == StaticInit::None,
                    fenv: self.runtime_fenv(),
                };
                let checked = self.check_operand(arg);
                self.checking_constant_p = previous_probe;
                self.unevaluated = previous;
                let folds = match checked? {
                    Operand::Real(v) => {
                        let statics = self.info.statics();
                        let folds = matches!(v.const_val, ConstVal::Known(_))
                            || match fold_const(&v.val, statics, Some(probe)) {
                                Some(StaticConst::Addr(RelocTarget::Global(id), 0)) => {
                                    statics[id].is_string_literal()
                                }
                                Some(StaticConst::Addr(..) | StaticConst::LabelDiff { .. })
                                | None => false,
                                _ => true,
                            };
                        // No front-end answer: at -O2 gcc's own folding
                        // (our SCCP after inlining, in
                        // `resolve_object_sizes`) decides whether this
                        // operand is a compile-time constant — a local
                        // load SCCP can prove constant folds, any other
                        // runtime operand does not. Side-effecting
                        // shapes never probe (the operand is unevaluated,
                        // but gcc still answers 0 for them).
                        if !folds
                            && self.optimize
                            && !previous
                            && self.static_init == StaticInit::None
                            && ((self.inline_builtin_context()
                                && v.scalar_ty().int().is_some()
                                && object_size_operand(&v.val))
                                || constant_probeable(&v.val))
                        {
                            return Ok(CheckedOptVal::Val(CheckedVal::int(
                                ValExpr::constant_probe(v.val, span.clone()),
                                ConstVal::NotIce,
                            )));
                        }
                        folds
                    }
                    Operand::Complex(_) => false,
                };
                let v = i128::from(float_const || folds);
                Ok(CheckedOptVal::Val(CheckedVal::int(
                    ValExpr::int_lit(v, IntTy::Int, span.clone()),
                    ConstVal::Known(v),
                )))
            }
            "__builtin_alloca"
            | "__builtin_alloca_with_align"
            | "__builtin_alloca_with_align_and_max" => {
                let count = match name {
                    "__builtin_alloca" => 1,
                    "__builtin_alloca_with_align" => 2,
                    _ => 3,
                };
                arity(count, &args)?;
                let mut args = args.into_iter();
                let size_ty = CType::Int(SIZE_T);
                let size = self.check_val_as(args.next().unwrap(), &size_ty)?;
                let size = self.convert_assign(&size_ty, size)?;
                let constant_size = |this: &mut Self, arg| -> Result<Option<i128>> {
                    let val = this.check_unevaluated_val(arg)?;
                    let val = this.convert_assign(&size_ty, val)?;
                    Ok(match val.const_val {
                        ConstVal::Known(n) => Some(n),
                        _ => match static_const(&val.val, this.info.statics()) {
                            Some(StaticConst::Int(n)) => Some(n),
                            _ => None,
                        },
                    })
                };
                let align = if let Some(align) = args.next() {
                    let max = 8 * i128::from(crate::types::MAX_STACK_ALIGN);
                    let bits = constant_size(self, align)?
                        .filter(|&bits| (8..=max).contains(&bits) && (bits as u64).is_power_of_two())
                        .ok_or_else(|| span.clone().into_error(anyhow!(
                            "second argument to `{name}` must be a constant integer power of 2 between 8 and {max} bits"
                        )))?;
                    (bits / 8) as u32
                } else {
                    16
                };
                if let Some(max) = args.next()
                    && constant_size(self, max)?.is_none()
                {
                    return Err(span.clone().into_error(anyhow!(
                        "third argument to `{name}` must be a constant integer"
                    )));
                }
                let val = ValExpr::alloca(size.val, align, span.clone());
                Ok(CheckedOptVal::Val(CheckedVal::ptr(val, CType::Void, false)))
            }
            "__builtin_inf"
            | "__builtin_huge_val"
            | "__builtin_inff"
            | "__builtin_huge_valf"
            | "__builtin_infl"
            | "__builtin_huge_vall" => {
                arity(0, &args)?;
                let (val, ty) = match name {
                    "__builtin_inff" | "__builtin_huge_valf" => (
                        ValExpr::float_lit(f64::INFINITY, ScalarTy::Float, span.clone()),
                        CType::Float,
                    ),
                    "__builtin_infl" | "__builtin_huge_vall" => (
                        ValExpr::long_double_lit(F80::from_f64(f64::INFINITY), span.clone()),
                        CType::LongDouble,
                    ),
                    _ => (
                        ValExpr::float_lit(f64::INFINITY, ScalarTy::Double, span.clone()),
                        CType::Double,
                    ),
                };
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    ty,
                    ConstVal::NotIce,
                )))
            }
            _ if let Some((val, ty)) = fold_nan_builtin(name, &args, span) => Ok(
                CheckedOptVal::Val(CheckedVal::from_scalar(val, ty, ConstVal::NotIce)),
            ),
            // The `<math.h>` quiet comparisons (7.12.14): glibc's macros
            // expand to these builtins. Both operands undergo the usual
            // arithmetic conversions to a floating common type (an integer
            // operand converts to the other's floating type, as for the
            // relational operators); at least one operand must be floating,
            // as gcc and clang require. Use quiet predicates even for the
            // four relations that also have signaling operators. `islessgreater`
            // is ordered-and-unequal (`ONe`) and `isunordered` is `Uno`.
            "__builtin_isgreater"
            | "__builtin_isgreaterequal"
            | "__builtin_isless"
            | "__builtin_islessequal"
            | "__builtin_islessgreater"
            | "__builtin_isunordered" => {
                arity(2, &args)?;
                let mut args = args.into_iter();
                let l = self.check_val(args.next().unwrap())?;
                let r = self.check_val(args.next().unwrap())?;
                let arithmetic =
                    |v: &CheckedVal| matches!(v.val_ty(), ValTy::Int(_) | ValTy::Float(_));
                let floating = |v: &CheckedVal| matches!(v.val_ty(), ValTy::Float(_));
                if !arithmetic(&l) || !arithmetic(&r) || (!floating(&l) && !floating(&r)) {
                    return Err(span.clone().into_error(anyhow!(
                        "`{name}` requires floating-point operands (got `{}` and `{}`)",
                        l.to_ctype(),
                        r.to_ctype()
                    )));
                }
                let pred = match name {
                    "__builtin_isgreater" => FPred::QGt,
                    "__builtin_isgreaterequal" => FPred::QGe,
                    "__builtin_isless" => FPred::QLt,
                    "__builtin_islessequal" => FPred::QLe,
                    "__builtin_islessgreater" => FPred::ONe,
                    _ => FPred::Uno,
                };
                let ty = float_ctype(float_common(l.scalar_ty(), r.scalar_ty()));
                let l = convert_val(l, ty.clone());
                let r = convert_val(r, ty);
                let val = ValExpr::float_cmp(pred, l.val, r.val, span.clone());
                let const_val = if self.runtime_fenv() {
                    ConstVal::NotIce
                } else {
                    match static_const(&val, self.info.statics()) {
                        Some(StaticConst::Int(v)) => ConstVal::Known(v),
                        _ => ConstVal::NotIce,
                    }
                };
                Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)))
            }
            // glibc's `__signbit` returns the sign byte (0x80), but the
            // builtin (and C's `signbit`) must yield exactly 0 or 1:
            // call the plain function, then normalize with `!= 0`
            "__builtin_signbit" | "__builtin_signbitf" | "__builtin_signbitl" => {
                arity(1, &args)?;
                let (plain, qsig) =
                    Self::library_builtin(name).expect("signbit is a library builtin");
                let (id, visible) = self.builtin_func_id(plain, &qsig, span);
                let sig = visible.func_ty();
                let what = format!("`{name}`");
                let call_ty = erase_func_ty(&visible);
                let called = self.finish_call(
                    Callee::Direct(id, call_ty),
                    &sig,
                    &what,
                    args,
                    span.clone(),
                    None,
                )?;
                let CheckedOptVal::Val(v) = called else {
                    unreachable!("signbit returns int");
                };
                let val = ValExpr::cmp(
                    IPred::Ne,
                    v.val,
                    ValExpr::int_lit(0, IntTy::Int, span.clone()),
                    span.clone(),
                );
                Ok(CheckedOptVal::Val(CheckedVal::int(val, ConstVal::NotIce)))
            }
            _ if let Some((part, real)) =
                name.strip_prefix("__builtin_").and_then(complex_part_fn) =>
            {
                arity(1, &args)?;
                let arg = args.into_iter().next().expect("one argument");
                self.check_complex_part_call(part, real, arg, span.clone())
            }
            // `__builtin_complex(re, im)`: the complex value of two real
            // floating operands of one type, whatever their signs (the
            // `CMPLX` macros of 7.3.9.3 need it)
            "__builtin_complex" => {
                arity(2, &args)?;
                let mut args = args.into_iter();
                let re = self.check_val(args.next().unwrap())?;
                let im = self.check_val(args.next().unwrap())?;
                if !re.scalar_ty().is_float() || re.to_ctype() != im.to_ctype() {
                    return Err(span.clone().into_error(anyhow!(
                        "`__builtin_complex` needs two operands of one real floating type (have `{}` and `{}`)",
                        re.to_ctype(),
                        im.to_ctype()
                    )));
                }
                let real = re.scalar_ty();
                let make = ComplexKind::Make { re: re.val, im: im.val };
                let expr = AggExpr::complex(make, real, span.clone());
                Ok(CheckedOptVal::Agg(CheckedAgg {
                    expr,
                    ty: complex_of(real),
                }))
            }
            _ if Self::int_builtin_spec(name).is_some() => self.check_int_builtin(name, args, span),
            _ => {
                let (plain, qsig) =
                    Self::library_builtin(name).expect("is_builtin_name gates dispatch");
                let (id, visible) = self.builtin_func_id(plain, &qsig, span);
                let mut sig = visible.func_ty();
                // as in `check_call` for a declared function
                sig.varargs = sig.varargs || !visible.prototyped;
                if visible.kr && visible.prototyped {
                    sig.params = sig.params.iter().map(promoted_param_ty).collect();
                }
                let what = format!("`{name}`");
                let call_ty = erase_func_ty(&visible);
                self.finish_call(
                    Callee::Direct(id, call_ty),
                    &sig,
                    &what,
                    args,
                    span.clone(),
                    None,
                )
            }
        }
    }

    fn atomic_fetch_spec(name: &str) -> Option<(AtomicFetchOp, bool, bool, bool)> {
        // (op, fetch_first, has_memorder, scale_ptr)
        use AtomicFetchOp::*;
        Some(match name {
            "__atomic_fetch_add" => (Add, true, true, false),
            "__atomic_fetch_sub" => (Sub, true, true, false),
            "__atomic_fetch_and" => (And, true, true, false),
            "__atomic_fetch_or" => (Or, true, true, false),
            "__atomic_fetch_xor" => (Xor, true, true, false),
            "__atomic_fetch_nand" => (Nand, true, true, false),
            "__atomic_add_fetch" => (Add, false, true, false),
            "__atomic_sub_fetch" => (Sub, false, true, false),
            "__atomic_and_fetch" => (And, false, true, false),
            "__atomic_or_fetch" => (Or, false, true, false),
            "__atomic_xor_fetch" => (Xor, false, true, false),
            "__atomic_nand_fetch" => (Nand, false, true, false),
            "__c11_atomic_fetch_add" => (Add, true, true, true),
            "__c11_atomic_fetch_sub" => (Sub, true, true, true),
            "__sync_fetch_and_add" => (Add, true, false, false),
            "__sync_fetch_and_sub" => (Sub, true, false, false),
            "__sync_fetch_and_and" => (And, true, false, false),
            "__sync_fetch_and_or" => (Or, true, false, false),
            "__sync_fetch_and_xor" => (Xor, true, false, false),
            "__sync_fetch_and_nand" => (Nand, true, false, false),
            "__sync_add_and_fetch" => (Add, false, false, false),
            "__sync_sub_and_fetch" => (Sub, false, false, false),
            "__sync_and_and_fetch" => (And, false, false, false),
            "__sync_or_and_fetch" => (Or, false, false, false),
            "__sync_xor_and_fetch" => (Xor, false, false, false),
            "__sync_nand_and_fetch" => (Nand, false, false, false),
            _ => return None,
        })
    }

    pub(crate) fn is_atomic_builtin(name: &str) -> bool {
        Self::atomic_fetch_spec(name).is_some()
            || matches!(
                name,
                "__atomic_load_n"
                    | "__atomic_load"
                    | "__atomic_store_n"
                    | "__atomic_store"
                    | "__atomic_exchange_n"
                    | "__atomic_exchange"
                    | "__atomic_compare_exchange_n"
                    | "__atomic_compare_exchange"
                    | "__atomic_thread_fence"
                    | "__atomic_signal_fence"
                    | "__atomic_test_and_set"
                    | "__atomic_clear"
                    | "__atomic_is_lock_free"
                    | "__atomic_always_lock_free"
                    | "__sync_val_compare_and_swap"
                    | "__sync_bool_compare_and_swap"
                    | "__sync_lock_test_and_set"
                    | "__sync_lock_release"
                    | "__sync_synchronize"
            )
    }

    fn check_atomic_order(
        &mut self,
        expr: Expr,
        name: &str,
    ) -> Result<(AtomicOrder, Option<VoidExpr>)> {
        let span = expr.span.clone();
        let v = self.check_val(expr)?;
        if v.scalar_ty().int().is_none() {
            return Err(span.into_error(anyhow!(
                "memory order argument to `{name}` must have integer type"
            )));
        }
        if let ConstVal::Known(k) = v.const_val {
            let order = match k & 0xffff {
                0 => AtomicOrder::Relaxed,
                1 => AtomicOrder::Consume,
                2 => AtomicOrder::Acquire,
                3 => AtomicOrder::Release,
                4 => AtomicOrder::AcqRel,
                _ => AtomicOrder::SeqCst,
            };
            let se = (!matches!(v.val.kind(), ValExprKind::IntLit(_)))
                .then(|| VoidExpr::discard(v.val, span));
            Ok((order, se))
        } else {
            Ok((AtomicOrder::SeqCst, Some(VoidExpr::discard(v.val, span))))
        }
    }

    fn check_atomic_ptr(
        &mut self,
        expr: Expr,
        name: &str,
        writable: bool,
    ) -> Result<(ValExpr, CType, Layout)> {
        let span = expr.span.clone();
        let v = self.check_val(expr)?;
        let ValTy::Ptr(pointee) = v.val_ty() else {
            return Err(span.into_error(anyhow!("first argument to `{name}` must be a pointer")));
        };
        let pointee = pointee.clone();
        if writable
            && (pointee.quals().contains(Quals::CONST)
                || pointee.record().is_some_and(|r| r.0.has_const_member()))
        {
            return Err(span.into_error(anyhow!("cannot modify read-only object in `{name}`")));
        }
        if matches!(pointee.unatomic(), CType::Array(..) | CType::Func(_)) {
            return Err(span.into_error(anyhow!("invalid pointer target `{pointee}` in `{name}`")));
        }
        let Some(layout) = pointee.layout() else {
            return Err(span.into_error(anyhow!(
                "pointer to incomplete type `{pointee}` in `{name}`"
            )));
        };
        Ok((v.val, pointee, layout))
    }

    fn check_atomic_peer_ptr(
        &mut self,
        expr: Expr,
        expected: &CType,
        name: &str,
        writable: bool,
    ) -> Result<ValExpr> {
        let span = expr.span.clone();
        let v = self.check_val(expr)?;
        let ValTy::Ptr(pointee) = v.val_ty() else {
            return Err(span.into_error(anyhow!("argument to `{name}` must be a pointer")));
        };
        let pointee = pointee.clone();
        if writable && pointee.quals().contains(Quals::CONST) {
            return Err(span.into_error(anyhow!(
                "cannot write through pointer to `const` in `{name}`"
            )));
        }
        if *pointee.unatomic() != CType::Void {
            let same_size = pointee.layout().map(|l| l.size) == expected.layout().map(|l| l.size);
            if !same_size
                || !pointee
                    .unatomic()
                    .compatible_ignoring_quals(expected.unatomic())
            {
                return Err(span.into_error(anyhow!(
                    "incompatible pointer type `{pointee} *` in `{name}` (expected `{expected} *`)"
                )));
            }
        }
        Ok(v.val)
    }

    fn check_atomic_byte_ptr(&mut self, expr: Expr, name: &str) -> Result<ValExpr> {
        let span = expr.span.clone();
        let v = self.check_val(expr)?;
        let ValTy::Ptr(pointee) = v.val_ty() else {
            return Err(span.into_error(anyhow!("first argument to `{name}` must be a pointer")));
        };
        if pointee.quals().contains(Quals::CONST) {
            return Err(span.into_error(anyhow!("cannot modify read-only object in `{name}`")));
        }
        Ok(v.val)
    }

    fn check_atomic_builtin(
        &mut self,
        name: &str,
        args: Vec<Expr>,
        span: &Span,
    ) -> Result<CheckedOptVal> {
        let nargs = args.len();
        let arity = |want: usize| -> Result<()> {
            if nargs != want {
                return Err(span.clone().into_error(anyhow!(
                    "`{name}` takes {want} argument(s), but {nargs} given"
                )));
            }
            Ok(())
        };
        let chain_se = |a: Option<VoidExpr>, b: Option<VoidExpr>| -> Option<VoidExpr> {
            match (a, b) {
                (Some(x), Some(y)) => Some(VoidExpr::comma(x, y, span.clone())),
                (a, b) => a.or(b),
            }
        };
        let void_res = |expr: VoidExpr, se: Option<VoidExpr>| -> Result<CheckedOptVal> {
            let expr = match se {
                Some(s) => VoidExpr::comma(s, expr, span.clone()),
                None => expr,
            };
            Ok(CheckedOptVal::Void(CheckedVoid {
                expr,
                const_void: ConstVoid::NotIce,
            }))
        };
        let val_res = |expr: ValExpr, ty: CType, se: Option<VoidExpr>| -> Result<CheckedOptVal> {
            let expr = match se {
                Some(s) => ValExpr::comma(s, expr, span.clone()),
                None => expr,
            };
            Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                expr,
                ty,
                ConstVal::NotIce,
            )))
        };
        let agg_res = |expr: AggExpr, ty: CType, se: Option<VoidExpr>| -> Result<CheckedOptVal> {
            let expr = match se {
                Some(s) => AggExpr::comma(s, expr, span.clone()),
                None => expr,
            };
            Ok(CheckedOptVal::Agg(CheckedAgg { expr, ty }))
        };
        let mut it = args.into_iter();
        match name {
            "__atomic_load_n" => {
                arity(2)?;
                let (ptr, pointee, layout) =
                    self.check_atomic_ptr(it.next().unwrap(), name, false)?;
                let (order, se) = self.check_atomic_order(it.next().unwrap(), name)?;
                let val_ty = pointee.unatomic().clone();
                // structures and (beyond gcc, as <stdatomic.h> needs them)
                // complex values too; a complex value has its plain layout
                if val_ty.is_agg_value() {
                    let layout = match val_ty.is_complex() {
                        true => layout_of(&val_ty),
                        false => layout,
                    };
                    agg_res(
                        AggExpr::atomic_load(ptr, layout, order, span.clone()),
                        val_ty,
                        se,
                    )
                } else {
                    let expr =
                        ValExpr::atomic_load(ptr, scalar_ty_of(&val_ty), order, span.clone());
                    val_res(expr, val_ty, se)
                }
            }
            "__atomic_load" => {
                arity(3)?;
                let (ptr, pointee, layout) =
                    self.check_atomic_ptr(it.next().unwrap(), name, false)?;
                let ret = self.check_atomic_peer_ptr(it.next().unwrap(), &pointee, name, true)?;
                let (order, se) = self.check_atomic_order(it.next().unwrap(), name)?;
                void_res(
                    VoidExpr::atomic_load_mem(ptr, ret, layout.size, order, span.clone()),
                    se,
                )
            }
            "__atomic_store_n" => {
                arity(3)?;
                let (ptr, pointee, _) = self.check_atomic_ptr(it.next().unwrap(), name, true)?;
                let val_arg = it.next().unwrap();
                let val_ty = pointee.unatomic().clone();
                let (order, se) = self.check_atomic_order(it.next().unwrap(), name)?;
                let expr = if val_ty.is_agg_value() {
                    VoidExpr::atomic_store_agg(
                        ptr,
                        self.check_agg(val_arg, &val_ty)?,
                        order,
                        span.clone(),
                    )
                } else {
                    let v = convert_assign(&val_ty, self.check_val(val_arg)?)?.val;
                    VoidExpr::atomic_store_val(ptr, v, order, span.clone())
                };
                void_res(expr, se)
            }
            "__atomic_store" => {
                arity(3)?;
                let (ptr, pointee, layout) =
                    self.check_atomic_ptr(it.next().unwrap(), name, true)?;
                let val = self.check_atomic_peer_ptr(it.next().unwrap(), &pointee, name, false)?;
                let (order, se) = self.check_atomic_order(it.next().unwrap(), name)?;
                void_res(
                    VoidExpr::atomic_store_mem(ptr, val, layout.size, order, span.clone()),
                    se,
                )
            }
            "__atomic_exchange_n" => {
                arity(3)?;
                let (ptr, pointee, _) = self.check_atomic_ptr(it.next().unwrap(), name, true)?;
                let val_arg = it.next().unwrap();
                let val_ty = pointee.unatomic().clone();
                let (order, se) = self.check_atomic_order(it.next().unwrap(), name)?;
                if val_ty.is_agg_value() {
                    let agg = self.check_agg(val_arg, &val_ty)?;
                    agg_res(
                        AggExpr::atomic_xchg(ptr, agg, order, span.clone()),
                        val_ty,
                        se,
                    )
                } else {
                    let v = convert_assign(&val_ty, self.check_val(val_arg)?)?.val;
                    val_res(
                        ValExpr::atomic_xchg(ptr, v, order, span.clone()),
                        val_ty,
                        se,
                    )
                }
            }
            "__atomic_exchange" => {
                arity(4)?;
                let (ptr, pointee, layout) =
                    self.check_atomic_ptr(it.next().unwrap(), name, true)?;
                let val = self.check_atomic_peer_ptr(it.next().unwrap(), &pointee, name, false)?;
                let ret = self.check_atomic_peer_ptr(it.next().unwrap(), &pointee, name, true)?;
                let (order, se) = self.check_atomic_order(it.next().unwrap(), name)?;
                void_res(
                    VoidExpr::atomic_xchg_mem(ptr, val, ret, layout.size, order, span.clone()),
                    se,
                )
            }
            "__atomic_compare_exchange_n" | "__atomic_compare_exchange" => {
                arity(6)?;
                let (ptr, pointee, layout) =
                    self.check_atomic_ptr(it.next().unwrap(), name, true)?;
                let exp = self.check_atomic_peer_ptr(it.next().unwrap(), &pointee, name, true)?;
                let des_arg = it.next().unwrap();
                let val_ty = pointee.unatomic().clone();
                let desired = if name == "__atomic_compare_exchange_n" {
                    if val_ty.is_agg_value() {
                        AtomicDesired::Agg(Box::new(self.check_agg(des_arg, &val_ty)?))
                    } else {
                        let v = convert_assign(&val_ty, self.check_val(des_arg)?)?.val;
                        AtomicDesired::Val(Box::new(v))
                    }
                } else {
                    let dp = self.check_atomic_peer_ptr(des_arg, &pointee, name, false)?;
                    AtomicDesired::Mem { ptr: Box::new(dp), size: layout.size }
                };
                let weak_v = convert_assign(
                    &CType::Int(IntTy::Bool),
                    self.check_val(it.next().unwrap())?,
                )?;
                let weak_se = (!matches!(weak_v.val.kind(), ValExprKind::IntLit(_)))
                    .then(|| VoidExpr::discard(weak_v.val, span.clone()));
                let (suc, s_se) = self.check_atomic_order(it.next().unwrap(), name)?;
                let (fail, f_se) = self.check_atomic_order(it.next().unwrap(), name)?;
                let se = chain_se(weak_se, chain_se(s_se, f_se));
                val_res(
                    ValExpr::atomic_cmpxchg(ptr, exp, desired, suc, fail, span.clone()),
                    CType::Int(IntTy::Bool),
                    se,
                )
            }
            "__atomic_thread_fence" | "__atomic_signal_fence" => {
                arity(1)?;
                let (order, se) = self.check_atomic_order(it.next().unwrap(), name)?;
                void_res(
                    VoidExpr::atomic_fence(order, name == "__atomic_signal_fence", span.clone()),
                    se,
                )
            }
            "__atomic_test_and_set" => {
                arity(2)?;
                let ptr = self.check_atomic_byte_ptr(it.next().unwrap(), name)?;
                let (order, se) = self.check_atomic_order(it.next().unwrap(), name)?;
                let one = ValExpr::int_lit(1, IntTy::UChar, span.clone());
                let old = ValExpr::atomic_xchg(ptr, one, order, span.clone());
                val_res(
                    ValExpr::convert(old, ScalarTy::Int(IntTy::Bool), span.clone()),
                    CType::Int(IntTy::Bool),
                    se,
                )
            }
            "__atomic_clear" => {
                arity(2)?;
                let ptr = self.check_atomic_byte_ptr(it.next().unwrap(), name)?;
                let (order, se) = self.check_atomic_order(it.next().unwrap(), name)?;
                let zero = ValExpr::int_lit(0, IntTy::UChar, span.clone());
                void_res(
                    VoidExpr::atomic_store_val(ptr, zero, order, span.clone()),
                    se,
                )
            }
            "__atomic_always_lock_free" | "__atomic_is_lock_free" => {
                arity(2)?;
                let sz_arg = it.next().unwrap();
                let sz_span = sz_arg.span.clone();
                let sz = convert_assign(&CType::Int(SIZE_T), self.check_val(sz_arg)?)?;
                let cvoid_ptr = CType::Ptr(Box::new(CType::qualified(
                    Quals::CONST | Quals::VOLATILE,
                    CType::Void,
                )));
                let ptr_v = convert_assign(&cvoid_ptr, self.check_val(it.next().unwrap())?)?;
                if name == "__atomic_always_lock_free" {
                    let Some(n) = sz.const_val.into_ice()? else {
                        return Err(sz_span.into_error(anyhow!(
                            "first argument to `{name}` must be a constant expression"
                        )));
                    };
                    let lf = i128::from(matches!(n, 1 | 2 | 4 | 8));
                    return Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                        ValExpr::int_lit(lf, IntTy::Bool, span.clone()),
                        CType::Int(IntTy::Bool),
                        ConstVal::Known(lf),
                    )));
                }
                if let ConstVal::Known(1 | 2 | 4 | 8) = sz.const_val
                    && (!self.runtime_fenv() || matches!(sz.val.kind(), ValExprKind::IntLit(_)))
                {
                    let ptr_se = (!matches!(ptr_v.val.kind(), ValExprKind::IntLit(_)))
                        .then(|| VoidExpr::discard(ptr_v.val, span.clone()));
                    return val_res(
                        ValExpr::int_lit(1, IntTy::Bool, span.clone()),
                        CType::Int(IntTy::Bool),
                        ptr_se,
                    );
                }
                // Any other size may or may not be lock-free for the object
                // at hand, which libatomic decides at run time, as gcc asks it.
                let qsig = QFuncTy {
                    ret: Some(CType::Int(IntTy::Bool)),
                    params: vec![CType::Int(SIZE_T), cvoid_ptr],
                    varargs: false,
                    prototyped: true,
                    kr: false,
                };
                let (id, _) = self.builtin_func_id(name, &qsig, span);
                let call = ValExpr::call(
                    Callee::Direct(id, erase_func_ty(&qsig)),
                    vec![CallArg::Val(sz.val), CallArg::Val(ptr_v.val)],
                    ScalarTy::Int(IntTy::Bool),
                    span.clone(),
                );
                val_res(call, CType::Int(IntTy::Bool), None)
            }
            "__sync_synchronize" => {
                arity(0)?;
                void_res(
                    VoidExpr::atomic_fence(AtomicOrder::SeqCst, false, span.clone()),
                    None,
                )
            }
            "__sync_lock_test_and_set" => {
                arity(2)?;
                let (ptr, pointee, _) = self.check_atomic_ptr(it.next().unwrap(), name, true)?;
                let val_ty = pointee.unatomic().clone();
                if !(val_ty.is_integer() || val_ty.is_pointer()) {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("invalid operand type `{val_ty}` for `{name}`")));
                }
                let v = convert_assign(&val_ty, self.check_val(it.next().unwrap())?)?.val;
                val_res(
                    ValExpr::atomic_xchg(ptr, v, AtomicOrder::Acquire, span.clone()),
                    val_ty,
                    None,
                )
            }
            "__sync_lock_release" => {
                arity(1)?;
                let (ptr, pointee, _) = self.check_atomic_ptr(it.next().unwrap(), name, true)?;
                let val_ty = pointee.unatomic().clone();
                if !(val_ty.is_integer() || val_ty.is_pointer()) {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("invalid operand type `{val_ty}` for `{name}`")));
                }
                let zero = ValExpr::convert(
                    ValExpr::int_lit(0, IntTy::Int, span.clone()),
                    scalar_ty_of(&val_ty),
                    span.clone(),
                );
                void_res(
                    VoidExpr::atomic_store_val(ptr, zero, AtomicOrder::Release, span.clone()),
                    None,
                )
            }
            "__sync_val_compare_and_swap" | "__sync_bool_compare_and_swap" => {
                arity(3)?;
                let (ptr, pointee, _) = self.check_atomic_ptr(it.next().unwrap(), name, true)?;
                let val_ty = pointee.unatomic().clone();
                if !(val_ty.is_integer() || val_ty.is_pointer()) {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("invalid operand type `{val_ty}` for `{name}`")));
                }
                let exp = convert_assign(&val_ty, self.check_val(it.next().unwrap())?)?.val;
                let des = convert_assign(&val_ty, self.check_val(it.next().unwrap())?)?.val;
                let return_bool = name == "__sync_bool_compare_and_swap";
                let ret_ty = if return_bool {
                    CType::Int(IntTy::Bool)
                } else {
                    val_ty
                };
                val_res(
                    ValExpr::sync_cmpxchg(ptr, exp, des, return_bool, span.clone()),
                    ret_ty,
                    None,
                )
            }
            _ => {
                let (op, fetch_first, has_mo, scale_ptr) =
                    Self::atomic_fetch_spec(name).expect("is_atomic_builtin gates dispatch");
                arity(if has_mo { 3 } else { 2 })?;
                let (ptr, pointee, _) = self.check_atomic_ptr(it.next().unwrap(), name, true)?;
                let val_ty = pointee.unatomic().clone();
                let (rhs, scale) = match &val_ty {
                    CType::Ptr(inner) if matches!(op, AtomicFetchOp::Add | AtomicFetchOp::Sub) => {
                        let step = if scale_ptr {
                            resolve_ptr_step(inner, span)?
                        } else {
                            1
                        };
                        let v = convert_assign(
                            &CType::Int(PTRDIFF),
                            self.check_val(it.next().unwrap())?,
                        )?
                        .val;
                        (v, step)
                    }
                    // not `_Bool`, as in gcc (C17 7.17.7.5p1 excludes atomic_bool)
                    _ if val_ty.is_integer() && val_ty != CType::Int(IntTy::Bool) => {
                        let v = convert_assign(&val_ty, self.check_val(it.next().unwrap())?)?.val;
                        (v, 1)
                    }
                    _ => {
                        return Err(span
                            .clone()
                            .into_error(anyhow!("invalid operand type `{val_ty}` for `{name}`")));
                    }
                };
                let (order, se) = if has_mo {
                    self.check_atomic_order(it.next().unwrap(), name)?
                } else {
                    (AtomicOrder::SeqCst, None)
                };
                val_res(
                    ValExpr::atomic_rmw(
                        ptr,
                        op,
                        rhs,
                        scalar_ty_of(&val_ty),
                        scale,
                        fetch_first,
                        order,
                        span.clone(),
                    ),
                    val_ty,
                    se,
                )
            }
        }
    }

    // Type an unevaluated operand without retaining checked IR or
    // performing lvalue conversion / array decay (N3220 6.3.2.1p3–p4, 6.5.4.5).
    fn type_uneval_operand(&mut self, expr: Expr, op: &str) -> Result<CType> {
        let expr = self.resolve_selection(expr)?;
        let span = expr.span;
        match expr.kind {
            ExprKind::Ident { name } => match self.func_name_ty(&name, &span)? {
                Some((_, _, ty)) => Ok(ty),
                None => match self.scopes.lookup(&name) {
                    None => Err(span.into_error(anyhow!("use of undeclared identifier `{name}`"))),
                    Some(ScopeEntry::Func { ty, .. }) => Ok(CType::Func(Box::new(ty.func_ty()))),
                    Some(ScopeEntry::Obj(obj_id)) => {
                        let ty = self.qual_objs[obj_id].clone();
                        Ok(
                            match self.local_aligns.get(obj_id).filter(|_| op != "typeof") {
                                Some(&a) => CType::aligned(a, ty),
                                None => ty,
                            },
                        )
                    }
                    Some(ScopeEntry::ProtoParam(decl_id)) => Ok(self.qual_decls[decl_id].clone()),
                    Some(ScopeEntry::Typedef(_)) => {
                        Err(span.into_error(anyhow!("`{name}` is a typedef name, not an object")))
                    }
                    Some(ScopeEntry::Enum { ty, .. }) => Ok(CType::Int(*ty)),
                    Some(ScopeEntry::Static { id, ty }) => {
                        let ty = ty.clone();
                        if op != "typeof"
                            && self.static_aligns.contains_key(id)
                            && let Some(layout) = ty.layout()
                        {
                            let align = self.aligned_layout(*id, layout, &span)?.align;
                            return Ok(CType::aligned(align, ty));
                        }
                        Ok(ty)
                    }
                    Some(ScopeEntry::AutoSelf) => Err(span.into_error(anyhow!(
                        "cannot use `auto` object `{name}` in its own initializer"
                    ))),
                },
            },
            ExprKind::Deref { expr: inner } => Ok(self.check_deref(*inner, span)?.ty.into_ctype()),
            ExprKind::Member { expr: inner, name, arrow } => {
                let (place, align) =
                    self.check_member_with_align(*inner, &name, arrow, span.clone())?;
                if place.place.bits().is_some() {
                    return Err(span.into_error(anyhow!("`{op}` applied to a bit-field")));
                }
                let ty = place.ty.into_ctype();
                Ok(match align.filter(|_| op != "typeof") {
                    Some(a) => CType::aligned(a, ty),
                    None => ty,
                })
            }
            ExprKind::StrLit { value, enc } => Ok(string_literal_type(&value, enc, self.mode)),
            ExprKind::CompoundLit(ty, storage, init) => Ok(self
                .check_compound_place(ty, storage, *init, span)?
                .ty
                .into_ctype()),
            _ => match self.check_maybe_void(Expr { kind: expr.kind, span })? {
                CheckedOptVal::Val(CheckedVal { bit_field: Some(narrow), .. }) => {
                    Ok(narrow.sized_like())
                }
                other => Ok(opt_ctype(&other)),
            },
        }
    }

    // `__builtin_offsetof(type, designator)` (GCC; N3220 7.21p3): the byte
    // offset of the designated member, an integer constant of type `size_t`.
    fn check_offsetof(
        &mut self,
        parsed: ParsedType,
        path: Vec<OffsetofStep>,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let mut ty = self.resolve_type(parsed, &span)?;
        let mut offset: u64 = 0;
        let err = |msg: String| span.clone().into_error(anyhow!("{msg}"));
        for step in path {
            match step {
                OffsetofStep::Member(name) => {
                    if ty.is_atomic() {
                        return Err(err(format!(
                            "cannot access member `{name}` of atomic type `{ty}`"
                        )));
                    }
                    let Some(record) = ty.record() else {
                        return Err(err(format!(
                            "request for member `{name}` in something not a structure or union"
                        )));
                    };
                    if record.0.def().is_none() {
                        return Err(err(format!("invalid use of incomplete type `{ty}`")));
                    }
                    let Some(found) = record.0.member(&name) else {
                        return Err(err(format!("`{ty}` has no member named `{name}`")));
                    };
                    if found.bits.is_some() {
                        return Err(err(format!(
                            "cannot apply `offsetof` to bit-field `{name}`"
                        )));
                    }
                    offset += found.offset;
                    ty = found.ty.clone();
                }
                OffsetofStep::Index(index) => {
                    let CType::Array(elem, _) = ty.unqual_top().clone() else {
                        return Err(err(format!("subscripted value `{ty}` is not an array")));
                    };
                    let checked = self.check_unevaluated_val(index)?;
                    let (Some(_), Some(i)) =
                        (checked.scalar_ty().int(), checked.const_val.into_ice()?)
                    else {
                        return Err(err(
                            "array index in `offsetof` is not an integer constant expression (TBD)"
                                .into(),
                        ));
                    };
                    let size = elem.layout().expect("array elements are complete").size;
                    let Some(next) = i
                        .checked_mul(i128::from(size))
                        .and_then(|d| i128::from(offset).checked_add(d))
                        .and_then(|o| u64::try_from(o).ok())
                    else {
                        return Err(err("`offsetof` index out of range".into()));
                    };
                    offset = next;
                    ty = *elem;
                }
            }
        }
        let value = i128::from(offset);
        Ok(CheckedOptVal::Val(CheckedVal::int(
            ValExpr::int_lit(value, SIZE_T, span),
            ConstVal::Known(value),
        )))
    }

    fn eval_vm_operand(
        &mut self,
        operand: Expr,
        fallback_ty: CType,
        span: &Span,
    ) -> Result<(Option<VoidExpr>, CType)> {
        let operand = self.resolve_selection(operand)?;
        let expr_span = operand.span.clone();
        match operand.kind {
            // A plain VLA identifier has no side effects and its bounds are
            // already in `fallback_ty`; skipping decay also keeps `sizeof` of
            // a `register` VLA valid.
            ExprKind::Ident { .. } if fallback_ty.is_runtime_array() => Ok((None, fallback_ty)),
            ExprKind::Deref { expr: inner } if fallback_ty.is_runtime_array() => {
                let place = self.check_deref(*inner, expr_span.clone())?;
                let ty = place.ty.into_ctype();
                let ptr = ValExpr::array_decay(place.place, expr_span.clone());
                let val = wrap_val(place.prelude, ptr, &expr_span);
                Ok((Some(VoidExpr::discard(val, expr_span)), ty))
            }
            _ => match self.check_maybe_void(operand)? {
                CheckedOptVal::Val(v) => {
                    let ty = if fallback_ty.is_runtime_array() {
                        fallback_ty
                    } else {
                        qualify_typedef(fallback_ty.quals(), v.to_ctype())
                    };
                    Ok((Some(VoidExpr::discard(v.val, span.clone())), ty))
                }
                _ => unreachable!("a variably modified operand converts to a pointer value"),
            },
        }
    }

    fn check_sizeof_expr(&mut self, inner: Expr, span: Span, align: bool) -> Result<CheckedOptVal> {
        if align {
            self.warn_pedantic(span.clone(), "ISO C does not allow `_Alignof (expression)`");
        }
        if align
            && let ExprKind::Ident { name } = &inner.kind
            && let Some(ScopeEntry::Func { id, .. }) = self.scopes.lookup(name)
        {
            let alignment = self.info.funcs()[*id].emission.function_align.unwrap_or(1);
            return Ok(size_t_const(alignment, span));
        }
        // typed first without evaluation; an operand of variable length
        // array type is evaluated after all (6.5.4.5p2)
        let operand = inner.clone();
        let previous = std::mem::replace(&mut self.unevaluated, true);
        let ty = self.type_uneval_operand(inner, "sizeof");
        self.unevaluated = previous;
        let ty = ty?;
        if ty.is_runtime_array() {
            if align {
                return Ok(size_t_const(runtime_elem_layout(&ty).align, span));
            }
            if self.unevaluated {
                return Ok(CheckedOptVal::Val(CheckedVal::int(
                    ValExpr::int_lit(0, SIZE_T, span),
                    ConstVal::NotIce,
                )));
            }
            let (discard, eval_ty) = self.eval_vm_operand(operand, ty, &span)?;
            let size = self.runtime_size(&eval_ty, &span)?;
            let val = match discard {
                Some(d) => ValExpr::comma(d, size, span),
                None => size,
            };
            return Ok(CheckedOptVal::Val(CheckedVal::int(val, ConstVal::NotIce)));
        }
        let layout = self.require_layout(&ty, if align { "alignof" } else { "sizeof" }, &span)?;
        let value = i128::from(if align { layout.align } else { layout.size });
        Ok(CheckedOptVal::Val(CheckedVal::int(
            ValExpr::int_lit(value, SIZE_T, span),
            ConstVal::Known(value),
        )))
    }

    fn check_sizeof_or_alignof_type(
        &mut self,
        parsed: ParsedType,
        align: bool,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let op = if align { "alignof" } else { "sizeof" };
        let attr_align = self.resolve_aligned_attrs(&parsed.attrs)?;
        // `_Alignof`, any enclosing unevaluated operand, and non-array type
        // names (e.g. `int (*)[n++]`) do not evaluate variable bounds
        // (6.5.3.4p2-3). Only an evaluated `sizeof` of an array type name may
        // need to evaluate bounds in the declarator.
        let eval_bounds = !align
            && !self.unevaluated
            && matches!(parsed.derived.first(), Some(Derived::Array(_)));
        let infer_array = !align
            && !self.unevaluated
            && parsed.derived.is_empty()
            && matches!(parsed.base, ParsedBase::Typeof { .. });
        let (ty, bounds) = if eval_bounds {
            self.resolve_type_name(parsed, &span)?
        } else {
            let previous = std::mem::replace(&mut self.unevaluated, true);
            let res = self.resolve_type_name(parsed.clone(), &span);
            self.unevaluated = previous;
            let (ty, bounds) = res?;
            if infer_array && ty.is_runtime_array() {
                self.resolve_type_name(parsed, &span)?
            } else {
                (ty, bounds)
            }
        };
        let ty = match attr_align {
            Some((a, _)) => CType::aligned(a, ty),
            None => ty,
        };
        // an array's alignment is its element's, a constant; `alignof`
        // evaluates nothing
        if align && ty.is_runtime_array() {
            return Ok(size_t_const(runtime_elem_layout(&ty).align, span));
        }
        // a VLA type name's size is computed at run time (6.5.4.5p2), unless
        // this `sizeof` is itself inside an unevaluated operand
        if !align && ty.is_runtime_array() {
            if self.unevaluated {
                return Ok(CheckedOptVal::Val(CheckedVal::int(
                    ValExpr::int_lit(0, SIZE_T, span),
                    ConstVal::NotIce,
                )));
            }
            let tail = self.runtime_size(&ty, &span)?;
            let val = with_bounds(bounds, tail, &span);
            return Ok(CheckedOptVal::Val(CheckedVal::int(val, ConstVal::NotIce)));
        }
        let layout = self.require_layout(&ty, op, &span)?;
        let value = i128::from(if align { layout.align } else { layout.size });
        Ok(CheckedOptVal::Val(CheckedVal::int(
            ValExpr::int_lit(value, SIZE_T, span),
            ConstVal::Known(value),
        )))
    }

    // The type of a `_Generic` controlling expression: after lvalue
    // conversion and array/function decay, with top-level qualifiers
    // dropped (6.5.1.1p2). Place expressions keep their place type here so
    // an enum object still selects its enum type rather than the integer
    // type its value evaluates to; anything else rides the checked value. A
    // bit-field's narrow type (`Err`) is compatible with no type name.
    fn generic_ctrl_ty(&mut self, expr: Expr) -> Result<std::result::Result<CType, NarrowBits>> {
        fn place_ty(place: PlaceTy) -> CType {
            match place {
                PlaceTy::Scalar(ty)
                | PlaceTy::Record(ty)
                | PlaceTy::Complex(ty)
                | PlaceTy::Vector(ty) => ty.unatomic().clone(),
                PlaceTy::Array(array) => {
                    CType::Ptr(Box::new(array.pointee().expect("an array element").clone()))
                }
                PlaceTy::Func(sig) => CType::Ptr(Box::new(CType::Func(Box::new(sig)))),
                PlaceTy::Void => CType::Void,
            }
        }
        // Decay of a `register` array is forbidden even unevaluated
        // (6.3.2.1p3); the checked-value path diagnoses it, so the place
        // paths must too.
        fn check_decay(register: bool, place: &PlaceTy, span: &Span) -> Result<()> {
            if register && matches!(place, PlaceTy::Array { .. }) {
                return Err(span
                    .clone()
                    .into_error(anyhow!("cannot decay a `register` array to a pointer")));
            }
            Ok(())
        }
        let expr = self.resolve_selection(expr)?;
        let expr_span = expr.span.clone();
        let ty = match expr.kind {
            ExprKind::Ident { name } => match self.scopes.lookup(&name) {
                Some(ScopeEntry::Obj(obj_id)) => {
                    let place = PlaceTy::from_object(&self.qual_objs[obj_id]);
                    check_decay(self.register_objs.contains(&obj_id), &place, &expr_span)?;
                    place_ty(place)
                }
                Some(ScopeEntry::ProtoParam(decl_id)) => {
                    place_ty(PlaceTy::from_object(&self.qual_decls[decl_id]))
                }
                Some(ScopeEntry::Static { ty, .. }) => place_ty(PlaceTy::from_object(&ty)),
                Some(ScopeEntry::Func { ty, .. }) => place_ty(PlaceTy::Func(ty.func_ty())),
                Some(ScopeEntry::Enum { ty, .. }) => CType::Int(*ty),
                _ => {
                    let rebuilt = Expr { kind: ExprKind::Ident { name }, span: expr_span };
                    opt_ctype(&self.check_maybe_void(rebuilt)?)
                }
            },
            ExprKind::Deref { expr: inner } => {
                let place = self.check_deref(*inner, expr_span.clone())?;
                check_decay(place.register, &place.ty, &expr_span)?;
                place_ty(place.ty)
            }
            ExprKind::Member { expr: inner, name, arrow } => {
                let place = self.check_member(*inner, &name, arrow, expr_span.clone())?;
                check_decay(place.register, &place.ty, &expr_span)?;
                if let Some(bits) = place.place.bits() {
                    return Ok(bit_field_ty(&place.ty.into_ctype(), bits.width));
                }
                place_ty(place.ty)
            }
            kind => match self.check_maybe_void(Expr { kind, span: expr_span })? {
                CheckedOptVal::Val(CheckedVal { bit_field: Some(narrow), .. }) => {
                    return Ok(Err(narrow));
                }
                other => opt_ctype(&other),
            },
        };
        Ok(Ok(ty))
    }

    // Resolve selections before the caller applies its value category rules.
    fn resolve_selection(&mut self, mut expr: Expr) -> Result<Expr> {
        loop {
            let span = expr.span;
            expr = match expr.kind {
                ExprKind::Generic { ctrl, ctrl_span, assocs } => {
                    self.resolve_generic(ctrl, ctrl_span, assocs, &span)?
                }
                ExprKind::Call { callee, args } if matches!(&callee.kind, ExprKind::Ident { name } if name == "__builtin_choose_expr") => {
                    self.resolve_choose_expr(args, &span)?
                }
                kind => return Ok(Expr { kind, span }),
            };
        }
    }

    fn resolve_choose_expr(&mut self, args: Vec<Expr>, span: &Span) -> Result<Expr> {
        let Ok([cond, then, els]) = <[Expr; 3]>::try_from(args) else {
            return Err(span
                .clone()
                .into_error(anyhow!("`__builtin_choose_expr` requires three arguments")));
        };
        let cond_span = cond.span.clone();
        let cond = self.check_unevaluated_val(cond)?;
        let (Some(_), Some(test)) = (cond.scalar_ty().int(), cond.const_val.into_ice()?) else {
            return Err(cond_span.into_error(anyhow!(
                "first argument to `__builtin_choose_expr` is not an integer constant expression"
            )));
        };
        let (selected, unselected) = if test != 0 { (then, els) } else { (els, then) };
        let previous = std::mem::replace(&mut self.unevaluated, true);
        let checked = self.check_unselected_generic(unselected);
        self.unevaluated = previous;
        checked?;
        Ok(selected)
    }

    fn resolve_generic(
        &mut self,
        ctrl: GenericCtrl,
        ctrl_span: Span,
        assocs: Vec<GenericAssoc>,
        span: &Span,
    ) -> Result<Expr> {
        let ctrl_ty = match ctrl {
            GenericCtrl::Type(parsed) => Ok(self.resolve_type(parsed, &ctrl_span)?),
            GenericCtrl::Expr(expr) => {
                let previous = std::mem::replace(&mut self.unevaluated, true);
                let res = self.generic_ctrl_ty(*expr);
                self.unevaluated = previous;
                res?
            }
        };
        let shown = match &ctrl_ty {
            Ok(ty) => ty.to_string(),
            Err(narrow) => narrow.to_string(),
        };

        let mut seen_types: Vec<CType> = Vec::new();
        let mut default_idx: Option<usize> = None;
        let mut matched_idx: Option<usize> = None;
        let mut exprs: Vec<Expr> = Vec::with_capacity(assocs.len());

        for (idx, assoc) in assocs.into_iter().enumerate() {
            match assoc.ty {
                None => {
                    if default_idx.is_some() {
                        return Err(assoc
                            .span
                            .into_error(anyhow!("duplicate `default` generic association")));
                    }
                    default_idx = Some(idx);
                }
                Some(parsed) => {
                    let ty = self.resolve_type(parsed, &assoc.span)?;
                    if ty.is_vm() {
                        return Err(assoc.span.into_error(anyhow!(
                            "variably modified type `{ty}` is not allowed in a `_Generic` association"
                        )));
                    }
                    if seen_types.iter().any(|prev| prev.compatible(&ty)) {
                        return Err(assoc.span.into_error(anyhow!(
                            "duplicate compatible type `{ty}` in `_Generic` association"
                        )));
                    }
                    if ctrl_ty.as_ref().is_ok_and(|c| c.compatible(&ty)) {
                        if matched_idx.is_some() {
                            return Err(assoc.span.into_error(anyhow!(
                                "controlling type `{shown}` is compatible with more than one `_Generic` association"
                            )));
                        }
                        matched_idx = Some(idx);
                    }
                    seen_types.push(ty);
                }
            }
            exprs.push(assoc.expr);
        }

        let Some(selected_idx) = matched_idx.or(default_idx) else {
            return Err(span.clone().into_error(anyhow!(
                "controlling type `{shown}` is not compatible with any `_Generic` association"
            )));
        };

        let mut selected = None;
        let previous = std::mem::replace(&mut self.unevaluated, true);
        let mut check_err = None;
        for (idx, expr) in exprs.into_iter().enumerate() {
            if idx == selected_idx {
                selected = Some(expr);
            } else if check_err.is_none()
                && let Err(e) = self.check_unselected_generic(expr)
            {
                check_err = Some(e);
            }
        }
        self.unevaluated = previous;
        if let Some(e) = check_err {
            return Err(e);
        }
        Ok(selected.expect("selected_idx in bounds"))
    }

    /// Validate an unselected `_Generic` association without performing
    /// top-level lvalue conversion or array/function decay: an association
    /// may denote an lvalue of incomplete type (e.g. `extern enum E x;`) or
    /// a `register` array without converting it.
    fn check_unselected_generic(&mut self, expr: Expr) -> Result<()> {
        let expr = self.resolve_selection(expr)?;
        let span = expr.span;
        match expr.kind {
            ExprKind::Ident { name } => match self.func_name_ty(&name, &span)? {
                Some(_) => Ok(()),
                None => match self.scopes.lookup(&name) {
                    None => Err(span.into_error(anyhow!("use of undeclared identifier `{name}`"))),
                    Some(ScopeEntry::Typedef(_)) => {
                        Err(span.into_error(anyhow!("`{name}` is a typedef name, not an object")))
                    }
                    Some(ScopeEntry::AutoSelf) => Err(span.into_error(anyhow!(
                        "cannot use `auto` object `{name}` in its own initializer"
                    ))),
                    Some(
                        ScopeEntry::Func { .. }
                        | ScopeEntry::Obj(_)
                        | ScopeEntry::ProtoParam(_)
                        | ScopeEntry::Enum { .. }
                        | ScopeEntry::Static { .. },
                    ) => Ok(()),
                },
            },
            ExprKind::Deref { expr: inner } => {
                self.check_deref(*inner, span)?;
                Ok(())
            }
            ExprKind::Member { expr: inner, name, arrow } => {
                self.check_member(*inner, &name, arrow, span)?;
                Ok(())
            }
            ExprKind::StrLit { .. } => Ok(()),
            ExprKind::CompoundLit(ty, storage, init) => {
                self.check_compound_place(ty, storage, *init, span)?;
                Ok(())
            }
            kind => {
                self.check_maybe_void(Expr { kind, span })?;
                Ok(())
            }
        }
    }

    // A call names its function directly when the callee is a function's
    // identifier, or when the callee value is (after `&`/`*`/parentheses)
    // just that function's address; anything else calls through the
    // pointer value, its pointed-to type checking the call (6.5.2.2p1–p2).
    fn check_call(&mut self, callee: Expr, args: Vec<Expr>, span: Span) -> Result<CheckedOptVal> {
        // a generic selection of a function designator (<tgmath.h>'s
        // `_Generic(x, float: sinf, ...)(x)`) calls the selected one, as
        // if it were written there
        let callee = self.resolve_selection(callee)?;
        if let ExprKind::LocationBuiltin(builtin) = callee.kind {
            if !args.is_empty() {
                let name = match builtin {
                    LocationBuiltin::Line(_) => "__builtin_LINE",
                    LocationBuiltin::File(_) => "__builtin_FILE",
                };
                return Err(span.into_error(anyhow!(
                    "`{name}` takes 0 argument(s), but {} given",
                    args.len()
                )));
            }
            return Ok(match builtin {
                LocationBuiltin::Line(line) => {
                    let value = i128::from(line as i32);
                    CheckedOptVal::Val(CheckedVal::int(
                        ValExpr::int_lit(value, IntTy::Int, span),
                        ConstVal::Known(value),
                    ))
                }
                LocationBuiltin::File(value) => self.builtin_source_string(value, &span),
            });
        }
        let name = match &callee.kind {
            ExprKind::Ident { name } => Some(name.clone()),
            _ => None,
        };
        match name.as_deref() {
            Some("__builtin_va_arg_pack") => {
                return Err(span.into_error(anyhow!(
                    "`__builtin_va_arg_pack` must be the last variadic argument of a call"
                )));
            }
            Some("__builtin_va_arg_pack_len") => {
                self.check_va_pack("__builtin_va_arg_pack_len", &args, &span)?;
                let val = ValExpr::va_arg_pack_len(span);
                return Ok(CheckedOptVal::Val(CheckedVal::int(val, ConstVal::NotIce)));
            }
            _ => {}
        }
        // gcc's builtins are not ordinary identifiers: they cannot be
        // declared away, so they resolve before any scope lookup
        // (gcc predeclares the C23 `va_start` builtin only in C23 modes)
        if let Some(name) = &name
            && (name.starts_with("__builtin_va_")
                || (name == "__builtin_c23_va_start" && self.mode.std >= Std::C23))
        {
            return self
                .check_va_builtin(name, args, &span)
                .unwrap_or_else(|| Err(span.into_error(anyhow!("unknown builtin `{name}`"))));
        }
        // gcc's other builtins likewise resolve before any scope lookup:
        // the library ones call the plain function of the same name
        if let Some(name) = &name
            && name.starts_with("__builtin_")
            && Self::is_builtin_name(name)
        {
            return self.check_builtin_call(name, args, &span);
        }
        if let Some(name) = &name
            && Self::is_atomic_builtin(name)
        {
            return self.check_atomic_builtin(name, args, &span);
        }
        if let Some(name) = &name {
            let deprecated = match self.scopes.lookup(name) {
                Some(ScopeEntry::Func { id, .. }) => self.info.funcs()[*id].deprecated().cloned(),
                _ => None,
            };
            if let Some(msg) = &deprecated {
                self.warn_deprecated(span.clone(), name, msg);
            }
            // -Wstringop-overflow also applies to plain calls of the
            // known string functions (gcc), by their names; computed
            // before the lookup borrow below. An inline-only callee is
            // a fortify wrapper: its overflow warning comes from the
            // checked call inside it after inlining, not from here.
            let stringop_external = matches!(self.scopes.lookup(name), Some(ScopeEntry::Func { id, .. }) if self.info.funcs()[*id].linkage() == Linkage::External && self.info.funcs()[*id].inline_kind() != crate::types::InlineKind::InlineOnly);
            if stringop_external {
                self.warn_string_overflow(name, &args, &span);
            }
            match self.scopes.lookup(name) {
                Some(ScopeEntry::Func { id, ty }) => {
                    let (id, mut sig) = (*id, ty.func_ty());
                    // Without a prototype there is no count or type check
                    // (6.5.2.2p6): the call takes the variadic path with zero
                    // fixed parameters, so every argument is default-promoted.
                    // An old-style definition's declared parameters are not
                    // fixed parameters either: gcc checks neither count nor
                    // type on calls through it, in C23 as before.
                    if ty.prototyped {
                        // Through a prototype composited with an old-style
                        // definition the callee still receives the promoted
                        // arrivals, so arguments convert to those types
                        if ty.kr {
                            sig.params = sig.params.iter().map(promoted_param_ty).collect();
                        }
                    } else {
                        sig.varargs = true;
                        sig.params.clear();
                    }
                    // gcc expands `creal`, `cimag` and `conj` (and their
                    // float and long double forms) inline, never calling
                    // libm for them
                    if !self.no_builtin
                        && args.len() == 1
                        && let Some((part, real)) = complex_part_builtin(name, &sig)
                    {
                        let arg = args.into_iter().next().expect("one argument");
                        return self.check_complex_part_call(part, real, arg, span);
                    }
                    let what = format!("`{name}`");
                    // The call carries the signature visible here, not
                    // the entity's eventual composite: a later prototyped
                    // declaration or definition must not retroactively
                    // govern arguments already checked through `()`
                    // (promoted, unchecked) or through an old-style
                    // definition (promoted arrivals).
                    // With no prototype (a bare `()` or an old-style
                    // definition standing alone) the call-site signature
                    // likewise has no fixed parameters: every argument
                    // travels as a promoted variadic argument, exactly as
                    // through `()`
                    let call_ty = if ty.prototyped {
                        erase_func_ty(ty)
                    } else {
                        erase_sig(&sig)
                    };
                    return self.finish_call(
                        Callee::Direct(id, call_ty),
                        &sig,
                        &what,
                        args,
                        span,
                        None,
                    );
                }
                None => {
                    // a predefined identifier (`__func__` and friends) is
                    // an array designator, never a function: fall through
                    // so the value path diagnoses it (its type check
                    // faults outside a function body)
                    if self.func_name_ty(name, &span)?.is_none() {
                        return Err(
                            span.into_error(anyhow!("call to undeclared function `{name}`"))
                        );
                    }
                }
                Some(ScopeEntry::Typedef(_) | ScopeEntry::Enum { .. }) => {
                    return Err(
                        span.into_error(anyhow!("called object `{name}` is not a function"))
                    );
                }
                Some(
                    ScopeEntry::Obj(_) | ScopeEntry::ProtoParam(_) | ScopeEntry::Static { .. },
                ) => {}
                Some(ScopeEntry::AutoSelf) => {
                    return Err(span.into_error(anyhow!(
                        "cannot use `auto` object `{name}` in its own initializer"
                    )));
                }
            }
        }
        // A format attribute on the function-pointer variable being
        // called through (declared on it or its typedef) governs.
        let fmt_override = match &callee.kind {
            ExprKind::Ident { name } => match self.scopes.lookup(name) {
                Some(ScopeEntry::Obj(id)) => self.format_objs.get(id).copied(),
                Some(ScopeEntry::Static { id, .. }) => self.format_statics.get(id).copied(),
                _ => None,
            },
            _ => None,
        };
        let ptr = self.check_val(callee)?;
        let sig = match ptr.val_ty() {
            ValTy::Ptr(pointee) if !ptr.is_nullptr() => match pointee.unqual_top() {
                CType::Func(sig) => Some((**sig).clone()),
                _ => None,
            },
            _ => None,
        };
        let Some(mut sig) = sig else {
            let what = name.map_or(String::new(), |n| format!(" `{n}`"));
            return Err(span.into_error(anyhow!(
                "called object{what} is not a function or function pointer (have `{}`)",
                ptr.to_ctype()
            )));
        };
        // Calls through an unprototyped type pass promoted arguments
        // unchecked, like a variadic prototype (6.5.2.2p6).
        if !sig.prototyped {
            sig.params = sig.params.iter().map(promoted_param_ty).collect();
            sig.varargs = true;
        }
        let target = match ptr.val.kind() {
            ValExprKind::FuncAddr(id) => Callee::Direct(*id, erase_sig(&sig)),
            _ => Callee::indirect(ptr.val, erase_sig(&sig)),
        };
        let what = name.map_or("the called function".into(), |n| format!("`{n}`"));
        self.finish_call(target, &sig, &what, args, span, fmt_override)
    }

    fn finish_call(
        &mut self,
        target: Callee,
        sig: &FuncTy,
        what: &str,
        mut args: Vec<Expr>,
        span: Span,
        fmt_override: Option<FormatAttr>,
    ) -> Result<CheckedOptVal> {
        let params = &sig.params;
        let forward_varargs = if let Some(Expr {
            kind: ExprKind::Call { callee, args: pack },
            span,
        }) = args.last()
            && matches!(&callee.kind, ExprKind::Ident { name } if name == "__builtin_va_arg_pack")
        {
            self.check_va_pack("__builtin_va_arg_pack", pack, span)?;
            if !sig.varargs || args.len() <= params.len() {
                return Err(span.clone().into_error(anyhow!(
                    "`__builtin_va_arg_pack` must be the last variadic argument of a call"
                )));
            }
            args.pop();
            true
        } else {
            false
        };
        // a record or enum a declaration left incomplete must be complete at
        // the call (6.5.2.2p1 for the result, p4's conversion for arguments)
        if *sig.ret.unatomic() != CType::Void && sig.ret.layout().is_none() {
            return Err(span.into_error(anyhow!(
                "calling {what} with incomplete return type `{}`",
                sig.ret
            )));
        }
        if let Some((i, p)) = params
            .iter()
            .enumerate()
            .find(|(_, p)| p.layout().is_none())
        {
            return Err(span.into_error(anyhow!(
                "parameter {} of {what} has incomplete type `{p}`",
                i + 1
            )));
        }
        if args.len() < params.len() || (!sig.varargs && args.len() > params.len()) {
            return Err(span.into_error(anyhow!(
                "{what} takes {}{} argument(s), but {} given",
                if sig.varargs { "at least " } else { "" },
                params.len(),
                args.len()
            )));
        }
        let nonnull = if let Callee::Direct(id, _) = &target {
            self.check_call_diag_attrs(*id, &span)?;
            let f = &self.info.funcs()[*id];
            (f.nonnull_all || !f.nonnull_params.is_empty()).then_some(*id)
        } else {
            None
        };
        let sentinel = match &target {
            Callee::Direct(id, _) => self.info.funcs()[*id].sentinel,
            _ => None,
        };
        let mut access_checks = Vec::new();
        if let Callee::Direct(id, _) = &target {
            let access = self.info.funcs()[*id].access.clone();
            for attr in access {
                if let Some(arg) = args.get(attr.pointer)
                    && attr.pointer < params.len()
                    && attr.size.is_none_or(|i| i < params.len())
                {
                    let extent = bos_bits(&self.bos_ptr(arg), 0);
                    access_checks.push((attr, extent));
                }
            }
        }
        let fmt_attr = fmt_override.or_else(|| match &target {
            Callee::Direct(id, _) => {
                let f = &self.info.funcs()[*id];
                f.format_attr.or_else(|| builtin_format_attr(f.name()))
            }
            _ => None,
        });
        let arg_spans: Vec<Span> = args.iter().map(|a| a.span.clone()).collect();
        let fmt_sources: Vec<Option<Vec<u8>>> = if fmt_attr.is_some() {
            args.iter()
                .map(|a| self.resolve_format_source(&a.kind))
                .collect()
        } else {
            Vec::new()
        };
        let mut checked_args = Vec::with_capacity(args.len());
        let mut arg_tys: Vec<CType> = Vec::with_capacity(args.len());
        for (i, arg) in args.into_iter().enumerate() {
            let null = nonnull.is_some_and(|id| {
                let f = &self.info.funcs()[id];
                (f.nonnull_all || f.nonnull_params.contains(&((i + 1) as u32)))
                    && expr_is_null_literal(&arg.kind)
            });
            let warn_null = |this: &mut Self, ty: &CType| {
                if null && ty.pointee().is_some() {
                    this.warn(
                        arg_spans[i].clone(),
                        format!("argument {} null where non-null expected", i + 1),
                    );
                }
            };
            let Some(pty) = params.get(i) else {
                // past the `...`, the default argument promotions (6.5.2.2p7)
                let (call_arg, ty) = self.check_variadic_arg_typed(arg)?;
                warn_null(self, &ty);
                arg_tys.push(ty);
                checked_args.push(call_arg);
                continue;
            };
            // each argument converts to its parameter's type as if by assignment (6.5.2.2p4)
            warn_null(self, pty);
            if pty.is_agg_value() {
                let expr = match pty.record().and_then(RecordRef::transparent_union) {
                    Some(def) => self.transparent_arg(arg, pty, def, i as u32 + 1)?,
                    None => self.check_agg(arg, pty)?,
                };
                arg_tys.push(pty.clone());
                checked_args.push(CallArg::Agg(expr, pty.without_top_quals()));
                continue;
            }
            let v = self.check_val_as(arg, pty)?;
            arg_tys.push(v.to_ctype());
            checked_args.push(CallArg::Val(
                self.convert_assign_ctx(pty, v, DiscardCtx::Argument(i as u32 + 1))?
                    .val,
            ));
        }
        if let Some(fa) = fmt_attr.filter(|_| !forward_varargs) {
            self.check_format_call(fa, &arg_tys, &fmt_sources, &arg_spans, &span);
        }
        for (access, extent) in access_checks {
            self.check_access_call(access, params, &checked_args, extent, &arg_spans);
        }
        if let Callee::Direct(id, _) = &target {
            let name = self.info.funcs()[*id].name().to_owned();
            for (index, arg) in checked_args.iter().enumerate() {
                let is_deallocator = (name == "free" && index == 0)
                    || self
                        .deallocator_params
                        .get(&name)
                        .is_some_and(|indices| indices.contains(&index));
                if is_deallocator
                    && let CallArg::Val(arg) = arg
                    && let ValExprKind::Call { callee: Callee::Direct(allocator, _), .. } =
                        arg.kind()
                {
                    let expected = &self.info.funcs()[*allocator].deallocators;
                    if !expected.is_empty()
                        && !expected.iter().any(|(f, i)| *f == name && *i == index)
                    {
                        self.warn(arg_spans[index].clone(), format!(
                            "`{name}` called on pointer returned from a mismatched allocation function"
                        ));
                    }
                }
            }
        }
        if forward_varargs {
            checked_args.push(CallArg::Pack);
        } else if let Some(pos) = sentinel {
            let index = usize::try_from(pos)
                .ok()
                .and_then(|pos| checked_args.len().checked_sub(1)?.checked_sub(pos))
                .filter(|&i| i >= params.len());
            match index {
                None => self.warn(
                    span.clone(),
                    "not enough variable arguments to fit a sentinel",
                ),
                Some(i) => {
                    let pointer = arg_tys[i].pointee().is_some()
                        || *arg_tys[i].unqual_top() == CType::Nullptr;
                    let null = matches!(&checked_args[i], CallArg::Val(v)
                        if matches!(static_const(v, self.info.statics()), Some(StaticConst::Int(0))));
                    if !pointer || !null {
                        self.warn(arg_spans[i].clone(), "missing sentinel in function call");
                    }
                }
            }
        }
        match sig.ret.unatomic() {
            CType::Void => Ok(CheckedOptVal::Void(CheckedVoid {
                expr: VoidExpr::call(target, checked_args, span),
                const_void: ConstVoid::NotIce,
            })),
            _ if sig.ret.is_agg_value() => {
                let ret = sig.ret.unatomic().clone();
                let layout = ret.layout().expect("by-value records are complete");
                Ok(CheckedOptVal::Agg(CheckedAgg {
                    expr: AggExpr::call(target, checked_args, layout, span),
                    ty: ret,
                }))
            }
            _ => {
                let ret = sig.ret.unatomic().clone();
                let val = ValExpr::call(target, checked_args, scalar_ty_of(&ret), span);
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    ret,
                    ConstVal::NotIce,
                )))
            }
        }
    }

    fn check_va_pack(&self, name: &str, args: &[Expr], span: &Span) -> Result<()> {
        if !args.is_empty() {
            return Err(span
                .clone()
                .into_error(anyhow!("`{name}` takes no arguments")));
        }
        if self.variadic_body && self.inline_builtin_context() {
            return Ok(());
        }
        Err(span
            .clone()
            .into_error(anyhow!("`{name}` requires a variadic inline function")))
    }

    fn inline_builtin_context(&self) -> bool {
        self.current_func.as_ref().is_some_and(|(id, _)| {
            let func = &self.info.funcs()[*id];
            !func.no_inline
                && (func.always_inline
                    || func.inline_kind() == crate::types::InlineKind::InlineOnly)
        })
    }

    // Only calls admit this conversion. Initialize the selected member
    // once, preserving its representation even when its ABI class differs
    // from that of the union's first member.
    fn transparent_arg(
        &mut self,
        arg: Expr,
        dst: &CType,
        def: &RecordDef,
        arg_no: u32,
    ) -> Result<AggExpr> {
        let span = arg.span.clone();
        let value = match self.check_maybe_void(arg)? {
            CheckedOptVal::Agg(a) if a.ty.compatible(dst.unatomic()) => return Ok(a.expr),
            other => other,
        };
        let src = opt_ctype(&value);
        let npc = matches!(&value, CheckedOptVal::Val(v) if v.is_npc());
        let mut marginal = None;
        let member = def.members.iter().find(|m| {
            if m.is_unnamed_bit_field() {
                return false;
            }
            let ty = m.ty.unqual_top();
            let CType::Ptr(dp) = ty else {
                return ty.compatible(src.unqual_top());
            };
            if npc {
                return true;
            }
            let Some(sp) = src.pointee() else {
                return false;
            };
            if pointee_assignable(dp.unqual_top(), sp.unqual_top(), true, true) {
                marginal = Some(*m);
            }
            pointee_assignable(dp, sp, true, true)
        });
        let m = match (member, marginal) {
            (Some(m), _) => m,
            (None, Some(m)) => {
                let dropped = match (m.ty.unqual_top(), src.pointee()) {
                    (CType::Ptr(dp), Some(sp)) => sp.quals().difference(dp.quals()),
                    _ => Quals::NONE,
                };
                if dropped.is_empty() {
                    self.warn_always(
                        span.clone(),
                        format!(
                            "passing argument {arg_no} discards qualifiers from pointer \
                             target type"
                        ),
                    );
                } else {
                    self.warn_always(
                        span.clone(),
                        format!(
                            "passing argument {arg_no} discards '{dropped}' qualifier from \
                             pointer target type"
                        ),
                    );
                }
                m
            }
            _ => return Err(span.into_error(incompatible_assign(&src, dst))),
        };
        let init = match value {
            CheckedOptVal::Val(v) => {
                let val = convert_val(v, m.ty.without_top_quals()).val;
                match m.bits {
                    Some(bits) => InitValue::Bits(val, bits),
                    None => InitValue::Scalar(val),
                }
            }
            CheckedOptVal::Agg(a) => InitValue::Agg(a.expr),
            CheckedOptVal::Void(_) => unreachable!("no void members"),
        };
        Ok(AggExpr::union(init, def.layout, span))
    }

    // An argument matched by the `...`: it undergoes the default argument
    // promotions (6.5.2.2p7) and is passed as its promoted type.
    // Variadic argument checking (default promotions), also returning
    // the promoted argument type (for `format` checking).
    fn check_variadic_arg_typed(&mut self, arg: Expr) -> Result<(CallArg, CType)> {
        let span = arg.span.clone();
        match self.check_maybe_void(arg)? {
            CheckedOptVal::Val(v) => {
                let promoted = default_promote(v);
                let ty = promoted.to_ctype();
                Ok((CallArg::Val(promoted.val), ty))
            }
            // a structure or union passes as itself, unpromoted
            CheckedOptVal::Agg(a) => {
                let ty = a.ty.clone();
                Ok((CallArg::Agg(a.expr, a.ty), ty))
            }
            CheckedOptVal::Void(_) => {
                Err(span.into_error(anyhow!("void value not ignored as it ought to be")))
            }
        }
    }

    fn check_omitted_cond(&mut self, lhs: Expr, rhs: Expr, span: Span) -> Result<CheckedOptVal> {
        let operand = self.check_operand(lhs)?;
        let known = match &operand {
            _ if self.runtime_fenv() => None,
            Operand::Real(value) => match static_const(&value.val, self.info.statics()) {
                Some(StaticConst::Addr(RelocTarget::Global(id), _))
                    if !self.info.statics()[id].weak() =>
                {
                    Some(true)
                }
                Some(StaticConst::Addr(RelocTarget::Func(id), _))
                    if !self.info.funcs()[id].weak() =>
                {
                    Some(true)
                }
                Some(StaticConst::Addr(RelocTarget::Label(..), _)) => Some(true),
                other => other.and_then(StaticConst::truth),
            },
            Operand::Complex(value) => static_complex(&value.expr, self.info.statics())
                .and_then(|(_, re, im)| Some(re.truth()? || im.truth()?)),
        };
        let rhs = self.with_dead(known == Some(true), |this| this.check_maybe_void(rhs))?;
        if let CheckedOptVal::Void(rhs) = rhs {
            let test = operand_test(operand);
            return Ok(CheckedOptVal::Void(CheckedVoid {
                expr: VoidExpr::cond(
                    test.val,
                    VoidExpr::discard(ValExpr::int_lit(0, IntTy::Int, span.clone()), span.clone()),
                    rhs.expr,
                    span,
                ),
                const_void: ConstVoid::NotIce,
            }));
        }
        let zero = || ValExpr::int_lit(0, IntTy::Int, span.clone());
        let func = self.current_func.as_ref().map(|(id, _)| *id);
        let mut prelude = Vec::new();
        let (test, test_const, lhs) = match operand {
            Operand::Real(mut value) => {
                let sty = value.scalar_ty();
                let test = if let Some(known) = known {
                    // The original expression remains in the true arm for
                    // its value and conversion. Its truth needs no load.
                    ValExpr::int_lit(i128::from(known), IntTy::Int, span.clone())
                } else if let Some(func) = func {
                    let ty = if let Some(ptr) = &value.ptr {
                        ScalarCType::Ptr(Box::new(ptr.pointee.erase_quals()))
                    } else {
                        erase_scalar(&value.to_ctype())
                    };
                    let obj = self.info.insert_local(
                        func,
                        String::new(),
                        ObjectTy::Scalar(ty),
                        span.clone(),
                    );
                    let load = || ValExpr::load(Place::local(obj), sty, span.clone());
                    let init = std::mem::replace(&mut value.val, load());
                    let decl = LocalDecl::scalar(obj, sty, Some(init), span.clone());
                    prelude.push(checked::Stmt::decls(vec![decl], span.clone()));
                    load()
                } else {
                    // A nonconstant test at file scope can only appear in
                    // an unevaluated expression or an untaken arm.
                    std::mem::replace(&mut value.val, ValExpr::convert(zero(), sty, span.clone()))
                };
                let const_val = match value.const_val {
                    ConstVal::Known(n) => ConstVal::Known(n),
                    ConstVal::NotIce => ConstVal::NotIce,
                    _ => std::mem::replace(&mut value.const_val, ConstVal::UntakenOnly),
                };
                (test, const_val, CheckedOptVal::Val(value))
            }
            Operand::Complex(mut value) => {
                let real = complex_real_sty(&value.ty);
                let layout = value.expr.layout();
                let test = if let Some(known) = known {
                    ValExpr::int_lit(i128::from(known), IntTy::Int, span.clone())
                } else {
                    let saved = if let Some(func) = func {
                        let obj = self.info.insert_local(
                            func,
                            String::new(),
                            ObjectTy::Record { ty: value.ty.clone(), layout },
                            span.clone(),
                        );
                        let load = || AggExpr::place(Place::local(obj), layout, span.clone());
                        let init = std::mem::replace(&mut value.expr, load());
                        let decl = LocalDecl::record(
                            obj,
                            layout,
                            Some(vec![(0, InitValue::Agg(init))]),
                            span.clone(),
                        );
                        prelude.push(checked::Stmt::decls(vec![decl], span.clone()));
                        load()
                    } else {
                        let dummy = to_complex(
                            Operand::Real(CheckedVal::int(zero(), ConstVal::Known(0))),
                            real,
                        );
                        std::mem::replace(&mut value.expr, dummy)
                    };
                    ValExpr::complex_test(saved, real, span.clone())
                };
                (test, ConstVal::NotIce, CheckedOptVal::Agg(value))
            }
        };
        match self.check_cond(test, test_const, lhs, rhs, span.clone())? {
            CheckedOptVal::Val(mut v) => {
                v.val = wrap_val(prelude, v.val, &span);
                Ok(CheckedOptVal::Val(v))
            }
            CheckedOptVal::Agg(mut a) => {
                a.expr = wrap_agg(prelude, a.expr, &span);
                Ok(CheckedOptVal::Agg(a))
            }
            CheckedOptVal::Void(_) => unreachable!("void alternative handled above"),
        }
    }

    fn check_cond(
        &mut self,
        test: ValExpr,
        test_const: ConstVal,
        then: CheckedOptVal,
        els: CheckedOptVal,
        span: Span,
    ) -> Result<CheckedOptVal> {
        // a complex arm with another arithmetic one: both convert to the
        // complex type of their common real type (6.5.15p5)
        let complex = |v: &CheckedOptVal| matches!(v, CheckedOptVal::Agg(a) if a.ty.is_complex());
        if complex(&then) || complex(&els) {
            let operand = |v: CheckedOptVal| match v {
                CheckedOptVal::Val(v) if v.is_arithmetic() => Ok(Operand::Real(v)),
                CheckedOptVal::Agg(a) if a.ty.is_complex() => Ok(Operand::Complex(a)),
                other => Err(opt_ctype(&other)),
            };
            let (t_ty, e_ty) = (opt_ctype(&then), opt_ctype(&els));
            let (Ok(t), Ok(e)) = (operand(then), operand(els)) else {
                return Err(span.into_error(anyhow!(
                    "type mismatch in conditional expression (`{t_ty}` vs `{e_ty}`)"
                )));
            };
            let real = complex_common(
                matches!(t, Operand::Complex(_)),
                t.real_sty(),
                matches!(e, Operand::Complex(_)),
                e.real_sty(),
            );
            let expr = AggExpr::cond(test, to_complex(t, real), to_complex(e, real), span);
            return Ok(CheckedOptVal::Agg(CheckedAgg {
                expr,
                ty: complex_of(real),
            }));
        }
        match (then, els) {
            (CheckedOptVal::Void(t), CheckedOptVal::Void(e)) => {
                Ok(CheckedOptVal::Void(CheckedVoid {
                    expr: VoidExpr::cond(test, t.expr, e.expr, span),
                    const_void: ConstVoid::NotIce,
                }))
            }
            // two arms of compatible structure or union type (6.5.15p3)
            (CheckedOptVal::Agg(t), CheckedOptVal::Agg(e)) if t.ty.compatible(&e.ty) => {
                Ok(CheckedOptVal::Agg(CheckedAgg {
                    expr: AggExpr::cond(test, t.expr, e.expr, span),
                    ty: t.ty,
                }))
            }
            (t @ CheckedOptVal::Agg(_), e) | (t, e @ CheckedOptVal::Agg(_)) => Err(span
                .into_error(anyhow!(
                    "type mismatch in conditional expression (`{}` vs `{}`)",
                    opt_ctype(&t),
                    opt_ctype(&e)
                ))),
            // One void arm: gcc's extension types the whole conditional
            // `void` (both arms evaluated, the value discarded), so it
            // is usable exactly where a void expression is — a
            // statement, `sizeof`, a cast to void. Using the result as
            // a value then fails as any void value does.
            (CheckedOptVal::Void(t), CheckedOptVal::Val(v)) => {
                self.warn_pedantic(
                    span.clone(),
                    "ISO C forbids conditional expression with only one void side",
                );
                let vspan = v.span().clone();
                Ok(CheckedOptVal::Void(CheckedVoid {
                    expr: VoidExpr::cond(test, t.expr, VoidExpr::discard(v.val, vspan), span),
                    const_void: ConstVoid::NotIce,
                }))
            }
            (CheckedOptVal::Val(t), CheckedOptVal::Void(e)) => {
                self.warn_pedantic(
                    span.clone(),
                    "ISO C forbids conditional expression with only one void side",
                );
                let tspan = t.span().clone();
                Ok(CheckedOptVal::Void(CheckedVoid {
                    expr: VoidExpr::cond(test, VoidExpr::discard(t.val, tspan), e.expr, span),
                    const_void: ConstVoid::NotIce,
                }))
            }
            (CheckedOptVal::Val(t), CheckedOptVal::Val(v)) => {
                // Pointer arms take the composite pointer type, a null pointer
                // constant absorbed into the other, or `void *` (6.5.15p6);
                // arithmetic arms balance under UAC (p5).
                // a wide narrow arm wins or loses by gcc's N-bit rules
                let wide_winner = match (wide_bits(&t), wide_bits(&v)) {
                    (Some(_), _) | (_, Some(_))
                        if matches!(t.val_ty(), ValTy::Int(_))
                            && matches!(v.val_ty(), ValTy::Int(_)) =>
                    {
                        Some(uac_winner(uac_kind(&t), uac_kind(&v)))
                    }
                    _ => None,
                };
                let result_ty = match (t.val_ty(), v.val_ty()) {
                    (ValTy::Int(lt), ValTy::Int(rt)) => match wide_winner {
                        Some(UacKind::Std(common)) => CType::Int(common),
                        Some(UacKind::Wide(w)) => CType::Int(w.rep),
                        None => CType::Int(IntTy::usual_arith(lt, rt)),
                    },
                    (ValTy::Float(_), ValTy::Int(_) | ValTy::Float(_))
                    | (ValTy::Int(_), ValTy::Float(_)) => {
                        float_ctype(float_common(t.scalar_ty(), v.scalar_ty()))
                    }
                    (ValTy::Ptr(lp), ValTy::Ptr(rp)) => {
                        if t.is_nullptr() && v.is_nullptr() {
                            // N3220 6.5.16p6: if both operands have type `nullptr_t`,
                            // the result has type `nullptr_t`.
                            CType::Nullptr
                        } else if let Some(common) = lp.common(rp) {
                            CType::Ptr(Box::new(common))
                        } else if matches!(lp.unqual_top(), CType::Void)
                            || matches!(rp.unqual_top(), CType::Void)
                        {
                            // gcc's `void *` rule: a `void *` arm wins
                            // over the other pointer type with qualifiers
                            // united — unless it is an *unqualified* null
                            // pointer constant, in which case the other
                            // arm's type stands (`0 ? (long *)0 : (void *)0`
                            // is `long *`). A qualified `void *` arm always
                            // wins (`0 ? (int volatile *)0 : (void const *)0`
                            // is `void const volatile *`).
                            let (void_pointee, void_is_npc, other) =
                                if matches!(lp.unqual_top(), CType::Void) {
                                    (lp, t.is_npc(), rp)
                                } else {
                                    (rp, v.is_npc(), lp)
                                };
                            if void_is_npc && void_pointee.quals().is_empty() {
                                CType::Ptr(Box::new(other.clone()))
                            } else {
                                if matches!(lp.unqual_top(), CType::Func(_))
                                    || matches!(rp.unqual_top(), CType::Func(_))
                                {
                                    self.warn_pedantic(
                                        span.clone(),
                                        "ISO C forbids conditional expression between function pointer and `void *`",
                                    );
                                }
                                let quals = lp.quals() | rp.quals();
                                CType::Ptr(Box::new(CType::qualified(quals, CType::Void)))
                            }
                        } else if t.is_npc() {
                            CType::Ptr(Box::new(rp.clone()))
                        } else if v.is_npc() {
                            CType::Ptr(Box::new(lp.clone()))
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
                let (t, v) = match wide_winner {
                    Some(UacKind::Wide(w)) => (wrap_wide(t, &w), wrap_wide(v, &w)),
                    _ => (
                        convert_val(t, result_ty.clone()),
                        convert_val(v, result_ty.clone()),
                    ),
                };
                let const_val = test_const.cond(t.const_val, v.const_val);
                let val = ValExpr::cond(test, t.val, v.val, span);
                let mut res = CheckedVal::from_scalar(val, result_ty, const_val);
                if let Some(UacKind::Wide(w)) = wide_winner {
                    res.bit_field = Some(w.narrow);
                }
                Ok(CheckedOptVal::Val(res))
            }
        }
    }

    fn check_compound_assign(
        &mut self,
        op: BinOp,
        lhs: Expr,
        rhs: Expr,
        span: Span,
    ) -> Result<CheckedOptVal> {
        if self.ty_is_vector(&lhs) {
            return self.check_vector_update(op, lhs, rhs, false, span);
        }
        let target = self.check_place(
            lhs,
            "left operand of compound assignment is not assignable",
            &span,
            false,
        )?;
        match self.check_operand(rhs)? {
            Operand::Real(rhs) if !matches!(target.ty, PlaceTy::Complex(_)) => {
                self.build_update(target, op, rhs, UpdateYield::New, span)
            }
            rhs => self.build_complex_update(target, op, rhs, UpdateYield::New, span),
        }
    }

    fn check_inc_dec(
        &mut self,
        pre: bool,
        inc: bool,
        inner: Expr,
        span: Span,
    ) -> Result<CheckedOptVal> {
        if self.ty_is_vector(&inner) {
            let op = if inc { BinOp::Add } else { BinOp::Sub };
            let one = Expr {
                kind: ExprKind::IntLit { value: 1, ty: IntTy::Int },
                span: span.clone(),
            };
            return self.check_vector_update(op, inner, one, !pre, span);
        }
        let target = self.check_place(
            inner,
            "operand of `++`/`--` is not a modifiable lvalue",
            &span,
            false,
        )?;
        let op = if inc { BinOp::Add } else { BinOp::Sub };
        let one = CheckedVal::int(
            ValExpr::int_lit(1, IntTy::Int, span.clone()),
            ConstVal::Known(1),
        );
        let yield_val = if pre {
            UpdateYield::New
        } else {
            UpdateYield::Old
        };
        if let PlaceTy::Complex(_) = target.ty {
            return self.build_complex_update(target, op, Operand::Real(one), yield_val, span);
        }
        self.build_update(target, op, one, yield_val, span)
    }

    // Single owner for read-modify-write updates (`op=`, `++`, `--`; N3220
    // 6.5.2.4, 6.5.3.1, 6.5.16.2).
    fn build_update(
        &mut self,
        target: CheckedPlace,
        op: BinOp,
        rhs: CheckedVal,
        yield_val: UpdateYield,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let place_ty = check_modifiable(&target)?;
        let value_ty = place_ty.unatomic().clone();
        // a bit-field computes as the type it reads as and yields the value
        // it now holds (the old one for postfix `++`/`--`)
        let bits = target.place.bits();
        let result = |val: ValExpr, ty: CType| match bits {
            Some(bits) => bit_field_value(val, &place_ty, bits),
            None => CheckedVal::from_scalar(val, ty, ConstVal::NotIce),
        };
        let CheckedPlace { place, prelude, .. } = target;
        match (&value_ty, rhs.val_ty()) {
            (CType::Ptr(pointee), ValTy::Int(_)) if matches!(op, BinOp::Add | BinOp::Sub) => {
                let (index, elem_size) = self.ptr_stride(pointee, rhs.val, &span)?;
                let dir = if op == BinOp::Add {
                    PtrStepDir::Add
                } else {
                    PtrStepDir::Sub
                };
                let val = wrap_val(
                    prelude,
                    ValExpr::ptr_update(place, dir, elem_size, index, yield_val, span.clone()),
                    &span,
                );
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    value_ty,
                    ConstVal::NotIce,
                )))
            }
            // a floating side computes in the floating common type (6.5.16.2p3)
            (
                CType::Int(_)
                | CType::Float
                | CType::Double
                | CType::LongDouble
                | CType::Float32
                | CType::Float64
                | CType::Float32x
                | CType::Float64x
                | CType::Float128
                | CType::Float16,
                ValTy::Int(_) | ValTy::Float(_),
            ) if (rhs.scalar_ty().is_float() || !value_ty.is_integer())
                && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div) =>
            {
                let place_sty = scalar_ty_of(&place_ty);
                let comp_ty = float_common(place_sty, rhs.scalar_ty());
                let rhs = convert_val(rhs, float_ctype(comp_ty));
                let fop = match op {
                    BinOp::Add => FBinOp::Add,
                    BinOp::Sub => FBinOp::Sub,
                    BinOp::Mul => FBinOp::Mul,
                    _ => FBinOp::Div,
                };
                let val = wrap_val(
                    prelude,
                    ValExpr::float_update(
                        place,
                        place_sty,
                        fop,
                        comp_ty,
                        rhs.val,
                        yield_val,
                        span.clone(),
                    ),
                    &span,
                );
                Ok(CheckedOptVal::Val(result(val, value_ty)))
            }
            (lt, ValTy::Int(r_ity)) if lt.int().is_some() => {
                let l_ity = lt.int().unwrap();
                // a wide bit-field lhs computes as under gcc's binary
                // rules against the rhs (or, for shifts, in its declared
                // type, where the store truncates the result anyway)
                let wide_lhs = bits.and_then(|b| match bit_field_ty(&place_ty, b.width) {
                    Err(n) if n.width > 32 => Some(WideBits { narrow: n, rep: l_ity }),
                    _ => None,
                });
                let (ibin, comp_ty, rhs) = match (wide_lhs, op) {
                    (Some(w), BinOp::Shl | BinOp::Shr) => {
                        let (ibin, comp_ty, rhs_ty) = resolve_int_op(op, w.rep, r_ity);
                        (ibin, comp_ty, convert_val(rhs, CType::Int(rhs_ty)).val)
                    }
                    (Some(w), _) => {
                        let rhs_kind = match wide_bits(&rhs) {
                            Some(rw) => UacKind::Wide(rw),
                            None => UacKind::Std(r_ity),
                        };
                        match uac_winner(UacKind::Wide(w), rhs_kind) {
                            UacKind::Std(common) => {
                                let (ibin, _, _) = resolve_int_op(op, common, common);
                                (ibin, common, convert_val(rhs, CType::Int(common)).val)
                            }
                            UacKind::Wide(w) => {
                                let (ibin, comp_ty, _) = resolve_int_op(op, w.rep, w.rep);
                                (ibin, comp_ty, wrap_wide(rhs, &w).val)
                            }
                        }
                    }
                    _ => {
                        let read_ity = match bits.map(|b| bit_field_ty(&place_ty, b.width)) {
                            Some(Ok(ty)) => ty.int().expect("bit-fields read as integers"),
                            Some(Err(_)) => IntTy::Int,
                            None => l_ity,
                        };
                        let (ibin, comp_ty, rhs_ty) = resolve_int_op(op, read_ity, r_ity);
                        (ibin, comp_ty, convert_val(rhs, CType::Int(rhs_ty)).val)
                    }
                };
                let val = wrap_val(
                    prelude,
                    ValExpr::int_update(place, l_ity, ibin, comp_ty, rhs, yield_val, span.clone()),
                    &span,
                );
                Ok(CheckedOptVal::Val(result(val, CType::Int(l_ity))))
            }
            _ => Err(span.into_error(anyhow!(
                "invalid operands to `{op}=` (`{place_ty}` and `{}`)",
                rhs.to_ctype()
            ))),
        }
    }

    fn check_unary(&mut self, op: UnOp, inner: Expr, span: Span) -> Result<CheckedOptVal> {
        if self.ty_is_vector(&inner) {
            return self.check_vector_unary(op, inner, span);
        }
        let operand = match op {
            UnOp::Not => self.check_test(inner)?,
            _ => match self.check_operand(inner)? {
                Operand::Real(v) => v,
                Operand::Complex(c) => return self.check_complex_unary(op, c, span),
            },
        };
        match op {
            // a floating operand is not promoted; `-` flips its sign (6.5.4.3)
            UnOp::Plus | UnOp::Neg if operand.scalar_ty().is_float() => {
                let ty = float_ctype(operand.scalar_ty());
                let val = match op {
                    UnOp::Plus => ValExpr::with_span(operand.val, span),
                    _ => ValExpr::float_neg(operand.val, span),
                };
                Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                    val,
                    ty,
                    ConstVal::NotIce,
                )))
            }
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
                // a wide narrow type is not promoted: `-x`/`~x` compute
                // (and wrap) in it, gcc-style
                if let Some(w) = wide_bits(&operand) {
                    if op == UnOp::Plus {
                        let mut operand = operand;
                        operand.val = ValExpr::with_span(operand.val, span);
                        return Ok(CheckedOptVal::Val(operand));
                    }
                    let uop = if op == UnOp::Neg {
                        IntUnOp::Neg
                    } else {
                        IntUnOp::BitNot
                    };
                    let const_val = operand.const_val.int_un(uop, w.rep, &span);
                    let val = ValExpr::int_un(uop, operand.val, span);
                    let res = CheckedVal::from_scalar(val, CType::Int(w.rep), const_val);
                    return Ok(CheckedOptVal::Val(wrap_wide(res, &w)));
                }
                let promoted = ity.promote();
                let operand = convert_val(operand, CType::Int(promoted));
                let (val, const_val) = match op {
                    UnOp::Plus => (ValExpr::with_span(operand.val, span), operand.const_val),
                    UnOp::Neg => {
                        let c = operand.const_val.int_un(IntUnOp::Neg, promoted, &span);
                        (ValExpr::int_un(IntUnOp::Neg, operand.val, span), c)
                    }
                    UnOp::BitNot => {
                        let c = operand.const_val.int_un(IntUnOp::BitNot, promoted, &span);
                        (ValExpr::int_un(IntUnOp::BitNot, operand.val, span), c)
                    }
                    UnOp::Not => unreachable!(),
                };
                Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)))
            }
            // `!` accepts any scalar (a pointer tests against null) and yields a 0/1 `int`
            UnOp::Not => {
                let const_val = operand.const_val.log_not();
                let val = ValExpr::log_not(operand.val, span);
                Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)))
            }
        }
    }

    fn check_cast(&mut self, parsed: ParsedType, inner: Expr, span: Span) -> Result<CheckedOptVal> {
        // a variably modified target's bounds are evaluated before the operand
        let (ty, bounds) = self.resolve_type_name(parsed, &span)?;
        let ty = ty.unatomic().clone();
        if matches!(ty.unqual_top(), CType::Func(_)) {
            return Err(span.into_error(anyhow!("cast specifies function type")));
        }
        // a cast to `void` discards its operand's value, if any (6.3.2.2)
        if *ty.unqual_top() == CType::Void {
            self.nodiscard_suppress += 1;
            let inner = self.check_void(inner);
            self.nodiscard_suppress -= 1;
            let inner = inner?;
            return Ok(CheckedOptVal::Void(CheckedVoid {
                expr: VoidExpr::cast(inner.expr, span),
                const_void: ConstVoid::NotIce,
            }));
        }
        // to a complex type from any arithmetic one (6.3.1.6, 6.3.1.7p1)
        if let Some(real) = ty.complex_real() {
            let real = scalar_ty_of(real);
            let operand = self.check_operand(inner)?;
            if !operand.is_arithmetic() {
                return Err(
                    span.into_error(anyhow!("cannot convert `{}` to `{ty}`", operand.ctype()))
                );
            }
            let expr = to_complex(operand, real).with_span(span);
            return Ok(CheckedOptVal::Agg(CheckedAgg {
                expr,
                ty: ty.without_top_quals(),
            }));
        }
        // a cast to or from a vector type: same-size reinterpretation
        if ty.is_vector() || self.ty_is_vector(&inner) {
            return self.check_vector_cast(ty, inner, span);
        }
        // A cast to a record type (a GNU extension): the operand must
        // be a compatible aggregate value, which passes through.
        if ty.record().is_some() {
            return match self.check_maybe_void(inner)? {
                CheckedOptVal::Agg(a) if a.ty.compatible(ty.unatomic()) => {
                    Ok(CheckedOptVal::Agg(CheckedAgg {
                        expr: a.expr,
                        ty: ty.without_top_quals(),
                    }))
                }
                _ => {
                    Err(span.into_error(anyhow!("conversion to non-scalar type `{ty}` requested")))
                }
            };
        }
        // a floating constant as the immediate operand of a cast (6.6p6)
        let (float_lit, long_double_lit) = match inner.kind {
            ExprKind::FloatLit { value, .. } => (Some(value), None),
            ExprKind::LongDoubleLit { value, .. } => (None, Some(value)),
            _ => (None, None),
        };
        let operand = match self.check_operand(inner)? {
            Operand::Real(v) => v,
            // from a complex type to a real or integer one (6.3.1.7p2)
            Operand::Complex(c) => {
                let CastTarget::Scalar(target) = resolve_cast_target(ty, &span)? else {
                    unreachable!("void cast handled above");
                };
                if !target.is_arithmetic() {
                    return Err(span.into_error(anyhow!("cannot convert `{}` to `{target}`", c.ty)));
                }
                let v = complex_to_real(c, &target);
                let const_val = if bounds.is_empty() {
                    v.const_val
                } else {
                    ConstVal::NotIce
                };
                let val = ValExpr::with_span(v.val, span);
                let checked = CheckedVal::from_scalar(val, target, const_val);
                return Ok(CheckedOptVal::Val(checked));
            }
        };
        // `nullptr` casts to a pointer type or `bool`, never to another integer (6.3.1.2)
        if operand.is_nullptr()
            && let CType::Int(to) = ty
            && to != IntTy::Bool
        {
            return Err(span.into_error(anyhow!("cannot convert `nullptr` to `{to}`")));
        }
        if operand.is_nullptr()
            && matches!(ty.unqual_top(), CType::Enum(e) if e.0.underlying() != Some(IntTy::Bool))
        {
            return Err(span.into_error(anyhow!("cannot convert `nullptr` to `{ty}`")));
        }
        let CastTarget::Scalar(target) = resolve_cast_target(ty, &span)? else {
            unreachable!("void cast handled above");
        };
        let from_ty = operand.scalar_ty();
        let target_sty = scalar_ty_of(&target);
        // no conversion exists between pointers and floating types (6.5.5p4)
        if from_ty == ScalarTy::Ptr && target_sty.is_float() {
            return Err(span.into_error(anyhow!(
                "pointer value used where a floating-point value was expected"
            )));
        }
        if from_ty.is_float() && target_sty == ScalarTy::Ptr {
            return Err(span.into_error(anyhow!(
                "cannot convert a floating-point value to a pointer type"
            )));
        }
        let is_void_ptr_npc = matches!(target.unqual_top(), CType::Ptr(inner) if *inner.unqual_top() == CType::Void)
            && from_ty.int().is_some()
            && operand.const_val.is_zero();
        let const_val = if !bounds.is_empty() {
            ConstVal::NotIce
        } else {
            match (float_lit, long_double_lit, target_sty.int()) {
                (Some(value), _, Some(to)) => fold_float_cast(value, to, &span),
                (_, Some(value), Some(to)) => fold_long_double_cast(value, to, &span),
                _ => operand.const_val.convert(from_ty, target_sty),
            }
        };
        let val = ValExpr::convert(operand.val, target_sty, span.clone());
        let val = with_bounds(bounds, val, &span);
        // a cast converts without qualification constraints (6.5.4p4): the
        // target's qualifiers, added or dropped, are the result's
        let checked =
            CheckedVal::from_scalar(val, target, const_val).with_void_ptr_npc(is_void_ptr_npc);
        Ok(CheckedOptVal::Val(checked))
    }

    // Whether an expression's type is a GNU vector (probed unevaluated).
    // Operator results are decided structurally from their operands and
    // casts/compound literals from their written type, so probing a
    // deeply nested operand never rechecks its whole subtree (that made
    // long unary/binary chains exponential). Only places and calls fall
    // back to `generic_ctrl_ty`. Warnings the probe raises are discarded;
    // the real check re-emits them.
    fn ty_is_vector(&mut self, expr: &Expr) -> bool {
        let saved = self.warnings.len();
        let found = match &expr.kind {
            ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::LogAnd | BinOp::LogOr => false,
                _ => self.ty_is_vector(lhs) || self.ty_is_vector(rhs),
            },
            ExprKind::Comma { rhs, .. } => self.ty_is_vector(rhs),
            ExprKind::Unary { op: UnOp::Not, .. } => false,
            ExprKind::Unary { expr, .. } => self.ty_is_vector(expr),
            ExprKind::IncDec { expr, .. } => self.ty_is_vector(expr),
            ExprKind::Assign { lhs, .. } | ExprKind::CompoundAssign { lhs, .. } => {
                self.ty_is_vector(lhs)
            }
            ExprKind::Cond { cond, then, els } => {
                let mid = match then {
                    Some(then) => self.ty_is_vector(then),
                    None => self.ty_is_vector(cond),
                };
                mid || self.ty_is_vector(els)
            }
            ExprKind::Cast { ty, .. }
            | ExprKind::CompoundLit(ty, ..)
            | ExprKind::ConvertVector { ty, .. }
            | ExprKind::VaArg { ty, .. } => self
                .resolve_type(ty.clone(), &expr.span)
                .map(|t| t.is_vector())
                .unwrap_or(false),
            ExprKind::Generic { .. } => match self.resolve_selection(expr.clone()) {
                Ok(sel) => self.ty_is_vector(&sel),
                Err(_) => false,
            },
            ExprKind::Call { callee, .. } if matches!(&callee.kind, ExprKind::Ident { name } if name == "__builtin_choose_expr") => {
                match self.resolve_selection(expr.clone()) {
                    Ok(sel) => self.ty_is_vector(&sel),
                    Err(_) => false,
                }
            }
            _ => self
                .generic_ctrl_ty(expr.clone())
                .ok()
                .and_then(|r| r.ok())
                .is_some_and(|t| t.is_vector()),
        };
        self.warnings.truncate(saved);
        found
    }

    // Whether an expression's value is a GNU vector comparison result
    // (or derived from one by operators gcc propagates the property
    // through): gcc converts such a value to any vector type of the
    // same byte size, bitwise, where a plain vector of another type
    // would not convert. Casts, calls and variables break the property;
    // a binary operator keeps it from its left operand (or its right
    // when the left is a scalar broadcast), a conditional keeps it only
    // when both arms have it, and a scalar comparison never creates it.
    fn expr_cmp_derived(&mut self, expr: &Expr) -> bool {
        let saved = self.warnings.len();
        let found = match &expr.kind {
            ExprKind::Binary { op, lhs, rhs } => {
                if is_comparison(*op) {
                    self.ty_is_vector(lhs) || self.ty_is_vector(rhs)
                } else if self.ty_is_vector(lhs) {
                    self.expr_cmp_derived(lhs)
                } else {
                    self.expr_cmp_derived(rhs)
                }
            }
            ExprKind::Unary { op: UnOp::Not, .. } => false,
            ExprKind::Unary { expr, .. } => self.expr_cmp_derived(expr),
            ExprKind::Comma { rhs, .. } => self.expr_cmp_derived(rhs),
            ExprKind::Cond { cond, then, els } => {
                let mid = match then {
                    Some(then) => then,
                    None => cond,
                };
                self.expr_cmp_derived(mid) && self.expr_cmp_derived(els)
            }
            ExprKind::Generic { .. } => match self.resolve_selection(expr.clone()) {
                Ok(sel) => self.expr_cmp_derived(&sel),
                Err(_) => false,
            },
            ExprKind::Call { callee, .. } if matches!(&callee.kind, ExprKind::Ident { name } if name == "__builtin_choose_expr") => {
                match self.resolve_selection(expr.clone()) {
                    Ok(sel) => self.expr_cmp_derived(&sel),
                    Err(_) => false,
                }
            }
            // `__builtin_shuffle` propagates from its source vectors,
            // not its mask (and not in the 2-argument form, whose second
            // argument is the mask); `__builtin_shufflevector` does not
            // propagate at all (gcc)
            ExprKind::Call { callee, args } if matches!(&callee.kind, ExprKind::Ident { name } if name == "__builtin_shuffle") =>
            {
                let mut it = args.iter();
                let first = it.next().is_some_and(|a| self.expr_cmp_derived(a));
                first || (args.len() == 3 && it.next().is_some_and(|a| self.expr_cmp_derived(a)))
            }
            _ => false,
        };
        self.warnings.truncate(saved);
        found
    }

    // The elements of a checked vector value, as scalar values of its
    // element type: cloned stores for a literal vector, loads from its
    // storage otherwise (each load evaluates the aggregate once through
    // its place form).
    fn vector_elems(
        &mut self,
        agg: CheckedAgg,
        span: &Span,
    ) -> Result<(Vec<CheckedVal>, Vec<checked::Stmt>)> {
        let (elem, bytes) = agg.ty.vector().expect("vector operand");
        let elem = elem.clone();
        let elem_size = elem.layout().expect("vector element is complete").size;
        let count = (bytes / elem_size) as usize;
        if let AggExprKind::Union(init) = agg.expr.kind() {
            let mut elems = Vec::with_capacity(count);
            let mut simple = true;
            for i in 0..count {
                match init
                    .stores()
                    .iter()
                    .find(|(off, _)| *off == i as u64 * elem_size)
                {
                    Some((_, InitValue::Scalar(v))) => {
                        let const_val = match v.kind() {
                            ValExprKind::IntLit(lit) => ConstVal::Known(*lit),
                            _ => ConstVal::NotIce,
                        };
                        elems.push(CheckedVal::from_scalar(v.clone(), elem.clone(), const_val));
                    }
                    Some(_) => {
                        simple = false;
                        break;
                    }
                    None => elems.push(zero_elem(&elem, span)),
                }
            }
            if simple {
                return Ok((elems, Vec::new()));
            }
        }
        let sty = scalar_ty_of(&elem);
        let load_from = |base: Place| -> Vec<CheckedVal> {
            (0..count)
                .map(|i| {
                    let val = ValExpr::load(
                        Place::member(base.clone(), i as u64 * elem_size),
                        sty,
                        span.clone(),
                    );
                    CheckedVal::from_scalar(val, elem.clone(), ConstVal::NotIce)
                })
                .collect()
        };
        match agg.expr.kind() {
            AggExprKind::Place(p) => Ok((load_from(p.clone()), Vec::new())),
            // Anything else (a call, a compound literal's prelude, ...)
            // is materialized into a hidden object evaluated once; the
            // caller runs the returned prelude before the loads.
            _ if self.static_init == StaticInit::None && self.current_func.is_some() => {
                let (func, _) = self.current_func.clone().unwrap();
                let (qual_ty, obj_ty) =
                    self.resolve_complete_object(agg.ty.clone(), "vector operand", span)?;
                let obj = self
                    .info
                    .insert_local(func, String::new(), obj_ty.clone(), span.clone());
                self.qual_objs.insert(obj, qual_ty);
                let layout = agg.ty.layout().expect("vector operand complete");
                let decl = match &obj_ty {
                    ObjectTy::Vector { layout, .. } | ObjectTy::Array { layout, .. } => {
                        LocalDecl::array(
                            obj,
                            *layout,
                            Some(vec![(0, InitValue::Agg(agg.expr))]),
                            span.clone(),
                        )
                    }
                    ObjectTy::Record { layout, .. } => LocalDecl::record(
                        obj,
                        *layout,
                        Some(vec![(0, InitValue::Agg(agg.expr))]),
                        span.clone(),
                    ),
                    _ => unreachable!("vector operand object shapes"),
                };
                let _ = layout;
                Ok((
                    load_from(Place::local(obj)),
                    vec![checked::Stmt::decls(vec![decl], span.clone())],
                ))
            }
            _ => Ok((load_from(Place::agg(agg.expr.clone())), Vec::new())),
        }
    }

    fn agg_from_elems(elems: Vec<CheckedVal>, ty: CType, span: &Span) -> AggExpr {
        let (elem, bytes) = ty.vector().expect("vector result");
        let elem_size = elem.layout().expect("vector element is complete").size;
        let stores = elems
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i as u64 * elem_size, InitValue::Scalar(v.val)))
            .collect();
        AggExpr::from_array_init(
            ArrayInit::new(stores, bytes),
            ty.layout().expect("vector result is complete"),
            span.clone(),
        )
    }

    // One side of a vector binary operation: a vector's elements, or a
    // scalar broadcast to every lane.
    fn vector_side_elems(
        &mut self,
        expr: Expr,
        span: &Span,
    ) -> Result<(Vec<CheckedVal>, CType, Vec<checked::Stmt>)> {
        if self.ty_is_vector(&expr) {
            let agg = match self.check_maybe_void(expr)? {
                CheckedOptVal::Agg(a) => a,
                other => {
                    return Err(span.clone().into_error(anyhow!(
                        "vector operand has non-vector type `{}`",
                        opt_ctype(&other)
                    )));
                }
            };
            let ty = agg.ty.clone();
            let (elems, prelude) = self.vector_elems(agg, span)?;
            Ok((elems, ty, prelude))
        } else {
            Ok((vec![self.check_val(expr)?], CType::Void, Vec::new()))
        }
    }

    fn invalid_vector_operands(op: BinOp, l: &CType, r: &CType, span: &Span) -> Error {
        span.clone().into_error(anyhow!(
            "invalid operands to binary `{op}` (`{l}` and `{r}`)"
        ))
    }

    // Elementwise binary operations on vectors (GNU): both operands
    // vectors of one byte size, or one a broadcast scalar. Arithmetic
    // and shifts compute in the left element type; comparisons yield a
    // signed integer vector of the same lane count with -1/0 lanes.
    fn check_vector_agg(&mut self, expr: Expr, span: &Span) -> Result<CheckedAgg> {
        match self.check_maybe_void(expr)? {
            CheckedOptVal::Agg(a) if a.ty.is_vector() => Ok(a),
            other => Err(span.clone().into_error(anyhow!(
                "invalid type argument (have `{}`)",
                opt_ctype(&other)
            ))),
        }
    }

    // Reinterpret a vector or same-size scalar through a materialized
    // temporary (automatic context) or directly from its storage
    // (static context), loading the destination lanes/bytes.
    fn check_vector_cast(&mut self, ty: CType, inner: Expr, span: Span) -> Result<CheckedOptVal> {
        let scalar_size =
            |t: &CType| -> Option<u64> { Some(scalar_ty_of(t).machine_ty().size() as u64) };
        if let Some((dst_elem, dst_bytes)) = ty.vector().map(|(e, b)| (e.clone(), b)) {
            let dst_elem = dst_elem.clone();
            let dst_ty = ty.unqual_top().clone();
            enum Src {
                Agg(CheckedAgg),
                Scalar(CheckedVal),
            }
            // Check the operand once and dispatch on its checked form.
            let src = match self.check_maybe_void(inner)? {
                CheckedOptVal::Agg(agg) if agg.ty.is_vector() => {
                    let (_, sb) = agg.ty.vector().unwrap();
                    if sb != dst_bytes {
                        return Err(span.into_error(anyhow!(
                            "cannot convert a vector of type `{}` to type `{ty}` which has different size",
                            agg.ty
                        )));
                    }
                    Src::Agg(agg)
                }
                CheckedOptVal::Agg(agg) => {
                    return Err(span.into_error(anyhow!(
                        "`{}` value used where a scalar is required",
                        agg.ty
                    )));
                }
                CheckedOptVal::Void(_) => {
                    return Err(
                        span.into_error(anyhow!("void value not ignored as it ought to be"))
                    );
                }
                CheckedOptVal::Val(v) => {
                    if scalar_size(&v.to_ctype()) != Some(dst_bytes) {
                        return Err(span.into_error(anyhow!(
                            "cannot convert a value of type `{}` to vector type `{ty}` which has different size",
                            v.to_ctype()
                        )));
                    }
                    Src::Scalar(v)
                }
            };
            let dst_esize = dst_elem.layout().expect("vector element complete").size;
            let count = (dst_bytes / dst_esize) as usize;
            let sty = scalar_ty_of(&dst_elem);
            let load_elems = |base: Place| -> Vec<CheckedVal> {
                (0..count)
                    .map(|i| {
                        let val = ValExpr::load(
                            Place::member(base.clone(), i as u64 * dst_esize),
                            sty,
                            span.clone(),
                        );
                        CheckedVal::from_scalar(val, dst_elem.clone(), ConstVal::NotIce)
                    })
                    .collect()
            };
            let automatic = self.static_init == StaticInit::None && self.current_func.is_some();
            return Ok(match (src, automatic) {
                (Src::Agg(agg), true) => {
                    let (func, _) = self.current_func.clone().unwrap();
                    let (qual_ty, obj_ty) =
                        self.resolve_complete_object(agg.ty.clone(), "cast", &span)?;
                    let obj = self.info.insert_local(func, String::new(), obj_ty.clone(), span.clone());
                    self.qual_objs.insert(obj, qual_ty);
                    let decl = match &obj_ty {
                        ObjectTy::Vector { layout, .. } | ObjectTy::Array { layout, .. } => {
                            LocalDecl::array(obj, *layout, Some(vec![(0, InitValue::Agg(agg.expr))]), span.clone())
                        }
                        ObjectTy::Record { layout, .. } => {
                            LocalDecl::record(obj, *layout, Some(vec![(0, InitValue::Agg(agg.expr))]), span.clone())
                        }
                        _ => unreachable!("vector source object shapes"),
                    };
                    let elems = load_elems(Place::local(obj));
                    let agg_expr = Self::agg_from_elems(elems, dst_ty.clone(), &span);
                    let expr = wrap_agg(vec![checked::Stmt::decls(vec![decl], span.clone())], agg_expr, &span);
                    CheckedOptVal::Agg(CheckedAgg { expr, ty: dst_ty })
                }
                (Src::Agg(agg), false) => {
                    let elems = load_elems(Place::agg(agg.expr));
                    let expr = Self::agg_from_elems(elems, dst_ty.clone(), &span);
                    CheckedOptVal::Agg(CheckedAgg { expr, ty: dst_ty })
                }
                (Src::Scalar(v), true) => {
                    let (func, _) = self.current_func.clone().unwrap();
                    let src_ty = v.to_ctype();
                    let (qual_ty, obj_ty) =
                        self.resolve_complete_object(src_ty, "cast", &span)?;
                    let obj = self.info.insert_local(func, String::new(), obj_ty.clone(), span.clone());
                    self.qual_objs.insert(obj, qual_ty);
                    let decl = match &obj_ty {
                        ObjectTy::Scalar(s) => {
                            LocalDecl::scalar(obj, s.scalar_ty(), Some(v.val), span.clone())
                        }
                        _ => unreachable!("scalar source"),
                    };
                    let elems = load_elems(Place::local(obj));
                    let agg_expr = Self::agg_from_elems(elems, dst_ty.clone(), &span);
                    let expr = wrap_agg(vec![checked::Stmt::decls(vec![decl], span.clone())], agg_expr, &span);
                    CheckedOptVal::Agg(CheckedAgg { expr, ty: dst_ty })
                }
                (Src::Scalar(_), false) => {
                    return Err(span.into_error(anyhow!(
                        "casting a scalar to a vector type in a static initializer is not yet supported (TBD)"
                    )))
                }
            });
        }
        // vector to a same-size scalar
        let CastTarget::Scalar(target) = resolve_cast_target(ty.clone(), &span)? else {
            unreachable!("void cast handled above");
        };
        let agg = self.check_vector_agg(inner, &span)?;
        let sv = agg.ty.clone();
        let (_, sb) = sv.vector().unwrap();
        if scalar_size(&target) != Some(sb) {
            return Err(span.into_error(anyhow!(
                "cannot convert a vector of type `{sv}` to type `{ty}` which has different size"
            )));
        }
        let sty = scalar_ty_of(&target);
        let automatic = self.static_init == StaticInit::None && self.current_func.is_some();
        let (val, prelude) = if automatic {
            let (func, _) = self.current_func.clone().unwrap();
            let (qual_ty, obj_ty) = self.resolve_complete_object(agg.ty.clone(), "cast", &span)?;
            let obj = self
                .info
                .insert_local(func, String::new(), obj_ty.clone(), span.clone());
            self.qual_objs.insert(obj, qual_ty);
            let layout = agg.ty.layout().expect("vector source complete");
            let decl = LocalDecl::array(
                obj,
                layout,
                Some(vec![(0, InitValue::Agg(agg.expr))]),
                span.clone(),
            );
            (
                ValExpr::load(Place::local(obj), sty, span.clone()),
                vec![checked::Stmt::decls(vec![decl], span.clone())],
            )
        } else {
            (
                ValExpr::load(Place::agg(agg.expr), sty, span.clone()),
                Vec::new(),
            )
        };
        let val = wrap_val(prelude, val, &span);
        Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
            val,
            target,
            ConstVal::NotIce,
        )))
    }

    // `__builtin_shuffle(v1, v2?, mask)` (GNU): result lane i is
    // `mask[i]`-th of the concatenated sources; a constant mask folds,
    // a runtime mask selects.
    fn check_shuffle(&mut self, args: Vec<Expr>, span: &Span) -> Result<CheckedOptVal> {
        if !(2..=3).contains(&args.len()) {
            return Err(span.clone().into_error(anyhow!(
                "`__builtin_shuffle` takes 2 or 3 argument(s), but {} given",
                args.len()
            )));
        }
        let mut args = args.into_iter();
        let first = args.next().unwrap();
        let (v1, v2, mask_expr) = if args.len() == 2 {
            let second = args.next().unwrap();
            let mask = args.next().unwrap();
            (first, Some(second), mask)
        } else {
            let mask = args.next().unwrap();
            (first, None, mask)
        };
        let agg1 = self.check_vector_agg(v1, span)?;
        let (elem, _) = agg1.ty.vector().unwrap();
        let elem = elem.clone();
        let (mut sources, mut prelude) = self.vector_elems(agg1, span)?;
        if let Some(v2) = v2 {
            let agg2 = self.check_vector_agg(v2, span)?;
            let (elems2, p2) = self.vector_elems(agg2, span)?;
            sources.extend(elems2);
            prelude.extend(p2);
        }
        let mask_agg = self.check_vector_agg(mask_expr, span)?;
        if mask_agg.ty.vector().unwrap().0.unqual_top().int().is_none() {
            return Err(span.clone().into_error(anyhow!(
                "`__builtin_shuffle` last argument must be an integer vector"
            )));
        }
        let (mask_elems, p3) = self.vector_elems(mask_agg, span)?;
        prelude.extend(p3);
        let result_ty = CType::Vector(
            Box::new(elem.clone()),
            mask_elems.len() as u64 * elem.layout().expect("element complete").size,
        );
        let mut out = Vec::with_capacity(mask_elems.len());
        for m in &mask_elems {
            let picked = match m.const_val {
                ConstVal::Known(k) if k >= 0 && (k as usize) < sources.len() => {
                    let s = &sources[k as usize];
                    let const_val = match s.const_val {
                        ConstVal::Known(v) => ConstVal::Known(v),
                        _ => ConstVal::NotIce,
                    };
                    CheckedVal::from_scalar(s.val.clone(), elem.clone(), const_val)
                }
                ConstVal::Known(_) => zero_elem(&elem, span),
                _ => {
                    let index = convert_val(
                        CheckedVal::from_scalar(m.val.clone(), m.to_ctype(), ConstVal::NotIce),
                        CType::Int(IntTy::Long),
                    );
                    let mut acc = zero_elem(&elem, span);
                    for (k2, s) in sources.iter().enumerate().rev() {
                        let lit = CheckedVal::int(
                            ValExpr::int_lit(k2 as i128, IntTy::Long, span.clone()),
                            ConstVal::Known(k2 as i128),
                        );
                        let pred =
                            ValExpr::cmp(IPred::Eq, index.val.clone(), lit.val, span.clone());
                        acc = CheckedVal::from_scalar(
                            ValExpr::cond(pred, s.val.clone(), acc.val, span.clone()),
                            elem.clone(),
                            ConstVal::NotIce,
                        );
                    }
                    acc
                }
            };
            out.push(convert_val(picked, elem.clone()));
        }
        let expr = wrap_agg(
            prelude,
            Self::agg_from_elems(out, result_ty.clone(), span),
            span,
        );
        Ok(CheckedOptVal::Agg(CheckedAgg {
            expr,
            ty: result_ty.unqual_top().clone(),
        }))
    }

    // `__builtin_shufflevector(v1, v2, idx...)` (clang-style, accepted by
    // gcc): the result has one lane per index argument, each a constant
    // index into the concatenated sources; -1 yields a zero lane (gcc
    // leaves it undefined).
    fn check_shufflevector(&mut self, args: Vec<Expr>, span: &Span) -> Result<CheckedOptVal> {
        if args.len() < 3 {
            return Err(span.clone().into_error(anyhow!(
                "`__builtin_shufflevector` requires at least three arguments, but {} given",
                args.len()
            )));
        }
        let mut args = args.into_iter();
        let agg_of = |this: &mut Self, e: Expr| -> Result<CheckedAgg> {
            match this.check_maybe_void(e)? {
                CheckedOptVal::Agg(a) if a.ty.is_vector() => Ok(a),
                _ => Err(span.clone().into_error(anyhow!(
                    "`__builtin_shufflevector` arguments must be vectors"
                ))),
            }
        };
        let agg1 = agg_of(self, args.next().unwrap())?;
        let agg2 = agg_of(self, args.next().unwrap())?;
        let (elem1, _) = agg1.ty.vector().unwrap();
        let (elem2, _) = agg2.ty.vector().unwrap();
        if !elem1.compatible(elem2) {
            return Err(span.clone().into_error(anyhow!(
                "`__builtin_shufflevector` argument vectors must have the same element type"
            )));
        }
        let elem = elem1.clone();
        let elem_size = elem.layout().expect("element complete").size;
        let (mut sources, mut prelude) = self.vector_elems(agg1, span)?;
        let (elems2, p2) = self.vector_elems(agg2, span)?;
        let total = sources.len() + elems2.len();
        sources.extend(elems2);
        prelude.extend(p2);
        let mut out = Vec::with_capacity(args.len());
        for idx_expr in args {
            let idx_span = idx_expr.span.clone();
            let checked = self.check_unevaluated_val(idx_expr)?;
            let Some(idx) = checked
                .scalar_ty()
                .int()
                .and_then(|_| checked.const_val.into_ice().ok().flatten())
            else {
                return Err(idx_span.into_error(anyhow!(
                    "`__builtin_shufflevector` element index is not an integer constant"
                )));
            };
            let picked = if idx == -1 {
                zero_elem(&elem, span)
            } else if idx >= 0 && (idx as usize) < total {
                let s = &sources[idx as usize];
                let const_val = match s.const_val {
                    ConstVal::Known(v) => ConstVal::Known(v),
                    _ => ConstVal::NotIce,
                };
                CheckedVal::from_scalar(s.val.clone(), elem.clone(), const_val)
            } else {
                return Err(idx_span.into_error(anyhow!(
                    "invalid element index `{idx}` to `__builtin_shufflevector`"
                )));
            };
            out.push(convert_val(picked, elem.clone()));
        }
        let result_ty = CType::Vector(Box::new(elem), out.len() as u64 * elem_size);
        let expr = wrap_agg(
            prelude,
            Self::agg_from_elems(out, result_ty.clone(), span),
            span,
        );
        Ok(CheckedOptVal::Agg(CheckedAgg {
            expr,
            ty: result_ty.unqual_top().clone(),
        }))
    }

    fn check_convertvector(
        &mut self,
        expr: Expr,
        parsed: ast::ParsedType,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let (dst, _) = self.resolve_type_name(parsed, &span)?;
        let Some((dst_elem, _)) = dst.vector().map(|(e, b)| (e.clone(), b)) else {
            return Err(span.into_error(anyhow!(
                "second argument to `__builtin_convertvector` must be a vector type (have `{dst}`)"
            )));
        };
        let agg = self.check_vector_agg(expr, &span)?;
        let src_count = agg.ty.vector_count().unwrap_or(0);
        let dst_count = dst.vector_count().unwrap_or(0);
        if src_count != dst_count {
            return Err(span.into_error(anyhow!(
                "`__builtin_convertvector` number of elements of the first argument vector and the second argument vector type should be the same"
            )));
        }
        let (elems, prelude) = self.vector_elems(agg, &span)?;
        let out: Vec<CheckedVal> = elems
            .into_iter()
            .map(|v| convert_val(v, dst_elem.clone()))
            .collect();
        let result_ty = dst.unqual_top().clone();
        let expr = wrap_agg(
            prelude,
            Self::agg_from_elems(out, result_ty.clone(), &span),
            &span,
        );
        Ok(CheckedOptVal::Agg(CheckedAgg { expr, ty: result_ty }))
    }

    fn check_vector_binary(
        &mut self,
        op: BinOp,
        lhs: Expr,
        rhs: Expr,
        span: Span,
    ) -> Result<CheckedOptVal> {
        if matches!(op, BinOp::LogAnd | BinOp::LogOr) {
            return Err(Self::invalid_vector_operands(
                op,
                &CType::Void,
                &CType::Void,
                &span,
            ));
        }
        let (l_elems, l_ty, l_prelude) = self.vector_side_elems(lhs, &span)?;
        let (r_elems, r_ty, r_prelude) = self.vector_side_elems(rhs, &span)?;
        let (l_elems, r_elems, vec_ty) = match (l_ty.is_vector(), r_ty.is_vector()) {
            (true, true) => {
                if l_ty.vector().unwrap().1 != r_ty.vector().unwrap().1 {
                    return Err(Self::invalid_vector_operands(op, &l_ty, &r_ty, &span));
                }
                (l_elems, r_elems, l_ty.clone())
            }
            (true, false) => (l_elems, r_elems, l_ty.clone()),
            (false, true) => (l_elems, r_elems, r_ty.clone()),
            (false, false) => unreachable!("vector dispatch"),
        };
        // a pointer cannot broadcast into a vector operation
        let ptr_lane = |elems: &[CheckedVal]| {
            elems
                .first()
                .is_some_and(|v| v.scalar_ty() == ScalarTy::Ptr)
        };
        if (!l_ty.is_vector() && ptr_lane(&l_elems)) || (!r_ty.is_vector() && ptr_lane(&r_elems)) {
            let lt = if l_ty.is_vector() {
                l_ty.clone()
            } else {
                l_elems[0].to_ctype()
            };
            let rt = if r_ty.is_vector() {
                r_ty.clone()
            } else {
                r_elems[0].to_ctype()
            };
            return Err(Self::invalid_vector_operands(op, &lt, &rt, &span));
        }
        let (result_elems, result_ty) =
            self.vector_binop_elems(op, &vec_ty, &l_elems, &r_elems, &r_ty, &span)?;
        let mut prelude = l_prelude;
        prelude.extend(r_prelude);
        let expr = wrap_agg(
            prelude,
            Self::agg_from_elems(result_elems, result_ty.clone(), &span),
            &span,
        );
        Ok(CheckedOptVal::Agg(CheckedAgg {
            expr,
            ty: result_ty.unqual_top().clone(),
        }))
    }

    // The elementwise core shared by binary operators and compound
    // assignment: `l` holds the vector's lanes (or one broadcast scalar
    // when `l_is_scalar`), `r` likewise; `vec_ty` is the vector operand's
    // type (the left one's when both are vectors).
    fn vector_binop_elems(
        &mut self,
        op: BinOp,
        vec_ty: &CType,
        l_elems: &[CheckedVal],
        r_elems: &[CheckedVal],
        r_ty: &CType,
        span: &Span,
    ) -> Result<(Vec<CheckedVal>, CType)> {
        let (elem, bytes) = vec_ty.vector().expect("vector type");
        let elem = elem.clone();
        let count = (bytes / elem.layout().expect("element complete").size) as usize;
        let l_ity = elem.unqual_top().int();
        let l_float = matches!(
            elem.unqual_top(),
            CType::Float
                | CType::Double
                | CType::Float32
                | CType::Float64
                | CType::Float16
                | CType::LongDouble
                | CType::Float128
        );
        let r_is_vec = r_ty.is_vector();
        let r_elem = if r_is_vec {
            r_ty.vector().unwrap().0.clone()
        } else {
            CType::Void
        };
        let r_ity = r_elem.unqual_top().int();
        let r_float = matches!(
            r_elem.unqual_top(),
            CType::Float
                | CType::Double
                | CType::Float32
                | CType::Float64
                | CType::Float16
                | CType::LongDouble
                | CType::Float128
        );
        let invalid = || Self::invalid_vector_operands(op, vec_ty, r_ty, span);
        let lane = |elems: &[CheckedVal], i: usize| -> CheckedVal {
            let v = &elems[i.min(elems.len() - 1)];
            let const_val = match v.const_val {
                ConstVal::Known(k) => ConstVal::Known(k),
                _ => ConstVal::NotIce,
            };
            CheckedVal::from_scalar(v.val.clone(), v.to_ctype(), const_val)
        };
        let comparison = is_comparison(op);
        let shift = matches!(op, BinOp::Shl | BinOp::Shr);
        // Kind checks: integer ops take integer lanes, floating ops take
        // floating lanes (a scalar must convert to the lane kind).
        if l_float {
            if shift
                || matches!(
                    op,
                    BinOp::Rem | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor
                )
            {
                return Err(invalid());
            }
            if r_is_vec && !r_float {
                return Err(invalid());
            }
        } else if r_float && r_is_vec {
            return Err(invalid());
        }
        if comparison {
            let result_elem = match elem.unqual_top() {
                CType::Float | CType::Float32 => CType::Int(IntTy::Int),
                CType::Double | CType::Float64 => CType::Int(IntTy::Long),
                CType::Float16 => CType::Int(IntTy::Short),
                // long double's and _Float128's same-size signed integer
                // is __int128
                CType::LongDouble | CType::Float128 => CType::Int(IntTy::Int128),
                CType::Int(i) => CType::Int(match i {
                    IntTy::Char | IntTy::SChar | IntTy::UChar => IntTy::SChar,
                    IntTy::Short | IntTy::UShort => IntTy::Short,
                    IntTy::Int | IntTy::UInt => IntTy::Int,
                    IntTy::Long | IntTy::ULong => IntTy::Long,
                    IntTy::LongLong | IntTy::ULongLong => IntTy::LongLong,
                    IntTy::Int128 | IntTy::UInt128 => IntTy::Int128,
                    IntTy::Bool => IntTy::SChar,
                    IntTy::BitPrecise { width, .. } => {
                        IntTy::BitPrecise { width: *width, signed: true }
                    }
                }),
                _ => return Err(invalid()),
            };
            let mut out = Vec::with_capacity(count);
            for i in 0..count {
                let (l, r) = (lane(l_elems, i), lane(r_elems, i));
                let v = if l_float {
                    let l = convert_val(l, elem.clone());
                    let r = convert_val(r, elem.clone());
                    match check_float_binary(op, l, r, span.clone())? {
                        CheckedOptVal::Val(v) => v,
                        _ => return Err(invalid()),
                    }
                } else {
                    let r_ity = r.scalar_ty().int().or(r_ity).unwrap_or(IntTy::Int);
                    let common = IntTy::usual_arith(l_ity.unwrap(), r_ity);
                    let pred = resolve_cmp_pred(op, common.is_signed());
                    let l = convert_val(l, CType::Int(common));
                    let r = convert_val(r, CType::Int(common));
                    let const_val = l.const_val.cmp(r.const_val, pred);
                    let val = ValExpr::cmp(pred, l.val, r.val, span.clone());
                    CheckedVal::int(val, const_val)
                };
                let v = convert_val(v, result_elem.clone());
                let result_ity = result_elem.unqual_top().int().expect("mask lane type");
                let const_val = match v.const_val {
                    ConstVal::Known(k) => ConstVal::Known(-k),
                    _ => ConstVal::NotIce,
                };
                let val = ValExpr::int_bin(
                    IBinOp::Mul,
                    v.val,
                    ValExpr::int_lit(-1, result_ity, span.clone()),
                    span.clone(),
                );
                out.push(CheckedVal::from_scalar(val, result_elem.clone(), const_val));
            }
            return Ok((out, CType::Vector(Box::new(result_elem), bytes)));
        }
        if l_float {
            let mut out = Vec::with_capacity(count);
            for i in 0..count {
                let l = convert_val(lane(l_elems, i), elem.clone());
                let r = convert_val(lane(r_elems, i), elem.clone());
                match check_float_binary(op, l, r, span.clone())? {
                    CheckedOptVal::Val(v) => out.push(v),
                    _ => return Err(invalid()),
                }
            }
            return Ok((out, vec_ty.unqual_top().clone()));
        }
        let l_ity = l_ity.expect("integer lanes");
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let l = lane(l_elems, i);
            let r = lane(r_elems, i);
            let (const_val, val) = if shift {
                let l = convert_val(l, elem.clone());
                let r_ity = r.scalar_ty().int().or(r_ity).unwrap_or(IntTy::Int);
                let (mut ibin, _, rhs_ty) = resolve_int_op(op, l_ity, r_ity);
                // lanes compute in the element type (no promotion), so a
                // right shift follows the element's own signedness
                if op == BinOp::Shr {
                    ibin = if l_ity.is_signed() {
                        IBinOp::AShr
                    } else {
                        IBinOp::LShr
                    };
                }
                let r = convert_val(r, CType::Int(rhs_ty));
                let val = ValExpr::int_bin(ibin, l.val.clone(), r.val.clone(), span.clone());
                let const_val = l.const_val.int_bin(r.const_val, ibin, l_ity, rhs_ty, span);
                (const_val, val)
            } else {
                let (mut ibin, _, _) = resolve_int_op(op, l_ity, l_ity);
                // as above, `/`/`%` follow the element signedness, not the
                // promoted usual-arithmetic type's
                ibin = match (op, l_ity.is_signed()) {
                    (BinOp::Div, true) => IBinOp::SDiv,
                    (BinOp::Div, false) => IBinOp::UDiv,
                    (BinOp::Rem, true) => IBinOp::SRem,
                    (BinOp::Rem, false) => IBinOp::URem,
                    _ => ibin,
                };
                let l = convert_val(l, elem.clone());
                let r = convert_val(r, elem.clone());
                let val = ValExpr::int_bin(ibin, l.val.clone(), r.val.clone(), span.clone());
                let const_val = l.const_val.int_bin(r.const_val, ibin, l_ity, l_ity, span);
                (const_val, val)
            };
            out.push(CheckedVal::from_scalar(val, elem.clone(), const_val));
        }
        Ok((out, vec_ty.unqual_top().clone()))
    }

    fn check_vector_unary(&mut self, op: UnOp, inner: Expr, span: Span) -> Result<CheckedOptVal> {
        let agg = match self.check_maybe_void(inner)? {
            CheckedOptVal::Agg(a) => a,
            _ => unreachable!("vector dispatch"),
        };
        let ty = agg.ty.clone();
        if op == UnOp::Plus {
            return Ok(CheckedOptVal::Agg(agg));
        }
        if op == UnOp::Not {
            return Err(span.into_error(anyhow!("wrong type argument to unary `!` (have `{ty}`)")));
        }
        let (elem, _) = ty.vector().expect("vector operand");
        let elem = elem.clone();
        let (elems, prelude) = self.vector_elems(agg, &span)?;
        let is_float = matches!(
            elem.unqual_top(),
            CType::Float
                | CType::Double
                | CType::Float32
                | CType::Float64
                | CType::Float16
                | CType::LongDouble
                | CType::Float128
        );
        if is_float && op == UnOp::BitNot {
            return Err(span.into_error(anyhow!("wrong type argument (`{ty}`) to unary `-`/`~`")));
        }
        let out: Vec<CheckedVal> = elems
            .into_iter()
            .map(|v| {
                if is_float {
                    CheckedVal::from_scalar(
                        ValExpr::float_neg(v.val, span.clone()),
                        elem.clone(),
                        ConstVal::NotIce,
                    )
                } else {
                    let ity = elem.unqual_top().int().expect("integer lanes");
                    let uop = if op == UnOp::Neg {
                        IntUnOp::Neg
                    } else {
                        IntUnOp::BitNot
                    };
                    let const_val = v.const_val.int_un(uop, ity, &span);
                    CheckedVal::from_scalar(
                        ValExpr::int_un(uop, v.val, span.clone()),
                        elem.clone(),
                        const_val,
                    )
                }
            })
            .collect();
        let expr = wrap_agg(prelude, Self::agg_from_elems(out, ty.clone(), &span), &span);
        Ok(CheckedOptVal::Agg(CheckedAgg {
            expr,
            ty: ty.unqual_top().clone(),
        }))
    }

    // Compound assignment (and `++`/`--`) on a vector place: elementwise
    // update through the shared binary core, assigning the whole result.
    fn check_vector_update(
        &mut self,
        op: BinOp,
        lhs: Expr,
        rhs: Expr,
        yield_old: bool,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let target = self.check_place(
            lhs,
            "left operand of compound assignment is not assignable",
            &span,
            false,
        )?;
        let place_ty = check_modifiable(&target)?;
        let (elem, bytes) = place_ty.vector().expect("vector dispatch");
        let elem = elem.clone();
        let elem_size = elem.layout().expect("element complete").size;
        let count = (bytes / elem_size) as usize;
        let CheckedPlace { place, prelude: target_prelude, .. } = target;
        let old_elems: Vec<CheckedVal> = (0..count)
            .map(|i| {
                let val = ValExpr::load(
                    Place::member(place.clone(), i as u64 * elem_size),
                    scalar_ty_of(&elem),
                    span.clone(),
                );
                CheckedVal::from_scalar(val, elem.clone(), ConstVal::NotIce)
            })
            .collect();
        let (r_elems, r_ty, r_prelude) = self.vector_side_elems(rhs, &span)?;
        let (new_elems, result_ty) =
            self.vector_binop_elems(op, &place_ty, &old_elems, &r_elems, &r_ty, &span)?;
        let mut prelude = target_prelude;
        prelude.extend(r_prelude);
        let layout = place_ty.layout().expect("vector place complete");
        let new_agg = Self::agg_from_elems(new_elems, result_ty.clone(), &span);
        let assign = AggExpr::assign(place, new_agg, span.clone());
        let (yielded, prelude) = if yield_old {
            // Snapshot the old lanes into a hidden object first: loads
            // taken after the assignment would read the new values.
            let (func, _) = self
                .current_func
                .clone()
                .expect("compound assign in a function");
            let (qual_ty, obj_ty) =
                self.resolve_complete_object(place_ty.clone(), "postfix update", &span)?;
            let obj = self
                .info
                .insert_local(func, String::new(), obj_ty, span.clone());
            self.qual_objs.insert(obj, qual_ty);
            let old_stores: Vec<(u64, InitValue)> = old_elems
                .into_iter()
                .enumerate()
                .map(|(i, v)| (i as u64 * elem_size, InitValue::Scalar(v.val)))
                .collect();
            let decl = LocalDecl::array(obj, layout, Some(old_stores), span.clone());
            let mut prelude = prelude;
            prelude.insert(0, checked::Stmt::decls(vec![decl], span.clone()));
            let old_agg = AggExpr::place(Place::local(obj), layout, span.clone());
            (
                AggExpr::comma(
                    VoidExpr::discard_agg(assign, span.clone()),
                    old_agg,
                    span.clone(),
                ),
                prelude,
            )
        } else {
            (assign, prelude)
        };
        Ok(CheckedOptVal::Agg(CheckedAgg {
            expr: wrap_agg(prelude, yielded, &span),
            ty: result_ty.unqual_top().clone(),
        }))
    }

    fn check_binary(
        &mut self,
        op: BinOp,
        lhs: Expr,
        rhs: Expr,
        span: Span,
    ) -> Result<CheckedOptVal> {
        if matches!(op, BinOp::LogAnd | BinOp::LogOr) {
            let l = self.check_test(lhs)?;
            let rhs_dead = matches!(
                (op, l.const_val.truth()),
                (BinOp::LogAnd, Some(false)) | (BinOp::LogOr, Some(true))
            );
            let r = self.with_dead(rhs_dead, |this| this.check_test(rhs))?;
            let logic = if op == BinOp::LogAnd {
                LogicOp::And
            } else {
                LogicOp::Or
            };
            let const_val = l.const_val.logic(r.const_val, logic);
            let val = ValExpr::logic(logic, l.val, r.val, span);
            return Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)));
        }
        if self.ty_is_vector(&lhs) || self.ty_is_vector(&rhs) {
            return self.check_vector_binary(op, lhs, rhs, span);
        }
        let (l, r) = match (self.check_operand(lhs)?, self.check_operand(rhs)?) {
            (Operand::Real(l), Operand::Real(r)) => (l, r),
            (l, r) => return self.check_complex_binary(op, l, r, span),
        };

        if l.scalar_ty().is_float() || r.scalar_ty().is_float() {
            return check_float_binary(op, l, r, span);
        }

        let (l_ity, r_ity) = match (l.val_ty(), r.val_ty()) {
            (ValTy::Int(lt), ValTy::Int(rt)) => (lt, rt),
            _ => return self.check_ptr_binary(op, l, r, span),
        };

        // a wide (>32) narrow bit-field operand computes under gcc's
        // N-bit typing: when the narrow type wins the usual arithmetic
        // conversions both operands convert to it (wrap at its width)
        // and the result wraps there; a 64-bit standard winner is plain.
        let lw = wide_bits(&l);
        let rw = wide_bits(&r);
        if lw.is_some() || rw.is_some() {
            if matches!(op, BinOp::Shl | BinOp::Shr) {
                if let Some(lw) = lw {
                    let (ibin, _, rhs_ty) = resolve_int_op(op, lw.rep, r_ity);
                    let r = convert_val(r, CType::Int(rhs_ty));
                    let const_val = l
                        .const_val
                        .int_bin(r.const_val, ibin, lw.rep, rhs_ty, &span);
                    let val = ValExpr::int_bin(ibin, l.val, r.val, span);
                    let res = CheckedVal::from_scalar(val, CType::Int(lw.rep), const_val);
                    return Ok(CheckedOptVal::Val(if op == BinOp::Shl {
                        wrap_wide(res, &lw)
                    } else {
                        CheckedVal { bit_field: Some(lw.narrow), ..res }
                    }));
                }
                // a wide shift count alone promotes ordinarily below
            } else {
                let winner = uac_winner(uac_kind(&l), uac_kind(&r));
                if is_comparison(op) {
                    return Ok(match winner {
                        UacKind::Std(common) => {
                            let pred = resolve_cmp_pred(op, common.is_signed());
                            let l = convert_val(l, CType::Int(common));
                            let r = convert_val(r, CType::Int(common));
                            let const_val = l.const_val.cmp(r.const_val, pred);
                            let val = ValExpr::cmp(pred, l.val, r.val, span);
                            CheckedOptVal::Val(CheckedVal::int(val, const_val))
                        }
                        UacKind::Wide(w) => {
                            let l = wrap_wide(l, &w);
                            let r = wrap_wide(r, &w);
                            let pred = resolve_cmp_pred(op, w.narrow.signed);
                            let const_val = l.const_val.cmp(r.const_val, pred);
                            let val = ValExpr::cmp(pred, l.val, r.val, span);
                            CheckedOptVal::Val(CheckedVal::int(val, const_val))
                        }
                    });
                }
                return Ok(match winner {
                    UacKind::Std(common) => {
                        let (ibin, comp_ty, rhs_ty) = resolve_int_op(op, common, common);
                        let l = convert_val(l, CType::Int(comp_ty));
                        let r = convert_val(r, CType::Int(rhs_ty));
                        let const_val =
                            l.const_val
                                .int_bin(r.const_val, ibin, comp_ty, rhs_ty, &span);
                        let val = ValExpr::int_bin(ibin, l.val, r.val, span);
                        CheckedOptVal::Val(CheckedVal::int(val, const_val))
                    }
                    UacKind::Wide(w) => {
                        let l = wrap_wide(l, &w);
                        let r = wrap_wide(r, &w);
                        let (ibin, comp_ty, _) = resolve_int_op(op, w.rep, w.rep);
                        let const_val =
                            l.const_val
                                .int_bin(r.const_val, ibin, comp_ty, w.rep, &span);
                        let val = ValExpr::int_bin(ibin, l.val, r.val, span);
                        let res = CheckedVal::from_scalar(val, CType::Int(w.rep), const_val);
                        CheckedOptVal::Val(wrap_wide(res, &w))
                    }
                });
            }
        }

        if is_comparison(op) {
            let common = IntTy::usual_arith(l_ity, r_ity);
            let pred = resolve_cmp_pred(op, common.is_signed());
            let l = convert_val(l, CType::Int(common));
            let r = convert_val(r, CType::Int(common));
            let const_val = l.const_val.cmp(r.const_val, pred);
            let val = ValExpr::cmp(pred, l.val, r.val, span);
            return Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)));
        }

        let (ibin, comp_ty, rhs_ty) = resolve_int_op(op, l_ity, r_ity);
        let l = convert_val(l, CType::Int(comp_ty));
        let r = convert_val(r, CType::Int(rhs_ty));
        let const_val = l
            .const_val
            .int_bin(r.const_val, ibin, comp_ty, rhs_ty, &span);
        let val = ValExpr::int_bin(ibin, l.val, r.val, span);
        Ok(CheckedOptVal::Val(CheckedVal::int(val, const_val)))
    }

    fn check_ptr_binary(
        &mut self,
        op: BinOp,
        l: CheckedVal,
        r: CheckedVal,
        span: Span,
    ) -> Result<CheckedOptVal> {
        if is_comparison(op) {
            let (lhs, rhs) = match (op, l.val_ty(), r.val_ty()) {
                // gcc and clang accept comparisons of distinct pointer types
                // with an always-on warning (an error under `-Werror` and
                // `-pedantic-errors`); the addresses compare as usual. A
                // `void *` equality against an object pointer is the
                // ordinary compatible conversion and stays silent, while
                // against a function pointer it keeps its pedantic warning.
                (BinOp::Eq | BinOp::Ne, ValTy::Ptr(lp), ValTy::Ptr(rp)) => {
                    if (l.is_void_ptr() || r.is_void_ptr())
                        && !lp.compatible_ignoring_quals(rp)
                        && !l.is_npc()
                        && !r.is_npc()
                        && (matches!(lp.unqual_top(), CType::Func(_))
                            || matches!(rp.unqual_top(), CType::Func(_)))
                    {
                        self.warn_pedantic(
                            span.clone(),
                            "ISO C forbids comparison between function pointer and `void *`",
                        );
                    } else if distinct_pointer_compare(lp, rp, &l, &r, true) {
                        self.warn_always(
                            span.clone(),
                            format!(
                                "comparison of distinct pointer types (`{}` and `{}`)",
                                l.to_ctype(),
                                r.to_ctype()
                            ),
                        );
                    }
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
                    if !l.is_nullptr() && !r.is_nullptr() =>
                {
                    if distinct_pointer_compare(lp, rp, &l, &r, false) {
                        self.warn_always(
                            span.clone(),
                            format!(
                                "comparison of distinct pointer types (`{}` and `{}`)",
                                l.to_ctype(),
                                r.to_ctype()
                            ),
                        );
                    }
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
            let val = ValExpr::cmp(pred, lhs, rhs, span);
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
            (BinOp::Add | BinOp::Sub, ValTy::Ptr(_), ValTy::Int(_)) => {
                let (ptr, pointee) = l.into_ptr().ok().unwrap();
                let (index, elem_size) = self.ptr_stride(&pointee, r.val, &span)?;
                let dir = if op == BinOp::Add {
                    PtrStepDir::Add
                } else {
                    PtrStepDir::Sub
                };
                let val = ValExpr::ptr_step(ptr, index, dir, elem_size, false, span);
                Ok(CheckedOptVal::Val(CheckedVal::ptr(val, pointee, false)))
            }
            (BinOp::Add, ValTy::Int(_), ValTy::Ptr(_)) => {
                let (ptr, pointee) = r.into_ptr().ok().unwrap();
                let (index, elem_size) = self.ptr_stride(&pointee, l.val, &span)?;
                let val = ValExpr::ptr_step(ptr, index, PtrStepDir::Add, elem_size, true, span);
                Ok(CheckedOptVal::Val(CheckedVal::ptr(val, pointee, false)))
            }
            // pointers to arrays of run-time size differ in bytes, divided
            // by that size
            (BinOp::Sub, ValTy::Ptr(lp), ValTy::Ptr(rp))
                if lp.compatible_ignoring_quals(rp)
                    && (lp.is_runtime_array() || rp.is_runtime_array()) =>
            {
                let runtime = if lp.is_runtime_array() { lp } else { rp };
                let size = to_long(self.runtime_size(runtime, &span)?, &span);
                let bytes = ValExpr::ptr_diff(l.val, r.val, 1, span.clone());
                let val = ValExpr::int_bin(IBinOp::SDiv, bytes, size, span);
                Ok(CheckedOptVal::Val(CheckedVal::int(val, ConstVal::NotIce)))
            }
            (BinOp::Sub, ValTy::Ptr(lp), ValTy::Ptr(rp)) if lp.compatible_ignoring_quals(rp) => {
                // Both sides must point to complete types even when compatible
                // (e.g. `int (*)[3]` minus `int (*)[]`).
                let elem_size = self.resolve_ptr_step(lp, &span)?;
                if *lp.unqual_top() != CType::Void {
                    self.resolve_ptr_step(rp, &span)?;
                }
                if elem_size == 0 {
                    return Err(
                        span.into_error(anyhow!("arithmetic on pointer to an empty aggregate"))
                    );
                }
                let val = ValExpr::ptr_diff(l.val, r.val, elem_size, span);
                Ok(CheckedOptVal::Val(CheckedVal::int(val, ConstVal::NotIce)))
            }
            _ => Err(span.into_error(anyhow!(
                "invalid operands to binary `{op}` (`{}` and `{}`)",
                l.to_ctype(),
                r.to_ctype()
            ))),
        }
    }

    fn convert_assign(&mut self, dst: &CType, src: CheckedVal) -> Result<CheckedVal> {
        self.convert_assign_ctx(dst, src, DiscardCtx::Internal)
    }

    fn convert_assign_ctx(
        &mut self,
        dst: &CType,
        src: CheckedVal,
        ctx: DiscardCtx,
    ) -> Result<CheckedVal> {
        if let (CType::Ptr(dp), ValTy::Ptr(sp)) = (dst.unqual_top(), src.val_ty())
            && !src.is_npc()
        {
            if !pointee_assignable(dp, sp, true, false) && pointee_assignable(dp, sp, true, true) {
                self.warn_pedantic(
                    src.span().clone(),
                    format!(
                        "ISO C forbids conversion between function pointer and `void *` (`{}` to `{dst}`)",
                        src.to_ctype()
                    ),
                );
            } else if pointee_sign_mismatch(dp, sp) {
                self.warn_pedantic(
                    src.span().clone(),
                    format!(
                        "pointer targets differ in signedness in conversion from `{}` to `{dst}`",
                        src.to_ctype()
                    ),
                );
            }
        }
        // Discarding top-level pointee qualifiers (`const char *` to
        // `char *`) is a constraint violation gcc only warns about
        // (`-Wdiscarded-qualifiers`, an error under `-pedantic-errors`);
        // deeper mismatches (`char **` to `const char **`, `_Atomic`
        // differences) stay errors, as in gcc.
        if let Some(dropped) = discarded_pointer_quals(dst, &src) {
            if let Some(prefix) = ctx.prefix() {
                self.warn_always(
                    src.span().clone(),
                    format!("{prefix} discards '{dropped}' qualifier from pointer target type"),
                );
            }
            return Ok(convert_val(src, dst.unatomic().clone()));
        }
        convert_assign(dst, src)
    }

    fn require_layout(&mut self, ty: &CType, op: &str, span: &Span) -> Result<Layout> {
        if *ty.unqual_top() == CType::Void {
            self.warn_pedantic(span.clone(), format!("ISO C forbids `{op}` on `void`"));
        }
        if matches!(ty.unqual_top(), CType::Func(_)) && op != "alignas" {
            self.warn_pedantic(
                span.clone(),
                format!("ISO C forbids `{op}` on a function type"),
            );
        }
        require_layout(ty, op, span)
    }

    fn resolve_ptr_step(&mut self, pointee: &CType, span: &Span) -> Result<i64> {
        if *pointee.unqual_top() == CType::Void {
            self.warn_pedantic(span.clone(), "ISO C forbids arithmetic on `void *`");
        }
        if matches!(pointee.unqual_top(), CType::Func(_)) {
            self.warn_pedantic(
                span.clone(),
                "ISO C forbids arithmetic on a pointer to a function",
            );
        }
        resolve_ptr_step(pointee, span)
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

// Function specifiers (6.7.4) belong on functions only: an object or
// parameter carrying `inline`/`_Noreturn` is a constraint violation.
fn check_func_specs(specs: FuncSpecs, kind: &str, name: Option<&str>, span: &Span) -> Result<()> {
    let spec = if specs.inline {
        Some("inline")
    } else if specs.noreturn {
        Some("_Noreturn")
    } else {
        None
    };
    let Some(spec) = spec else { return Ok(()) };
    let msg = match name {
        Some(name) => format!("{kind} `{name}` declared `{spec}`"),
        None => format!("{kind} declared `{spec}`"),
    };
    Err(span.clone().into_error(anyhow!("{msg}")))
}

fn check_storage_class(
    storage: StorageSpecs,
    ctx: StorageCtx,
    is_function: bool,
    span: &Span,
) -> Result<()> {
    let err = |msg: String| Err(span.clone().into_error(anyhow!("{msg}")));
    if storage.thread_local {
        if ctx == StorageCtx::Param {
            return err("storage class `_Thread_local` is not allowed on a parameter".into());
        }
        if is_function {
            return err(
                "storage class `_Thread_local` is not allowed on a function declaration".into(),
            );
        }
        if ctx == StorageCtx::Block
            && !matches!(
                storage.class,
                Some(StorageClass::Static | StorageClass::Extern)
            )
        {
            return err(
                "block-scope `_Thread_local` variable must also be `static` or `extern`".into(),
            );
        }
    }
    if storage.constexpr {
        if ctx == StorageCtx::Param {
            return err("storage class `constexpr` is not allowed on a parameter".into());
        }
        if is_function {
            return err("`constexpr` is not allowed on a function declaration".into());
        }
        if storage.thread_local {
            return err("`constexpr` cannot be combined with `_Thread_local`".into());
        }
    }
    let Some(class) = storage.class else {
        return Ok(());
    };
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
        StorageClass::Extern => Ok(()),
        StorageClass::Static if !is_function || ctx == StorageCtx::File => Ok(()),
        // a block-scope function declaration may only be `extern` (6.7.2p6)
        StorageClass::Static => err("invalid storage class `static` for a block-scope function \
             declaration"
            .into()),
        // `typedef` declarations are handled by `declare_typedef` before
        // this is consulted; one reaching here (a parameter, say, is caught
        // above) names no object this context can declare.
        StorageClass::Typedef => err("`typedef` is not allowed in this declaration".into()),
    }
}

// The mode name a `mode` attribute carries (`QI`, `__word__`, ...),
// normalised past the `__...__` spelling. Anything but one identifier
// argument is the wrong number of arguments, as gcc reports it.
fn mode_attr_name(attr: &ast::Attr) -> Result<String> {
    match &attr.args {
        ast::AttrArgs::Ident(name) => Ok(
            match name.strip_prefix("__").and_then(|n| n.strip_suffix("__")) {
                Some(inner) if !inner.is_empty() => inner.to_owned(),
                _ => name.clone(),
            },
        ),
        _ => Err(attr.span.clone().into_error(anyhow!(
            "wrong number of arguments specified for `mode` attribute"
        ))),
    }
}

// One `mode` applied to one type. Modes are grouped by the kind of the
// base type: integer modes re-width an integer type (preserving
// signedness), `SF`/`DF`/`XF` re-kind a floating type, 64-bit modes
// (including `pointer`) may name a pointer type, and everything else is
// gcc's "applied to inappropriate type" error.
fn apply_one_mode(ty: CType, name: &str, attr: &ast::Attr) -> Result<CType> {
    let inappropriate = |attr: &ast::Attr, name: &str| {
        attr.span
            .clone()
            .into_error(anyhow!("mode `{name}` applied to inappropriate type"))
    };
    let tbd = |attr: &ast::Attr, name: &str| {
        attr.span.clone().into_error(anyhow!(
            "`mode({name})` attribute is not yet supported (TBD)"
        ))
    };
    let bits: u32 = match name {
        "QI" | "byte" => 8,
        "HI" => 16,
        "SI" => 32,
        "DI" | "word" | "pointer" | "unwind_word" => 64,
        "TI" => 128,
        "SF" | "DF" | "XF" => {
            let quals = ty.quals();
            let target = match (name, ty.without_top_quals()) {
                ("SF", CType::Float | CType::Double | CType::LongDouble) => CType::Float,
                ("DF", CType::Float | CType::Double | CType::LongDouble) => CType::Double,
                (_, CType::Float | CType::Double | CType::LongDouble) => CType::LongDouble,
                _ => return Err(inappropriate(attr, name)),
            };
            return Ok(CType::qualified(quals, target));
        }
        "TF" | "HC" | "XC" | "TC" => return Err(tbd(attr, name)),
        _ => {
            return Err(attr
                .span
                .clone()
                .into_error(anyhow!("unknown machine mode `{name}`")));
        }
    };
    let quals = ty.quals();
    let rebuild = |t: CType| CType::qualified(quals, t);
    match ty.without_top_quals() {
        CType::Int(it) if it != IntTy::Bool => {
            let signed = it.is_signed();
            let int_ty = match (signed, bits) {
                (true, 8) => IntTy::SChar,
                (true, 16) => IntTy::Short,
                (true, 32) => IntTy::Int,
                (true, 64) => IntTy::Long,
                (true, _) => IntTy::Int128,
                (false, 8) => IntTy::UChar,
                (false, 16) => IntTy::UShort,
                (false, 32) => IntTy::UInt,
                (false, 64) => IntTy::ULong,
                (false, _) => IntTy::UInt128,
            };
            Ok(rebuild(CType::Int(int_ty)))
        }
        CType::Enum(e) => match e.0.underlying() {
            None => Err(tbd(attr, name)),
            Some(u) if bits < u.bits() => Err(attr
                .span
                .clone()
                .into_error(anyhow!("specified mode too small for enumerated values"))),
            Some(u) if bits == u.bits() => Ok(ty),
            Some(_) => Err(attr.span.clone().into_error(anyhow!(
                "`mode({name})` on enumeration is not yet supported (TBD)"
            ))),
        },
        CType::Ptr(_) if bits == 64 => Ok(ty),
        CType::Ptr(_) => Err(attr
            .span
            .clone()
            .into_error(anyhow!("invalid pointer mode `{name}`"))),
        _ => Err(inappropriate(attr, name)),
    }
}

// The GNU attributes chellsey implements or deliberately accepts (the
// hint- and warning-only ones are accepted and ignored): the single list
// `__has_attribute` / `__has_c_attribute` answer from, in normalized
// (no leading/trailing `__`) spelling. Add an attribute here when sema
// starts honoring or accepting it; the TBD list below stays disjoint.
pub(crate) const KNOWN_GNU_ATTRIBUTES: &[&str] = &[
    "access",
    "alias",
    "aligned",
    "always_inline",
    "alloc_align",
    "alloc_size",
    "artificial",
    "assume_aligned",
    "cleanup",
    "cold",
    "common",
    "const",
    "constructor",
    "deprecated",
    "destructor",
    "error",
    "externally_visible",
    "fallthrough",
    "flatten",
    "format",
    "format_arg",
    "gnu_inline",
    "hot",
    "ifunc",
    "malloc",
    "may_alias",
    "mode",
    "no_icf",
    "no_reorder",
    "nocommon",
    "noclone",
    "noinline",
    "noipa",
    "nonnull",
    "noreturn",
    "packed",
    "pure",
    "reproducible",
    "retain",
    "returns_twice",
    "returns_nonnull",
    "sentinel",
    "section",
    "symver",
    "tls_model",
    "transparent_union",
    "unsequenced",
    "unused",
    "used",
    "vector_size",
    "visibility",
    "warning",
    "warn_unused_result",
    "weak",
    "weakref",
];

pub(crate) fn is_known_gnu_attribute(name: &str) -> bool {
    KNOWN_GNU_ATTRIBUTES.contains(&name) && !gnu_attr_is_tbd(name)
}

// The single answer to `__has_builtin`: every builtin dispatch table in
// sema (`is_builtin_name` over the library/int/overflow/math specs and
// the `matches!` list, plus the atomic builtins), the keyword-like
// builtins the parser handles directly, and `__builtin_c23_va_start` in
// C23 modes. New builtins added to those tables show up here for free.
pub(crate) fn is_known_builtin(name: &str, mode: LangMode) -> bool {
    Sema::is_builtin_name(name)
        || Sema::is_atomic_builtin(name)
        || matches!(
            name,
            "__builtin_offsetof"
                | "__builtin_va_arg"
                | "__builtin_types_compatible_p"
                | "__builtin_va_start"
                | "__builtin_va_end"
                | "__builtin_va_copy"
                | "__builtin_va_arg_pack"
                | "__builtin_va_arg_pack_len"
        )
        || (name == "__builtin_c23_va_start" && mode.std >= Std::C23)
}

// The GNU attributes whose meaning would change layout, ABI, or codegen if
// honored — silently ignoring them would miscompile, so they are TBD.
// Hint-only and warning-only GNU attributes (`unused`, `noinline`, `cold`,
// `format`, ...) are accepted and ignored instead, as are unknown ones.
// (The 32-bit calling-convention attributes `stdcall`, `fastcall`,
// `thiscall`, and the native `sysv_abi` are not here: gcc accepts
// and ignores them on x86-64 SysV — a `-Wattributes` warning at most
// — so they are simply accepted like other ignored attributes.)
fn gnu_attr_is_tbd(name: &str) -> bool {
    matches!(
        name,
        "bnd_instrument"
            | "bnd_legacy"
            | "bnd_legacy_load_bypass"
            | "copy"
            | "interrupt"
            | "model"
            | "ms_abi"
            // `ms_struct` (MSVC bit-field allocation) is TBD rather
            // than silently laying out with SysV rules; `gcc_struct`
            // names this backend's default and is accepted.
            | "ms_struct"
            | "naked"
            | "regparm"
    )
}

// A literal null: `0`, `nullptr`, or a cast of one (`(void *)0`, `NULL`).
// gcc's `-Wnonnull` fires for these, not for variables that merely hold null.
fn expr_is_null_literal(kind: &ExprKind) -> bool {
    match kind {
        ExprKind::Nullptr => true,
        ExprKind::IntLit { value, .. } => *value == 0,
        ExprKind::Cast { expr, .. } => expr_is_null_literal(&expr.kind),
        _ => false,
    }
}

// ---- `format` attribute checking (-Wformat) ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum FmtLen {
    None,
    Hh,
    H,
    L,
    Ll,
    J,
    Z,
    T,
    LongDouble,
}

impl FmtLen {
    fn str(self) -> &'static str {
        match self {
            FmtLen::None => "",
            FmtLen::Hh => "hh",
            FmtLen::H => "h",
            FmtLen::L => "l",
            FmtLen::Ll => "ll",
            FmtLen::J => "j",
            FmtLen::Z => "z",
            FmtLen::T => "t",
            FmtLen::LongDouble => "L",
        }
    }
}

// Convert a one-based n$ relative to the variadic arguments to a
// one-based call argument. Without '$' the digits belong to the width.
fn fmt_position(bs: &[u8], i: &mut usize, first: usize) -> Option<usize> {
    let mut end = *i;
    let mut n = 0usize;
    while let Some(digit @ b'0'..=b'9') = bs.get(end) {
        n = n.saturating_mul(10).saturating_add((digit - b'0') as usize);
        end += 1;
    }
    if end == *i || bs.get(end) != Some(&b'$') {
        return None;
    }
    *i = end + 1;
    Some(first.saturating_add(n))
}

fn parse_fmt_length(bs: &[u8], i: &mut usize) -> FmtLen {
    if *i + 1 < bs.len() && bs[*i] == b'h' && bs[*i + 1] == b'h' {
        *i += 2;
        return FmtLen::Hh;
    }
    if *i + 1 < bs.len() && bs[*i] == b'l' && bs[*i + 1] == b'l' {
        *i += 2;
        return FmtLen::Ll;
    }
    if *i >= bs.len() {
        return FmtLen::None;
    }
    let len = match bs[*i] {
        b'h' => FmtLen::H,
        b'l' => FmtLen::L,
        b'j' => FmtLen::J,
        b'z' => FmtLen::Z,
        b't' => FmtLen::T,
        b'L' => FmtLen::LongDouble,
        b'q' => FmtLen::Ll,
        _ => return FmtLen::None,
    };
    *i += 1;
    len
}

#[derive(Clone)]
enum FmtExpect {
    Ty(CType),
    // Keep the typedef spelling for diagnostics.
    Intmax(bool),
    IntmaxPtr(bool),
}

impl FmtExpect {
    fn label(&self) -> String {
        match self {
            FmtExpect::Ty(t) => format!("{t}"),
            FmtExpect::Intmax(u) => {
                if *u {
                    "uintmax_t".into()
                } else {
                    "intmax_t".into()
                }
            }
            FmtExpect::IntmaxPtr(u) => {
                if *u {
                    "uintmax_t *".into()
                } else {
                    "intmax_t *".into()
                }
            }
        }
    }
    fn ptr(self) -> FmtExpect {
        match self {
            FmtExpect::Ty(t) => FmtExpect::Ty(CType::Ptr(Box::new(t))),
            FmtExpect::Intmax(u) => FmtExpect::IntmaxPtr(u),
            FmtExpect::IntmaxPtr(u) => FmtExpect::IntmaxPtr(u),
        }
    }
}

fn fmt_signed(len: FmtLen) -> FmtExpect {
    match len {
        FmtLen::L => FmtExpect::Ty(CType::Int(IntTy::Long)),
        FmtLen::Ll | FmtLen::LongDouble => FmtExpect::Ty(CType::Int(IntTy::LongLong)),
        FmtLen::J => FmtExpect::Intmax(false),
        FmtLen::Z | FmtLen::T => FmtExpect::Ty(CType::Int(IntTy::Long)),
        _ => FmtExpect::Ty(CType::Int(IntTy::Int)),
    }
}

fn fmt_unsigned(len: FmtLen) -> FmtExpect {
    match len {
        FmtLen::L => FmtExpect::Ty(CType::Int(IntTy::ULong)),
        FmtLen::Ll | FmtLen::LongDouble => FmtExpect::Ty(CType::Int(IntTy::ULongLong)),
        FmtLen::J => FmtExpect::Intmax(true),
        FmtLen::Z | FmtLen::T => FmtExpect::Ty(CType::Int(IntTy::ULong)),
        _ => FmtExpect::Ty(CType::Int(IntTy::UInt)),
    }
}

// scanf and %n write the unpromoted type through a pointer.
fn fmt_integer_ptr(len: FmtLen, unsigned: bool) -> FmtExpect {
    match len {
        FmtLen::Hh | FmtLen::H => {
            let ty = if len == FmtLen::Hh {
                IntTy::SChar
            } else {
                IntTy::Short
            };
            FmtExpect::Ty(CType::Int(if unsigned { ty.to_unsigned() } else { ty })).ptr()
        }
        _ if unsigned => fmt_unsigned(len).ptr(),
        _ => fmt_signed(len).ptr(),
    }
}

fn fmt_char_ptr(len: FmtLen) -> FmtExpect {
    // `%ls`/`%S` wide strings are `wchar_t *` (`int *` on this target).
    let elem = if len == FmtLen::L {
        CType::Int(IntTy::Int)
    } else {
        CType::Int(IntTy::Char)
    };
    FmtExpect::Ty(CType::Ptr(Box::new(elem)))
}

fn printf_expected(len: FmtLen, conv: u8) -> Option<FmtExpect> {
    use FmtExpect::Ty;
    Some(match conv {
        b'd' | b'i' => fmt_signed(len),
        b'u' | b'o' | b'x' | b'X' | b'b' | b'B' => fmt_unsigned(len),
        b'f' | b'F' | b'e' | b'E' | b'g' | b'G' | b'a' | b'A' => Ty(if len == FmtLen::LongDouble {
            CType::LongDouble
        } else {
            CType::Double
        }),
        b'c' => Ty(CType::Int(if len == FmtLen::L {
            IntTy::UInt
        } else {
            IntTy::Int
        })),
        b'C' => Ty(CType::Int(IntTy::UInt)),
        b's' => fmt_char_ptr(len),
        b'S' => fmt_char_ptr(FmtLen::L),
        b'p' => Ty(CType::Ptr(Box::new(CType::Void))),
        b'n' => fmt_integer_ptr(len, false),
        _ => return None,
    })
}

fn scanf_expected(len: FmtLen, conv: u8, allocate: bool) -> Option<FmtExpect> {
    use FmtExpect::Ty;
    let chars = match conv {
        b'c' | b's' | b'[' => Some(fmt_char_ptr(len)),
        b'C' | b'S' => Some(fmt_char_ptr(FmtLen::L)),
        _ => None,
    };
    if let Some(chars) = chars {
        return Some(if allocate { chars.ptr() } else { chars });
    }
    if allocate {
        return None;
    }
    Some(match conv {
        b'd' | b'i' | b'n' => fmt_integer_ptr(len, false),
        b'u' | b'o' | b'x' | b'X' | b'b' => fmt_integer_ptr(len, true),
        b'f' | b'F' | b'e' | b'E' | b'g' | b'G' | b'a' | b'A' => {
            Ty(CType::Ptr(Box::new(match len {
                FmtLen::L => CType::Double,
                FmtLen::LongDouble => CType::LongDouble,
                _ => CType::Float,
            })))
        }
        b'p' => Ty(CType::Ptr(Box::new(CType::Ptr(Box::new(CType::Void))))),
        _ => return None,
    })
}

fn fmt_normalize_actual(t: &CType) -> CType {
    match t.unqual_top() {
        CType::Enum(r) => CType::Int(r.0.underlying().unwrap_or(IntTy::Int)),
        CType::Array(elem, _) => CType::Ptr(elem.clone()),
        other => other.clone(),
    }
}

fn format_ty_matches(expected: &CType, actual: &CType) -> bool {
    let actual = fmt_normalize_actual(actual);
    match (expected.unqual_top(), actual.unqual_top()) {
        // GCC's -Wall leaves signedness differences to -Wformat-signedness.
        (CType::Int(e), CType::Int(a)) => e.rank() == a.rank(),
        (CType::Ptr(e), CType::Ptr(a)) => e.unqual_top() == &CType::Void || format_ty_matches(e, a),
        (e, a) => e == a,
    }
}

fn fmt_expect_matches(exp: &FmtExpect, actual: &CType) -> bool {
    match exp {
        FmtExpect::Ty(e) => format_ty_matches(e, actual),
        FmtExpect::Intmax(_) => format_ty_matches(&CType::Int(IntTy::Long), actual),
        FmtExpect::IntmaxPtr(unsigned) => {
            let a = fmt_normalize_actual(actual);
            match a.unqual_top() {
                CType::Ptr(inner) => fmt_expect_matches(&FmtExpect::Intmax(*unsigned), inner),
                _ => false,
            }
        }
    }
}

// gcc's builtin format knowledge for the common libc entry points,
// applied when the declaration carries no `format` attribute of its own
// (headers that declare them with the attribute win).
fn builtin_format_attr(name: &str) -> Option<FormatAttr> {
    let pf = |fmt_param, first_vararg| FormatAttr {
        kind: FmtArchetype::Printf,
        fmt_param,
        first_vararg,
    };
    let sf =
        |fmt_param, first_vararg| FormatAttr { kind: FmtArchetype::Scanf, fmt_param, first_vararg };
    Some(match name {
        "printf" | "popen" => pf(1, 2),
        "fprintf" => pf(2, 3),
        "__printf_chk" => pf(2, 3),
        "__fprintf_chk" => pf(3, 4),
        "__vprintf_chk" => pf(2, 0),
        "__vfprintf_chk" => pf(3, 0),
        "sprintf" => pf(1, 2),
        "snprintf" => pf(2, 3),
        "dprintf" => pf(2, 3),
        "syslog" => pf(2, 3),
        "scanf" => sf(1, 2),
        "fscanf" => sf(2, 3),
        "sscanf" => sf(2, 3),
        _ => return None,
    })
}

fn is_returns_twice_symbol(name: &str) -> bool {
    matches!(
        name.trim_start_matches('_'),
        "setjmp" | "sigsetjmp" | "savectx" | "vfork" | "getcontext" | "qsetjmp"
    )
}

fn check_no_fallthrough(attrs: &[ast::Attr]) -> Result<()> {
    if let Some(attr) = attrs.iter().find(|a| a.is_fallthrough()) {
        return Err(attr.span.clone().into_error(anyhow!(
            "`fallthrough` attribute must directly precede a `case` or `default` label"
        )));
    }
    Ok(())
}

// The not-yet-consumed items of the braced list being initialized.
type InitItems = std::iter::Peekable<std::vec::IntoIter<InitItem>>;

// Stores produced while lowering one braced initializer, plus the active
// member of each union currently initialized via a member so later designators
// into the same member preserve sibling fields (6.7.9p17–p19).
#[derive(Default)]
struct InitBuf {
    stores: Vec<(u64, InitValue)>,
    // `(byte_offset, byte_size, union_record_ptr, active_member_index)`.
    unions: Vec<(u64, u64, usize, usize)>,
}

impl InitBuf {
    fn clear_subobject(&mut self, ty: &CType, offset: u64) {
        // An unknown-bound (flexible) array has no fixed size: clearing
        // runs to the end of the object, which the tail member is.
        let size = ty.layout().map_or(u64::MAX - offset, |l| l.size);
        clear_range(&mut self.stores, offset, size);
        self.unions.retain(|&(u_off, u_size, u_id, _)| {
            !(u_off >= offset && u_off + u_size <= offset + size && type_contains_record(ty, u_id))
        });
    }

    fn select_union_member(
        &mut self,
        ty: &CType,
        record: &RecordRef,
        offset: u64,
        size: u64,
        index: usize,
    ) {
        let id = std::rc::Rc::as_ptr(&record.0) as usize;
        if self
            .unions
            .iter()
            .any(|&(u_off, _, u_id, active)| u_off == offset && u_id == id && active == index)
        {
            return;
        }
        self.clear_subobject(ty, offset);
        self.unions.push((offset, size, id, index));
    }
}

fn type_contains_record(ty: &CType, target_id: usize) -> bool {
    match ty.unatomic() {
        CType::Record(r) => {
            if std::rc::Rc::as_ptr(&r.0) as usize == target_id {
                return true;
            }
            r.0.def().is_some_and(|def| {
                def.members
                    .iter()
                    .any(|m| type_contains_record(&m.ty, target_id))
            })
        }
        CType::Array(elem, _) => type_contains_record(elem, target_id),
        _ => false,
    }
}

// Drop the stores an initializer of the `size` bytes at `offset` replaces
// (6.7.10p20): those it overlaps.
fn clear_range(out: &mut Vec<(u64, InitValue)>, offset: u64, size: u64) {
    let start = u128::from(offset) * 8;
    let end = (u128::from(offset) + u128::from(size)) * 8;
    out.retain(|(at, value)| {
        let (from, to) = value.bit_range(*at);
        to <= start || from >= end
    });
}

fn layout_of(elem: &CType) -> Layout {
    elem.layout()
        .expect("array_of validates complete element layout")
}

/// The alignment `ty` demands as a member of an aggregate: a vector's
/// full byte size (even past the standalone cap of 16), propagated
/// through arrays and nested records; anything else its own alignment.
fn agg_member_align(ty: &CType) -> u64 {
    match ty.unqual_top() {
        CType::Vector(_, bytes) => *bytes,
        CType::Array(elem, _) => agg_member_align(elem),
        CType::Record(r) => r.0.def().map_or(1, |def| def.member_align),
        _ => ty.layout().map_or(1, |layout| layout.align),
    }
}

/// Can element `index` exist in an array whose bound the initializer is
/// still completing (6.7.10p25)? The array must stay within the object limit.
fn fits_unknown_bound(index: u64, elem_size: u64) -> bool {
    index
        .checked_add(1)
        .and_then(|len| len.checked_mul(elem_size))
        .is_some_and(|size| size <= MAX_OBJECT_SIZE)
}

/// A designator that does not fit the current object (6.7.10p6–p7): an index
/// into a non-array, or a member of a non-structure (no structures yet).
fn designator_mismatch(d: Designator) -> Error {
    match d {
        Designator::Index(expr) | Designator::Range(expr, _) => expr
            .span
            .into_error(anyhow!("array index in non-array initializer")),
        Designator::Member { span, .. } => {
            span.into_error(anyhow!("field name not in record or union initializer"))
        }
    }
}

/// Does an initializer item refer to the ordinary identifier `name`
/// (including through a type in a cast or `sizeof`)? Used to keep an
/// unknown-size array out of its own initializer.
fn init_item_mentions(item: &InitItem, name: &str) -> bool {
    item.designators.iter().any(|d| match d {
        Designator::Index(e) | Designator::Range(e, _) => expr_mentions(e, name),
        Designator::Member { .. } => false,
    }) || match &item.init {
        Initializer::Expr(e) => expr_mentions(e, name),
        Initializer::List { items, .. } => items.iter().any(|i| init_item_mentions(i, name)),
    }
}

fn initializer_mentions(init: &Initializer, name: &str) -> bool {
    match init {
        Initializer::Expr(e) => expr_mentions(e, name),
        Initializer::List { items, .. } => items.iter().any(|i| init_item_mentions(i, name)),
    }
}

fn stmt_mentions(stmt: &Stmt, name: &str) -> bool {
    match &stmt.kind {
        StmtKind::Compound(stmts) => stmts.iter().any(|s| stmt_mentions(s, name)),
        StmtKind::Return(Some(e)) | StmtKind::Expr(e) => expr_mentions(e, name),
        StmtKind::If { cond, then, els } => {
            expr_mentions(cond, name)
                || stmt_mentions(then, name)
                || els.as_ref().is_some_and(|s| stmt_mentions(s, name))
        }
        StmtKind::While { cond, body } => expr_mentions(cond, name) || stmt_mentions(body, name),
        StmtKind::DoWhile { body, cond } => stmt_mentions(body, name) || expr_mentions(cond, name),
        StmtKind::For { init, cond, step, body } => {
            init.as_ref().is_some_and(|s| stmt_mentions(s, name))
                || cond.as_ref().is_some_and(|e| expr_mentions(e, name))
                || step.as_ref().is_some_and(|e| expr_mentions(e, name))
                || stmt_mentions(body, name)
        }
        StmtKind::Switch { disc, body } => expr_mentions(disc, name) || stmt_mentions(body, name),
        StmtKind::Label { kind, body } => {
            let hit = match kind {
                crate::ast::LabelKind::Case(e) => expr_mentions(e, name),
                crate::ast::LabelKind::CaseRange(a, b) => {
                    expr_mentions(a, name) || expr_mentions(b, name)
                }
                crate::ast::LabelKind::Named { .. } | crate::ast::LabelKind::Default => false,
            };
            hit || body.as_ref().is_some_and(|s| stmt_mentions(s, name))
        }
        StmtKind::Decl(decls, _) => decls.iter().any(|d| {
            d.init
                .as_ref()
                .is_some_and(|i| initializer_mentions(i, name))
        }),
        StmtKind::LocalLabels(_) => false,
        StmtKind::StaticAssert { expr, .. } | StmtKind::ComputedGoto(expr) => {
            expr_mentions(expr, name)
        }
        StmtKind::EnumDecl(spec) => spec.enumerators.as_ref().is_some_and(|cell| {
            cell.borrow()
                .iter()
                .any(|e| e.value.as_ref().is_some_and(|v| expr_mentions(v, name)))
        }),
        StmtKind::Asm(asm) => asm
            .outputs
            .iter()
            .chain(&asm.inputs)
            .any(|op| expr_mentions(&op.expr, name)),
        StmtKind::Break
        | StmtKind::Continue
        | StmtKind::Goto { .. }
        | StmtKind::TagDecl(_)
        | StmtKind::AttrDecl
        | StmtKind::Return(None)
        | StmtKind::FenvAccess(_)
        | StmtKind::Empty => false,
    }
}

fn expr_mentions(expr: &Expr, name: &str) -> bool {
    match &expr.kind {
        ExprKind::Nullptr
        | ExprKind::LocationBuiltin(_)
        | ExprKind::LabelAddr { .. }
        | ExprKind::IntLit { .. }
        | ExprKind::FloatLit { .. }
        | ExprKind::StrLit { .. }
        | ExprKind::Imaginary { .. }
        | ExprKind::LongDoubleLit { .. }
        | ExprKind::Float128Lit { .. }
        | ExprKind::Float16Lit { .. } => false,
        ExprKind::Ident { name: n } => n == name,
        ExprKind::Unary { expr, .. }
        | ExprKind::Part { expr, .. }
        | ExprKind::IncDec { expr, .. }
        | ExprKind::AddrOf { expr }
        | ExprKind::Deref { expr }
        | ExprKind::SizeofExpr { expr }
        | ExprKind::AlignofExpr { expr }
        | ExprKind::Member { expr, .. } => expr_mentions(expr, name),
        ExprKind::Offsetof { ty, path } => {
            type_mentions(ty, name)
                || path.iter().any(|step| match step {
                    OffsetofStep::Index(e) => expr_mentions(e, name),
                    OffsetofStep::Member(_) => false,
                })
        }
        ExprKind::Binary { lhs, rhs, .. }
        | ExprKind::Assign { lhs, rhs }
        | ExprKind::CompoundAssign { lhs, rhs, .. }
        | ExprKind::Comma { lhs, rhs } => expr_mentions(lhs, name) || expr_mentions(rhs, name),
        ExprKind::Cond { cond, then, els } => {
            expr_mentions(cond, name)
                || then.as_ref().is_some_and(|e| expr_mentions(e, name))
                || expr_mentions(els, name)
        }
        ExprKind::Call { callee, args } => {
            expr_mentions(callee, name) || args.iter().any(|a| expr_mentions(a, name))
        }
        ExprKind::Cast { ty, expr } | ExprKind::VaArg { ap: expr, ty } => {
            type_mentions(ty, name) || expr_mentions(expr, name)
        }
        ExprKind::CompoundLit(ty, _, init) => {
            type_mentions(ty, name) || initializer_mentions(init, name)
        }
        ExprKind::TypesCompatible { lhs, rhs } => {
            type_mentions(lhs, name) || type_mentions(rhs, name)
        }
        ExprKind::ConvertVector { expr, ty } => {
            type_mentions(ty, name) || expr_mentions(expr, name)
        }
        ExprKind::SizeofType { ty } | ExprKind::Alignof { ty } | ExprKind::ClassifyType(ty) => {
            type_mentions(ty, name)
        }
        ExprKind::StmtExpr { stmts } => stmts.iter().any(|s| stmt_mentions(s, name)),
        ExprKind::Generic { ctrl, assocs, .. } => {
            let ctrl_hit = match ctrl {
                GenericCtrl::Expr(e) => expr_mentions(e, name),
                GenericCtrl::Type(ty) => type_mentions(ty, name),
            };
            ctrl_hit
                || assocs.iter().any(|a| {
                    a.ty.as_ref().is_some_and(|t| type_mentions(t, name))
                        || expr_mentions(&a.expr, name)
                })
        }
    }
}

fn type_mentions(ty: &ParsedType, name: &str) -> bool {
    let base_mentions = match &ty.base {
        ParsedBase::Typeof { spec, .. } => match &spec.operand {
            ast::TypeofOperand::Type(ty) => type_mentions(ty, name),
            ast::TypeofOperand::Expr(expr) => expr_mentions(expr, name),
        },
        _ => false,
    };
    base_mentions
        || ty.derived.iter().any(|d| match d {
            Derived::Ptr(..) => false,
            Derived::Array(dim) => dim.size.as_ref().is_some_and(|e| expr_mentions(e, name)),
            Derived::Func { params, .. } => params.iter().any(|p| type_mentions(&p.ty, name)),
        })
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
    let Derived::Func { params, varargs, empty_parens, kr_names, attrs: func_attrs, .. } =
        item.ty.derived.remove(0)
    else {
        unreachable!("just matched");
    };
    let spec_attrs = std::mem::take(&mut item.ty.attrs);
    let mut func_attrs = func_attrs;
    func_attrs.extend(item.attrs);
    Ok(ExtItem::Func(
        FuncHeader {
            ret: item.ty,
            name: item.name,
            params,
            varargs,
            empty_parens,
            kr_names,
            kr_decls: Vec::new(),
            storage: item.storage,
            attrs: spec_attrs,
            func_attrs,
            func_specs: item.func_specs,
            asm_label: item.asm_label,
            pragma_visibility: item.pragma_visibility,
        },
        item.span,
    ))
}

// Pair an old-style definition's identifier list with its declaration list
// (6.9.1p2), in identifier-list order: every listed name needs exactly one
// declaration, and every declaration needs a listed name. An undeclared
// name would default to `int`, which every mode here rejects (implicit int
// died with C99; gcc and clang both error).
fn merge_kr_params(
    names: Vec<(String, Span)>,
    mut decls: Vec<ast::Param>,
) -> Result<Vec<ast::Param>> {
    let mut merged = Vec::with_capacity(names.len());
    for (index, (name, name_span)) in names.iter().enumerate() {
        if names[..index].iter().any(|(seen, _)| seen == name) {
            return Err(name_span
                .clone()
                .into_error(anyhow!("redeclaration of parameter `{name}`")));
        }
        match decls
            .iter()
            .position(|p| p.name.as_deref() == Some(name.as_str()))
        {
            Some(pos) => merged.push(decls.remove(pos)),
            None => {
                return Err(name_span
                    .clone()
                    .into_error(anyhow!("type of `{name}` defaults to `int`")));
            }
        }
    }
    if let Some(extra) = decls.first() {
        let extra_name = extra.name.as_deref().unwrap_or("");
        return Err(extra.span.clone().into_error(anyhow!(
            "declaration for parameter `{extra_name}` but no such parameter"
        )));
    }
    Ok(merged)
}

// The hosted startup function (N3220 5.1.2.3.2): `int` return, and no
// parameters, or `int` plus `char **` (plus an optional third `char **`).
/// The first way a `main` definition's signature deviates from the
/// hosted form — a -Wmain warning in gcc, never an error by itself.
fn main_signature_problem(ty: &CheckedFuncTy, varargs: bool) -> Option<String> {
    let int = ValueTy::Scalar(ScalarCType::Int(IntTy::Int));
    if ty.ret() != Some(&int) {
        return Some("return type of `main` is not `int`".into());
    }
    let params = ty.params();
    let char_ptr_ptr = ValueTy::Scalar(ScalarCType::Ptr(Box::new(CType::Ptr(Box::new(
        CType::Int(IntTy::Char),
    )))));
    if let Some(first) = params.first()
        && *first != int
    {
        return Some("first argument of `main` should be `int`".into());
    }
    if varargs || !matches!(params.len(), 0 | 2 | 3) {
        return Some("`main` takes only zero, two, or three arguments".into());
    }
    if let Some(second) = params.get(1)
        && *second != char_ptr_ptr
    {
        return Some("second argument of `main` should be `char **`".into());
    }
    if let Some(third) = params.get(2)
        && *third != char_ptr_ptr
    {
        return Some("third argument of `main` should be `char **`".into());
    }
    None
}

// A function definition's (adjusted) parameter types and its return type
// shall be complete object types (6.9.1p3, p7): a record or enum that a mere
// declaration may leave incomplete must be complete by the definition.
fn check_complete_signature(ret: Option<&CType>, params: &[CType], span: &Span) -> Result<()> {
    if let Some(ret) = ret
        && ret.layout().is_none()
    {
        return Err(span
            .clone()
            .into_error(anyhow!("return type `{ret}` is an incomplete type")));
    }
    for (i, p) in params.iter().enumerate() {
        if p.layout().is_none() {
            return Err(span
                .clone()
                .into_error(anyhow!("parameter {} has incomplete type `{p}`", i + 1)));
        }
    }
    Ok(())
}

// A declared function's return type. A structure, union, or enum may still
// be incomplete here (6.7.6.3p12): the definition and every call need it
// complete, and check that.
fn resolve_return_type(ty: CType, span: &Span) -> Result<Option<CType>> {
    if *ty.unatomic() == CType::Void {
        return Ok(None);
    }
    if ty.is_agg_value() || matches!(ty.unatomic(), CType::Enum(_)) {
        return Ok(Some(ty.without_top_quals()));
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
    if matches!(ty.unqual_top(), CType::Array(..) | CType::Vla(..)) {
        return Err(span
            .clone()
            .into_error(anyhow!("cast specifies array type `{ty}`")));
    }
    // a cast names a scalar or `void` type (6.5.5p2)
    if ty.record().is_some() {
        return Err(span
            .clone()
            .into_error(anyhow!("conversion to non-scalar type `{ty}` requested")));
    }
    if matches!(ty.unatomic(), CType::Enum(e) if e.0.underlying().is_none()) {
        return Err(span
            .clone()
            .into_error(anyhow!("conversion to incomplete type `{ty}`")));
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
/// pointer to their first element (`ArrayDecay`), a function designator
/// becomes a pointer to the function, and `*v` of a `void *` evaluates
/// only the pointer (`Discard`). Lvalue conversion drops the
/// lvalue type's top-level qualifiers (6.3.2.1p2), while a pointee's
/// qualifiers (`const int *`) survive in the resulting pointer type.
fn rvalue_conversion(target: CheckedPlace) -> Result<CheckedOptVal> {
    let CheckedPlace { mut place, ty, span, prelude, register, .. } = target;
    place.set_volatile(ty.volatile());
    place.set_atomic(ty.atomic());
    match ty {
        // a `void` designator (`*` on a `void *`) discards its pointer;
        // a void object (`extern void v;`) has no value to load, so a
        // discarded read of one discards nothing (using it as a value is
        // diagnosed by the caller, never by loading it)
        PlaceTy::Void => Ok(CheckedOptVal::Void(CheckedVoid {
            expr: wrap_void(
                prelude,
                VoidExpr::discard(
                    match place.kind() {
                        PlaceKind::Deref(ptr) => (**ptr).clone(),
                        _ => ValExpr::int_lit(0, IntTy::Int, span.clone()),
                    },
                    span.clone(),
                ),
                &span,
            ),
            const_void: ConstVoid::NotIce,
        })),
        PlaceTy::Array { .. } if register => {
            Err(span.into_error(anyhow!("cannot decay a `register` array to a pointer")))
        }
        PlaceTy::Array(array) => {
            let elem = array.pointee().expect("array element").clone();
            let val = wrap_val(prelude, ValExpr::array_decay(place, span.clone()), &span);
            Ok(CheckedOptVal::Val(CheckedVal::ptr(val, elem, false)))
        }
        // function-to-pointer conversion (6.3.2.1p4): the place is already
        // the dereferenced pointer, so the value is that pointer
        PlaceTy::Func(sig) => {
            let val = wrap_val(
                prelude,
                ValExpr::with_span(place.into_deref_ptr(), span.clone()),
                &span,
            );
            Ok(CheckedOptVal::Val(CheckedVal::ptr(
                val,
                CType::Func(Box::new(sig)),
                false,
            )))
        }
        PlaceTy::Scalar(scalar) => {
            if matches!(scalar.unatomic(), CType::Enum(e) if e.0.underlying().is_none()) {
                return Err(span.into_error(anyhow!("invalid use of incomplete type `{scalar}`")));
            }
            let bits = place.bits();
            let val = wrap_val(
                prelude,
                ValExpr::load(place, scalar_ty_of(&scalar), span.clone()),
                &span,
            );
            if let Some(bits) = bits {
                return Ok(CheckedOptVal::Val(bit_field_value(val, &scalar, bits)));
            }
            Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
                val,
                scalar.unatomic().clone(),
                ConstVal::NotIce,
            )))
        }
        // a structure's value is its object's contents; reading it needs a
        // complete type (6.3.2.1p2); a complex one is read the same way, its
        // value laid out as the plain complex type (an `_Atomic` one's
        // object may be more aligned)
        PlaceTy::Record(ty) | PlaceTy::Complex(ty) | PlaceTy::Vector(ty) => {
            let layout = match ty.is_complex() {
                true => ty.unatomic().layout(),
                false => ty.layout(),
            };
            let Some(layout) = layout else {
                return Err(span.into_error(anyhow!("invalid use of incomplete type `{ty}`")));
            };
            Ok(CheckedOptVal::Agg(CheckedAgg {
                expr: wrap_agg(prelude, AggExpr::place(place, layout, span.clone()), &span),
                ty: ty.unatomic().clone(),
            }))
        }
    }
}

// Run a place's initialization statements before the expression that
// consumes the place (a compound literal's synthetic object, 6.5.2.5p6):
// each evaluation of the consuming expression re-initializes it.
fn wrap_val(prelude: Vec<checked::Stmt>, val: ValExpr, span: &Span) -> ValExpr {
    if prelude.is_empty() {
        val
    } else {
        ValExpr::stmt_expr(prelude, val, span.clone())
    }
}

fn wrap_agg(prelude: Vec<checked::Stmt>, agg: AggExpr, span: &Span) -> AggExpr {
    if prelude.is_empty() {
        agg
    } else {
        AggExpr::stmt_expr(prelude, Box::new(agg), span.clone())
    }
}

fn wrap_void(prelude: Vec<checked::Stmt>, expr: VoidExpr, span: &Span) -> VoidExpr {
    if prelude.is_empty() {
        expr
    } else {
        let mut stmts = prelude;
        stmts.push(checked::Stmt::expr(expr, span.clone()));
        VoidExpr::stmt_expr(stmts, span.clone())
    }
}

// The type of a checked expression of any category, for diagnostics.
fn opt_ctype(v: &CheckedOptVal) -> CType {
    match v {
        CheckedOptVal::Val(v) => v.to_ctype(),
        CheckedOptVal::Void(_) => CType::Void,
        CheckedOptVal::Agg(a) => a.ty.clone(),
    }
}

/// Convert a checked scalar value to `to`, inserting an explicit `Convert` node
/// whenever its `ScalarTy` changes.
fn convert_val(src: CheckedVal, to: CType) -> CheckedVal {
    let from_sty = src.scalar_ty();
    let to_sty = scalar_ty_of(&to);
    let const_val = src.const_val.convert(from_sty, to_sty);
    let val = if from_sty == to_sty {
        src.val
    } else {
        let span = ValExpr::span(&src.val).clone();
        ValExpr::convert(src.val, to_sty, span)
    };
    CheckedVal::from_scalar(val, to, const_val)
}

/// The default argument promotions (N3220 6.5.2.2p7): the integer promotions,
/// and `float` to `double`. Pointers pass unchanged.
fn default_promote(src: CheckedVal) -> CheckedVal {
    match src.val_ty() {
        ValTy::Int(i) => convert_val(src, CType::Int(i.promote())),
        ValTy::Float(ScalarTy::Float) => convert_val(src, CType::Double),
        ValTy::Float(_) | ValTy::Ptr(_) => src,
    }
}

/// The user-visible context of an assignment conversion, for the
/// discarded-qualifier diagnostic gcc phrases by context. `Internal`
/// conversions (builtin parameters, synthesized calls) accept discarded
/// qualifiers silently.
#[derive(Clone, Copy)]
enum DiscardCtx {
    Init,
    Assign,
    Return,
    Argument(u32),
    Internal,
}

impl DiscardCtx {
    fn prefix(self) -> Option<String> {
        match self {
            DiscardCtx::Init => Some("initialization".into()),
            DiscardCtx::Assign => Some("assignment".into()),
            DiscardCtx::Return => Some("return".into()),
            DiscardCtx::Argument(n) => Some(format!("passing argument {n}")),
            DiscardCtx::Internal => None,
        }
    }
}

/// The qualifiers dropped by assigning `src` to a pointer `dst` when the
/// pointees differ only in their top-level qualifiers: `const char *` to
/// `char *` drops `const`, and `const void *` to `char *` likewise (the
/// `void` pointee matches any object type once qualifiers are ignored).
/// Deeper differences (`const int **` to `int **`, `_Atomic` mismatches,
/// signedness differences) do not qualify. gcc accepts these conversions
/// with `-Wdiscarded-qualifiers`.
fn discarded_pointer_quals(dst: &CType, src: &CheckedVal) -> Option<Quals> {
    let (CType::Ptr(dp), ValTy::Ptr(sp)) = (dst.unatomic().unqual_top(), src.val_ty()) else {
        return None;
    };
    if src.is_npc()
        || pointee_assignable(dp, sp, true, true)
        || !pointee_assignable(dp.unqual_top(), sp.unqual_top(), true, true)
    {
        return None;
    }
    let dropped = sp.quals().difference(dp.quals());
    if dropped.is_empty() {
        None
    } else {
        Some(dropped)
    }
}

/// Can a pointer to `src` be assigned to a pointer to `dst` (N3220 6.5.16.1p2)?
/// Qualifiers may be added at the pointed-to level — `int *` assigns to
/// `const int *` and to `const void *` — but deeper levels must match
/// exactly, so `int **` does not assign to `const int **`.
fn pointee_assignable(dst: &CType, src: &CType, add_quals: bool, allow_func_void: bool) -> bool {
    let (dq, sq) = (dst.quals(), src.quals());
    if add_quals {
        if !sq.is_subset_of(dq) {
            return false;
        }
    } else if dq != sq {
        return false;
    }
    match (dst.unqual_top(), src.unqual_top()) {
        // a `void` pointee matches any object type (and function types as a
        // GNU extension), but only at the level being assigned: `int **` does
        // not assign to `void **`.
        (CType::Void, other) | (other, CType::Void)
            if add_quals && (allow_func_void || !matches!(other, CType::Func(_))) =>
        {
            true
        }
        (CType::Void, CType::Void) => true,
        (CType::Atomic(a), CType::Atomic(b)) => pointee_assignable(a, b, false, allow_func_void),
        (CType::Ptr(a), CType::Ptr(b)) => pointee_assignable(a, b, false, allow_func_void),
        (CType::Array(a, n), CType::Array(b, m)) => {
            (n.is_none() || m.is_none() || n == m)
                && pointee_assignable(a, b, add_quals, allow_func_void)
        }
        // a variable length array matches any array length (6.7.6.2p6)
        (CType::Vla(a, _), CType::Array(b, _) | CType::Vla(b, _))
        | (CType::Array(a, _), CType::Vla(b, _)) => {
            pointee_assignable(a, b, add_quals, allow_func_void)
        }
        (CType::Int(a), CType::Int(b)) => a == b,
        (CType::Enum(a), CType::Enum(b)) => a == b,
        (CType::Enum(e), CType::Int(i)) | (CType::Int(i), CType::Enum(e)) => {
            e.0.underlying() == Some(*i)
        }
        (CType::Float, CType::Float)
        | (CType::Double, CType::Double)
        | (CType::LongDouble, CType::LongDouble)
        | (CType::Float32, CType::Float32)
        | (CType::Float64, CType::Float64)
        | (CType::Float32x, CType::Float32x)
        | (CType::Float64x, CType::Float64x)
        | (CType::Float128, CType::Float128)
        | (CType::Float16, CType::Float16)
        | (CType::VaListTag, CType::VaListTag) => true,
        (CType::Complex(a), CType::Complex(b)) => a == b,
        (CType::Vector(a, n), CType::Vector(b, m)) => {
            n == m && pointee_assignable(a, b, add_quals, allow_func_void)
        }
        (a @ CType::Record(_), b @ CType::Record(_)) => a.compatible(b),
        // function types carry no qualifiers of their own; their returns and
        // (adjusted) parameters must be compatible (6.7.7.4p14)
        (CType::Func(_), CType::Func(_)) => dst.compatible(src),
        _ => false,
    }
}

/// Do these integer types differ only in signedness, counting plain `char`
/// against both `signed char` and `unsigned char`? `_Bool` and the
/// enumerations have no counterpart here.
fn int_sign_pair(a: IntTy, b: IntTy) -> bool {
    a != b && a.to_unsigned() == b.to_unsigned()
}

/// Can a pointer to `src` be assigned to a pointer to `dst` solely because
/// the pointees are integer types differing only in signedness (with
/// qualifiers added, never dropped, and both sides equally `_Atomic` or
/// neither)? gcc accepts this with `-Wpointer-sign` under `-pedantic`;
/// deeper pointees (`int **` to `unsigned int **`) stay rejected.
fn pointee_sign_mismatch(dst: &CType, src: &CType) -> bool {
    if !src.quals().is_subset_of(dst.quals()) {
        return false;
    }
    let pair = |a: &CType, b: &CType| match (a.unqual_top(), b.unqual_top()) {
        (CType::Int(x), CType::Int(y)) => int_sign_pair(*x, *y),
        _ => false,
    };
    match (dst.unqual_top(), src.unqual_top()) {
        (CType::Int(_), CType::Int(_)) => pair(dst, src),
        (CType::Atomic(a), CType::Atomic(b)) if a.quals() == b.quals() => pair(a, b),
        _ => false,
    }
}

/// Are two compared pointers of distinct types in gcc's sense: not
/// compatible once the pointee's top-level qualifiers are dropped (so
/// `int *` against `const int *` is not distinct, but `int **` against
/// `const int **` is), with null pointer constants never distinct and a
/// `void *` equality against an object pointer never distinct.
fn distinct_pointer_compare(
    lp: &CType,
    rp: &CType,
    l: &CheckedVal,
    r: &CheckedVal,
    equality: bool,
) -> bool {
    if l.is_npc() || r.is_npc() {
        return false;
    }
    if lp.unqual_top().compatible(rp.unqual_top()) {
        return false;
    }
    !(equality && (l.is_void_ptr() || r.is_void_ptr()))
}

/// The simple-assignment constraint and conversion (N3220 6.5.16.1p1), shared
/// by `=`, initializers, `return`, and call arguments. Erroring (not warning)
/// on pointer mismatches matches GCC 14+, where these were hardened —
/// except a signedness-only mismatch of the pointees, which gcc accepts
/// (the caller warns through the pedantic channel on that path).
fn convert_assign(dst: &CType, src: CheckedVal) -> Result<CheckedVal> {
    let dst = dst.unatomic();
    let ok = match (dst, src.val_ty()) {
        (CType::Ptr(dp), ValTy::Ptr(sp)) => {
            pointee_assignable(dp, sp, true, true) || pointee_sign_mismatch(dp, sp)
        }
        // a null pointer constant converts to any pointer type (6.3.2.3p3)
        (CType::Ptr(_), ValTy::Int(_)) => src.is_npc(),
        // ... and to `nullptr_t`, which in turn converts to any pointer type
        (CType::Nullptr, ValTy::Ptr(_)) => src.is_nullptr() || src.is_npc(),
        (CType::Nullptr, ValTy::Int(_)) => src.is_npc(),
        // a pointer assigns to `bool` (the `!= 0` test) but no other integer
        (CType::Int(IntTy::Bool), ValTy::Ptr(_)) => true,
        (CType::Int(_), ValTy::Ptr(_)) => false,
        (CType::Int(_), ValTy::Int(_)) => true,
        (CType::Enum(e), ValTy::Ptr(_)) => e.0.underlying() == Some(IntTy::Bool),
        (CType::Enum(_), ValTy::Int(_)) => true,
        (CType::Enum(_), ValTy::Float(_)) => true,
        // arithmetic types convert to one another (6.5.16.1p1)
        (
            CType::Int(_)
            | CType::Float
            | CType::Double
            | CType::LongDouble
            | CType::Float32
            | CType::Float64
            | CType::Float32x
            | CType::Float64x
            | CType::Float128
            | CType::Float16,
            ValTy::Float(_),
        )
        | (
            CType::Float
            | CType::Double
            | CType::LongDouble
            | CType::Float32
            | CType::Float64
            | CType::Float32x
            | CType::Float64x
            | CType::Float128
            | CType::Float16,
            ValTy::Int(_),
        ) => true,
        _ => false,
    };
    if !ok {
        return Err(src
            .span()
            .clone()
            .into_error(incompatible_assign(&src.to_ctype(), dst)));
    }
    Ok(convert_val(src, dst.clone()))
}

// The diagnostic for assigning `src` to `dst` without a compatible type.
// C23 also makes two complete records with one tag and the same members
// compatible across scopes (6.2.7p1); that rule is TBD.
fn incompatible_assign(src: &CType, dst: &CType) -> anyhow::Error {
    fn same_tag(a: &CType, b: &CType) -> bool {
        match (a.unqual_top(), b.unqual_top()) {
            (CType::Ptr(x), CType::Ptr(y)) | (CType::Array(x, _), CType::Array(y, _)) => {
                same_tag(x, y)
            }
            (CType::Record(x), CType::Record(y)) => {
                x != y
                    && x.0.c23
                    && y.0.c23
                    && x.0.kind == y.0.kind
                    && x.0.tag.is_some()
                    && x.0.tag == y.0.tag
            }
            _ => false,
        }
    }
    if same_tag(src, dst) {
        anyhow!(
            "C23 compatibility of same-tag records from different scopes (`{src}` and `{dst}`) is not yet supported (TBD)"
        )
    } else {
        anyhow!("incompatible types assigning `{src}` to `{dst}`")
    }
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

/// A binary operator with a floating operand: `+ - * /` and the comparisons,
/// both operands converted to the floating common type (6.3.1.8p1); the
/// integer-only operators and pointer operands are constraint violations
/// (6.5.6–6.5.12). Comparisons are NaN-aware: `!=` holds for unordered
/// operands, every other predicate fails.
fn check_float_binary(
    op: BinOp,
    l: CheckedVal,
    r: CheckedVal,
    span: Span,
) -> Result<CheckedOptVal> {
    let arithmetic = |v: &CheckedVal| matches!(v.val_ty(), ValTy::Int(_) | ValTy::Float(_));
    let fop = match op {
        BinOp::Add => Some(FBinOp::Add),
        BinOp::Sub => Some(FBinOp::Sub),
        BinOp::Mul => Some(FBinOp::Mul),
        BinOp::Div => Some(FBinOp::Div),
        _ => None,
    };
    if !arithmetic(&l) || !arithmetic(&r) || (fop.is_none() && !is_comparison(op)) {
        return Err(span.into_error(anyhow!(
            "invalid operands to binary `{op}` (`{}` and `{}`)",
            l.to_ctype(),
            r.to_ctype()
        )));
    }
    let ty = float_ctype(float_common(l.scalar_ty(), r.scalar_ty()));
    let l = convert_val(l, ty.clone());
    let r = convert_val(r, ty.clone());
    let Some(fop) = fop else {
        let pred = match op {
            BinOp::Eq => FPred::OEq,
            BinOp::Ne => FPred::UNe,
            BinOp::Lt => FPred::OLt,
            BinOp::Le => FPred::OLe,
            BinOp::Gt => FPred::OGt,
            _ => FPred::OGe,
        };
        let val = ValExpr::float_cmp(pred, l.val, r.val, span);
        return Ok(CheckedOptVal::Val(CheckedVal::int(val, ConstVal::NotIce)));
    };
    let val = ValExpr::float_bin(fop, l.val, r.val, span);
    Ok(CheckedOptVal::Val(CheckedVal::from_scalar(
        val,
        ty,
        ConstVal::NotIce,
    )))
}

/// The floating common type of the usual arithmetic conversions
/// (6.3.1.8p1), at least one of `a`/`b` being floating: the wider floating
/// type wins, and an integer operand converts to the other's type.
fn float_common(a: ScalarTy, b: ScalarTy) -> ScalarTy {
    // Usual arithmetic conversions among the floating types, lowest
    // rank first: float < _Float32 < _Float32x < double < _Float64 <
    // _Float64x < long double (the winner is the higher-ranked type).
    fn rank(t: ScalarTy) -> u8 {
        match t {
            ScalarTy::Float16 => 1,
            ScalarTy::Float => 2,
            ScalarTy::Float32 => 3,
            ScalarTy::Float32x => 4,
            ScalarTy::Double => 5,
            ScalarTy::Float64 => 6,
            ScalarTy::Float64x => 7,
            ScalarTy::LongDouble => 8,
            ScalarTy::Float128 => 9,
            _ => 0,
        }
    }
    if rank(a) >= rank(b) { a } else { b }
}

// ----- complex types (6.2.5p11, 6.3.1.6–6.3.1.8) ----------------------------

// An operand of an arithmetic operator: a real scalar value, or a complex
// value held in storage.
enum Operand {
    Real(CheckedVal),
    Complex(CheckedAgg),
}

fn operand_test(operand: Operand) -> CheckedVal {
    match operand {
        Operand::Real(v) => v,
        Operand::Complex(c) => {
            let real = complex_real_sty(&c.ty);
            let const_val = if real.int().is_some()
                && let Some((re, im)) = ice_complex(&c.expr)
            {
                ConstVal::Known(i128::from(re != 0 || im != 0))
            } else {
                ConstVal::NotIce
            };
            let span = c.expr.span.clone();
            let test = ValExpr::complex_test(c.expr, real, span);
            CheckedVal::int(test, const_val)
        }
    }
}

impl Operand {
    fn ctype(&self) -> CType {
        match self {
            Self::Real(v) => v.to_ctype(),
            Self::Complex(c) => c.ty.clone(),
        }
    }

    fn is_arithmetic(&self) -> bool {
        match self {
            Self::Real(v) => v.is_arithmetic(),
            Self::Complex(_) => true,
        }
    }

    // the type the usual arithmetic conversions see: a complex operand's
    // corresponding real type (6.3.1.8p1)
    fn real_sty(&self) -> ScalarTy {
        match self {
            Self::Real(v) => v.scalar_ty(),
            Self::Complex(c) => complex_real_sty(&c.ty),
        }
    }
}

fn complex_real_sty(ty: &CType) -> ScalarTy {
    scalar_ty_of(ty.complex_real().expect("a complex type"))
}

fn real_ctype(ty: ScalarTy) -> CType {
    match ty {
        ScalarTy::Float => CType::Float,
        ScalarTy::Double => CType::Double,
        ScalarTy::LongDouble => CType::LongDouble,
        ScalarTy::Float16 => CType::Float16,
        ScalarTy::Float32 => CType::Float32,
        ScalarTy::Float64 => CType::Float64,
        ScalarTy::Float32x => CType::Float32x,
        ScalarTy::Float64x => CType::Float64x,
        ScalarTy::Float128 => CType::Float128,
        ScalarTy::Int(i) => CType::Int(i),
        other => unreachable!("real_ctype takes an arithmetic type, not `{other:?}`"),
    }
}

fn complex_of(real: ScalarTy) -> CType {
    CType::Complex(Box::new(real_ctype(real)))
}

// Common real type for a complex operation: if either side is floating, the
// usual floating common type; otherwise both are integers, where a real
// operand undergoes integer promotions while a complex one keeps its part type.
fn complex_common(l_complex: bool, l: ScalarTy, r_complex: bool, r: ScalarTy) -> ScalarTy {
    if l.is_float() || r.is_float() {
        return float_common(l, r);
    }
    let (ScalarTy::Int(li), ScalarTy::Int(ri)) = (l, r) else {
        unreachable!("complex_common takes arithmetic types");
    };
    let a = if l_complex { li } else { li.promote() };
    let b = if r_complex { ri } else { ri.promote() };
    let common = if a.is_signed() == b.is_signed() {
        if a.rank() > b.rank() { a } else { b }
    } else {
        let (s, u) = if a.is_signed() { (a, b) } else { (b, a) };
        if u.rank() >= s.rank() {
            u
        } else if s.holds(u) {
            s
        } else {
            s.to_unsigned()
        }
    };
    ScalarTy::Int(common)
}

// A zero vector element of `elem`'s type, as a checked scalar.
fn zero_elem(elem: &CType, span: &Span) -> CheckedVal {
    let sty = scalar_ty_of(elem);
    let val = match sty {
        ScalarTy::Int(i) => ValExpr::int_lit(0, i, span.clone()),
        ScalarTy::Float16 => ValExpr::float16_lit(0, span.clone()),
        ScalarTy::Float128 => ValExpr::float128_lit(0, span.clone()),
        ScalarTy::Float64x => ValExpr::f64x_lit(F80::from_f64(0.0), span.clone()),
        ScalarTy::LongDouble => ValExpr::long_double_lit(F80::from_f64(0.0), span.clone()),
        ScalarTy::Ptr => unreachable!("vector elements are never pointers"),
        other => ValExpr::float_lit(0.0, other, span.clone()),
    };
    CheckedVal::from_scalar(val, elem.clone(), ConstVal::Known(0))
}

// a positive zero of the arithmetic type `real`
fn zero_of(real: ScalarTy, span: &Span) -> ValExpr {
    match real {
        ScalarTy::Int(i) => ValExpr::int_lit(0, i, span.clone()),
        ScalarTy::LongDouble => ValExpr::long_double_lit(F80::from_f64(0.0), span.clone()),
        _ => ValExpr::float_lit(0.0, real, span.clone()),
    }
}

/// An arithmetic value converted to the complex type of real type `real`:
/// a real one becomes its real part, with a zero imaginary part
/// (6.3.1.7p1); a complex one converts part by part (6.3.1.6).
fn to_complex(src: Operand, real: ScalarTy) -> AggExpr {
    match src {
        Operand::Real(v) => {
            let span = v.span().clone();
            let re = convert_val(v, real_ctype(real)).val;
            let im = zero_of(real, &span);
            AggExpr::complex(ComplexKind::Make { re, im }, real, span)
        }
        Operand::Complex(c) => {
            let from = complex_real_sty(&c.ty);
            if from == real {
                return c.expr;
            }
            let span = c.expr.span.clone();
            AggExpr::complex(ComplexKind::Convert { expr: c.expr, from }, real, span)
        }
    }
}

/// An operand of a complex operation at real type `real`: a real operand
/// converts to `real` only, not to complex (6.3.1.8p1).
fn complex_operand(src: Operand, real: ScalarTy) -> ComplexOperand {
    match src {
        Operand::Real(v) => ComplexOperand::Real(convert_val(v, real_ctype(real)).val),
        complex => ComplexOperand::Complex(to_complex(complex, real)),
    }
}

/// A complex value converted to the real or integer type `dst`: its real
/// part converts (6.3.1.7p2), except that `bool` tests the whole value
/// against zero (6.3.1.2).
fn complex_to_real(c: CheckedAgg, dst: &CType) -> CheckedVal {
    let real = complex_real_sty(&c.ty);
    let span = c.expr.span.clone();
    let dst = dst.unatomic().clone();
    let known = if real.int().is_some() {
        ice_complex(&c.expr)
    } else {
        None
    };
    if dst.int() == Some(IntTy::Bool) {
        let const_val = known.map_or(ConstVal::NotIce, |(re, im)| {
            ConstVal::Known(i128::from(re != 0 || im != 0))
        });
        let test = ValExpr::complex_test(c.expr, real, span);
        return convert_val(CheckedVal::int(test, const_val), dst);
    }
    let const_val = known.map_or(ConstVal::NotIce, |(re, _)| ConstVal::Known(re));
    let part = ValExpr::load(Place::member(Place::agg(c.expr), 0), real, span);
    let part = CheckedVal::from_scalar(part, real_ctype(real), const_val);
    convert_val(part, dst)
}

// An operand about to convert as if by assignment to `dst`: a complex one
// converts to an arithmetic `dst` now.
fn operand_as(src: Operand, dst: &CType) -> Result<CheckedVal> {
    match src {
        Operand::Real(v) => Ok(v),
        Operand::Complex(c) if dst.is_arithmetic() && !dst.is_complex() => {
            Ok(complex_to_real(c, dst))
        }
        Operand::Complex(c) => {
            let span = c.expr.span.clone();
            Err(span.into_error(incompatible_assign(&c.ty, dst)))
        }
    }
}

#[derive(Clone, Copy)]
enum PartFn {
    Real,
    Imag,
    Conj,
}

// <complex.h>'s `creal`, `cimag` and `conj` (and their `f`/`l` forms):
// which part of which complex type `name` takes.
fn complex_part_fn(name: &str) -> Option<(PartFn, ScalarTy)> {
    let stems = [
        ("creal", PartFn::Real),
        ("cimag", PartFn::Imag),
        ("conj", PartFn::Conj),
    ];
    let (part, suffix) = stems
        .into_iter()
        .find_map(|(stem, part)| name.strip_prefix(stem).map(|s| (part, s)))?;
    let real = match suffix {
        "" => ScalarTy::Double,
        "f" => ScalarTy::Float,
        "l" => ScalarTy::LongDouble,
        _ => return None,
    };
    Some((part, real))
}

// Whether a call of the function `name` with signature `sig` is one of
// `creal`, `cimag` and `conj` with its library prototype, which gcc
// treats as a builtin.
fn complex_part_builtin(name: &str, sig: &FuncTy) -> Option<(PartFn, ScalarTy)> {
    let (part, real) = complex_part_fn(name)?;
    let ret = match part {
        PartFn::Conj => complex_of(real),
        PartFn::Real | PartFn::Imag => float_ctype(real),
    };
    let library = sig.prototyped
        && !sig.varargs
        && *sig.ret.unqual_top() == ret
        && matches!(&sig.params[..], [p] if *p.unqual_top() == complex_of(real));
    library.then_some((part, real))
}

fn float_ctype(ty: ScalarTy) -> CType {
    match ty {
        ScalarTy::Float => CType::Float,
        ScalarTy::Double => CType::Double,
        ScalarTy::LongDouble => CType::LongDouble,
        ScalarTy::Float16 => CType::Float16,
        ScalarTy::Float32 => CType::Float32,
        ScalarTy::Float64 => CType::Float64,
        ScalarTy::Float32x => CType::Float32x,
        ScalarTy::Float64x => CType::Float64x,
        ScalarTy::Float128 => CType::Float128,
        other => unreachable!("float_ctype takes a floating type, not `{other:?}`"),
    }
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
/// function types and incomplete types (`int[]`). GNU treats `void` as
/// having size and alignment 1 across all `-std` modes (pedwarn only in gcc).
fn require_layout(ty: &CType, op: &str, span: &Span) -> Result<Layout> {
    // GNU gives a function type size and alignment 1 for `sizeof`/
    // `alignof`, as it does `void` (a pedantic warning in strict modes,
    // issued by the caller); `alignas` on a function stays an error.
    if matches!(ty.unqual_top(), CType::Func(_)) && op != "alignas" {
        return Ok(Layout { size: 1, align: 1 });
    }
    if matches!(ty, CType::Func(_)) {
        return Err(span
            .clone()
            .into_error(anyhow!("invalid application of `{op}` to a function type")));
    }
    if *ty.unatomic() == CType::Void {
        return Ok(Layout { size: 1, align: 1 });
    }
    if ty.is_runtime_array() {
        return Err(span.clone().into_error(anyhow!(
            "`{op}` of a variable length array is not yet supported (TBD)"
        )));
    }
    let Some(layout) = ty.layout() else {
        return Err(span.clone().into_error(anyhow!(
            "invalid application of `{op}` to incomplete type `{ty}`"
        )));
    };
    Ok(layout)
}

/// Check that a pointer's pointee is a complete object type (N3220 6.5.6p2)
/// and return its element stride in bytes. GNU extends this to `void *` with
/// a 1-byte stride across all `-std` modes. Shared by `+`, `-`, `+=`, `-=`,
/// `++`, `--`.
fn resolve_ptr_step(pointee: &CType, span: &Span) -> Result<i64> {
    if *pointee.unatomic() == CType::Void {
        return Ok(1);
    }
    // GNU C steps a function pointer by 1 byte, like `void *` (a pedantic
    // warning in strict modes, issued by the caller)
    if matches!(pointee.unqual_top(), CType::Func(_)) {
        return Ok(1);
    }
    let Some(layout) = pointee.layout() else {
        return Err(span
            .clone()
            .into_error(anyhow!("arithmetic on pointer to incomplete type")));
    };
    Ok(layout.size as i64)
}

// A type name's hidden bound objects, initialized before `tail` is
// evaluated.
fn with_bounds(bounds: Vec<LocalDecl>, tail: ValExpr, span: &Span) -> ValExpr {
    if bounds.is_empty() {
        return tail;
    }
    let stmts = vec![checked::Stmt::decls(bounds, span.clone())];
    ValExpr::stmt_expr(stmts, tail, span.clone())
}

// The innermost element layout of an array whose size is only known at
// run time; the array's alignment is its.
fn runtime_elem_layout(ty: &CType) -> Layout {
    let mut elem = ty.unqual_top();
    while let CType::Array(inner, _) | CType::Vla(inner, _) = elem {
        elem = inner.unqual_top();
    }
    elem.layout().expect("element is complete")
}

fn size_t_const(value: u64, span: Span) -> CheckedOptVal {
    let value = i128::from(value);
    CheckedOptVal::Val(CheckedVal::int(
        ValExpr::int_lit(value, SIZE_T, span),
        ConstVal::Known(value),
    ))
}

fn overflow_const_fits(
    op: OverflowOp,
    a: i128,
    a_signed: bool,
    b: i128,
    b_signed: bool,
    bits: u32,
    signed: bool,
) -> bool {
    let (a_neg, a_mag) = if a_signed {
        (a < 0, a.unsigned_abs())
    } else {
        (false, a as u128)
    };
    let (mut b_neg, b_mag) = if b_signed {
        (b < 0, b.unsigned_abs())
    } else {
        (false, b as u128)
    };
    let (neg, hi, lo) = match op {
        OverflowOp::Add | OverflowOp::Sub => {
            if op == OverflowOp::Sub && b_mag != 0 {
                b_neg = !b_neg;
            }
            if a_neg == b_neg {
                let (lo, carry) = a_mag.overflowing_add(b_mag);
                (a_neg && (lo != 0 || carry), u128::from(carry), lo)
            } else if a_mag >= b_mag {
                (a_neg && a_mag != b_mag, 0, a_mag - b_mag)
            } else {
                (b_neg, 0, b_mag - a_mag)
            }
        }
        OverflowOp::Mul => {
            let neg = (a_neg != b_neg) && a_mag != 0 && b_mag != 0;
            let (a0, a1) = (a_mag & u128::from(u64::MAX), a_mag >> 64);
            let (b0, b1) = (b_mag & u128::from(u64::MAX), b_mag >> 64);
            let p00 = a0 * b0;
            let p01 = a0 * b1;
            let p10 = a1 * b0;
            let p11 = a1 * b1;
            let mid = (p00 >> 64) + (p01 & u128::from(u64::MAX)) + (p10 & u128::from(u64::MAX));
            let lo = (p00 & u128::from(u64::MAX)) | (mid << 64);
            let hi = p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64);
            (neg, hi, lo)
        }
    };
    if hi != 0 {
        return false;
    }
    if neg {
        signed && lo <= (1u128 << (bits - 1))
    } else {
        let max = if bits == 128 && !signed {
            u128::MAX
        } else {
            (1u128 << (bits - u32::from(signed))) - 1
        };
        lo <= max
    }
}

// An integer value as a `long`, the canonical form already its value.
fn to_long(val: ValExpr, span: &Span) -> ValExpr {
    let long = ScalarTy::Int(IntTy::Long);
    if val.ty() == long {
        val
    } else {
        ValExpr::convert(val, long, span.clone())
    }
}

// Arrays inherit qualification from their elements. A pointer object's
// qualifiers are independent of its pointee's.
fn is_volatile_object(ty: &CType) -> bool {
    ty.quals().contains(Quals::VOLATILE)
        || matches!(
            ty.unqual_top(),
            CType::Array(elem, _) | CType::Vla(elem, _) if is_volatile_object(elem)
        )
}

// Apply a specifier run's qualifiers to the type a typedef name denotes
// (6.7.4): they qualify that type itself — `const P` for
// `typedef int *P` is a constant pointer — except that an array type's
// qualifiers are its element's (6.7.4.1p10), so `const A` for
// `typedef int A[3]` is an array of `const int`.
fn qualify_typedef(quals: Quals, ty: CType) -> CType {
    if quals.is_empty() {
        return ty;
    }
    let align = ty.explicit_align();
    let ty = match ty.unqual_top().clone() {
        CType::Array(elem, len) => {
            CType::Array(Box::new(qualify_typedef(quals | ty.quals(), *elem)), len)
        }
        CType::Vla(elem, len) => {
            CType::Vla(Box::new(qualify_typedef(quals | ty.quals(), *elem)), len)
        }
        _ => CType::qualified(quals, ty),
    };
    match align {
        Some(a) => CType::aligned(a, ty),
        None => ty,
    }
}

// Whether an attribute list carries a GNU `packed` (as `-fshort-enums`
// makes every packed enumeration take the smallest fitting type).
fn packed_attr(attrs: &[ast::Attr]) -> bool {
    attrs
        .iter()
        .any(|a| Sema::has_gnu_attr(std::slice::from_ref(a), "packed"))
}

// What a record definition asks of its layout beyond its members: an
// alignment (`aligned`, on the specifier or its declaration), packing,
// and the `#pragma pack` cap on its members' alignment.
struct RecordLayoutReq {
    align: Option<(u64, Span)>,
    packed: bool,
    transparent: bool,
    may_alias: bool,
    pack: Option<u64>,
}

fn merge_opt_align(a: Option<(u64, Span)>, b: Option<(u64, Span)>) -> Option<(u64, Span)> {
    match (a, b) {
        (Some((x, xs)), Some((y, ys))) => Some(if y >= x { (y, ys) } else { (x, xs) }),
        (a, b) => a.or(b),
    }
}

fn resolve_local_align(
    qual_ty: &CType,
    nat_align: u64,
    explicit_align: Option<&(u64, Span)>,
    attr_align: Option<(u64, Span)>,
) -> Result<Option<u64>> {
    let align = if let Some(&(req_align, ref align_span)) = explicit_align {
        if req_align < nat_align {
            return Err(align_span.clone().into_error(anyhow!(
                "requested alignment {req_align} is less than natural alignment {nat_align} of `{qual_ty}`"
            )));
        }
        Some(req_align)
    } else {
        None
    };
    Ok(align
        .max(attr_align.map(|(a, _)| a))
        .or_else(|| qual_ty.explicit_align()))
}

// Equality for typedef redeclarations (C11 6.7p3): ignores `aligned`
// wrappers while keeping array bounds strict (`int[]` != `int[3]`).
fn same_typedef_type(a: &CType, b: &CType) -> bool {
    match (a, b) {
        (CType::Aligned(_, x), y) => same_typedef_type(x, y),
        (x, CType::Aligned(_, y)) => same_typedef_type(x, y),
        (CType::Atomic(x), CType::Atomic(y)) => same_typedef_type(x, y),
        (CType::Qual(q, x), CType::Qual(r, y)) => q == r && same_typedef_type(x, y),
        (CType::Ptr(x), CType::Ptr(y)) => same_typedef_type(x, y),
        (CType::Array(x, n), CType::Array(y, m)) => n == m && same_typedef_type(x, y),
        (CType::Func(x), CType::Func(y)) => {
            x.varargs == y.varargs
                && x.params.len() == y.params.len()
                && same_typedef_type(&x.ret, &y.ret)
                && x.params
                    .iter()
                    .zip(&y.params)
                    .all(|(p, q)| same_typedef_type(p, q))
        }
        _ => a == b,
    }
}

/// The constraint of 6.7.4.2p2: `restrict` qualifies only a pointer to an
/// object type (the `void *` case GCC also accepts), never the type in a
/// declaration specifier run (`restrict int`) and never a function pointer.
fn check_restrict(ty: &CType, span: &Span) -> Result<()> {
    if ty.quals().contains(Quals::RESTRICT) {
        let ok = matches!(ty.unatomic(), CType::Ptr(inner) if inner.is_object() || *inner.unqual_top() == CType::Void);
        if !ok {
            return Err(span.clone().into_error(anyhow!(
                "invalid use of `restrict` (only a pointer to an object type)"
            )));
        }
    }
    match ty.unatomic() {
        CType::Ptr(inner) | CType::Array(inner, _) | CType::Vla(inner, _) => {
            check_restrict(inner, span)
        }
        CType::Func(sig) => {
            check_restrict(&sig.ret, span)?;
            sig.params.iter().try_for_each(|p| check_restrict(p, span))
        }
        _ => Ok(()),
    }
}

fn auto_initializer(init: Option<Initializer>, specifier: &str, span: &Span) -> Result<Expr> {
    match init {
        Some(Initializer::Expr(expr)) => Ok(expr),
        Some(Initializer::List { span, .. }) => Err(span.into_error(anyhow!(
            "invalid initializer for `{specifier}` declaration: a braced list is not allowed"
        ))),
        None => Err(span
            .clone()
            .into_error(anyhow!("`{specifier}` declaration requires an initializer"))),
    }
}

fn inferred_auto_type(
    init: &CheckedOptVal,
    quals: Quals,
    gnu_atomic: Option<bool>,
    span: &Span,
) -> Result<CType> {
    let specifier = if gnu_atomic.is_some() {
        "__auto_type"
    } else {
        "auto"
    };
    if matches!(init, CheckedOptVal::Void(_)) {
        return Err(span.clone().into_error(anyhow!(
            "cannot infer `{specifier}` type from `void` expression"
        )));
    }
    let mut ty = opt_ctype(init);
    if let Some(atomic) = gnu_atomic {
        if matches!(init, CheckedOptVal::Val(v) if v.bit_field.is_some()) {
            return Err(span
                .clone()
                .into_error(anyhow!("`__auto_type` used with a bit-field initializer")));
        }
        ty = ty.unatomic().clone();
        if atomic {
            ty = CType::atomic(ty);
        }
    } else if let CheckedOptVal::Val(v) = init
        && let Some(narrow) = v.bit_field
    {
        ty = CType::Int(IntTy::BitPrecise { width: narrow.width as u16, signed: narrow.signed });
    }
    Ok(CType::qualified(quals, ty))
}

fn check_atomic_target(inner: &CType, span: &Span) -> Result<()> {
    match inner.unqual_top() {
        CType::Array(..) | CType::Vla(..) => Err(span
            .clone()
            .into_error(anyhow!("`_Atomic`-qualified array type"))),
        CType::Func(_) => Err(span
            .clone()
            .into_error(anyhow!("`_Atomic`-qualified function type"))),
        _ => Ok(()),
    }
}

/// Diagnose a static-storage object whose type is still incomplete when its
/// storage must be allocated: an unsized array lacks a bound, while any other
/// incomplete type (record, enum, or `_Atomic` thereof) has unknown storage size.
fn incomplete_static_error(ty: &CType, name: &str, span: &Span) -> Error {
    match ty.unatomic() {
        CType::Array(_, None) => span
            .clone()
            .into_error(anyhow!("array size missing in `{name}`")),
        _ => span.clone().into_error(anyhow!(
            "storage size of `{name}` isn't known (incomplete type `{ty}`)"
        )),
    }
}

/// Strip qualifiers, alignment overrides, and `_Atomic` from an object type,
/// reaching through array dimensions to the element type (C23 6.7.4.1p10).
fn unqual_array_elem(ty: &CType) -> CType {
    match ty.unatomic() {
        CType::Array(elem, len) => CType::Array(Box::new(unqual_array_elem(elem)), *len),
        other => other.clone(),
    }
}

fn typeof_unqual(ty: CType) -> CType {
    match ty {
        CType::Qual(_, inner) | CType::Atomic(inner) => typeof_unqual(*inner),
        CType::Aligned(align, inner) => CType::aligned(align, typeof_unqual(*inner)),
        CType::Array(elem, len) => CType::Array(Box::new(typeof_unqual(*elem)), len),
        CType::Vla(elem, len) => CType::Vla(Box::new(typeof_unqual(*elem)), len),
        other => other,
    }
}

/// The machine scalar type of a qualified sema scalar type.
fn scalar_ty_of(ty: &CType) -> ScalarTy {
    match ty.unatomic() {
        CType::Int(i) => ScalarTy::Int(*i),
        CType::Enum(e) => ScalarTy::Int(e.0.underlying().expect("scalar enum type is complete")),
        CType::Ptr(_) | CType::Nullptr => ScalarTy::Ptr,
        CType::Float => ScalarTy::Float,
        CType::Double => ScalarTy::Double,
        CType::LongDouble => ScalarTy::LongDouble,
        CType::Float16 => ScalarTy::Float16,
        CType::Float32 => ScalarTy::Float32,
        CType::Float64 => ScalarTy::Float64,
        CType::Float32x => ScalarTy::Float32x,
        CType::Float64x => ScalarTy::Float64x,
        CType::Float128 => ScalarTy::Float128,
        other => unreachable!("scalar_ty_of takes a scalar type, not `{other}`"),
    }
}

// Qualifiers are erased here, the one point where qualified sema types
// become checked types: they have no code generation effect in this
// spill-everything backend (volatile included), so nothing downstream of
// the checked program needs them.
fn erase_scalar(ty: &CType) -> ScalarCType {
    match ty.erase_quals().unatomic().clone() {
        CType::Int(i) => ScalarCType::Int(i),
        CType::Enum(e) => ScalarCType::Int(e.0.underlying().expect("scalar enum type is complete")),
        CType::Ptr(inner) => ScalarCType::Ptr(inner),
        CType::Nullptr => ScalarCType::Ptr(Box::new(CType::Void)),
        CType::Float => ScalarCType::Float,
        CType::Double => ScalarCType::Double,
        CType::LongDouble => ScalarCType::LongDouble,
        CType::Float16 => ScalarCType::Float16,
        CType::Float32 => ScalarCType::Float32,
        CType::Float64 => ScalarCType::Float64,
        CType::Float32x => ScalarCType::Float32x,
        CType::Float64x => ScalarCType::Float64x,
        CType::Float128 => ScalarCType::Float128,
        other => unreachable!("erase_scalar takes a scalar type, not `{other}`"),
    }
}

// The erased signature of a call through a pointer, as `erase_func_ty` is
// of a function entity's.
fn erase_sig(sig: &FuncTy) -> CheckedFuncTy {
    let erase = |ty: &CType| match ty.is_agg_value() {
        true => ValueTy::Record(ty.without_top_quals()),
        false => ValueTy::Scalar(match ty.unatomic() {
            CType::Enum(e) if e.0.underlying().is_none() => ScalarCType::Int(IntTy::Int),
            _ => erase_scalar(ty),
        }),
    };
    let ret = match sig.ret.unatomic() {
        CType::Void => None,
        _ => Some(erase(&sig.ret)),
    };
    // As `erase_func_ty` has it for entities: an unprototyped type's calls
    // pass default-promoted arguments like a variadic one's (any count),
    // a K&R designator's declared parameters in promoted form.
    if sig.prototyped {
        let params = sig.params.iter().map(erase).collect();
        CheckedFuncTy::new(ret, params, sig.varargs)
    } else {
        let params = sig
            .params
            .iter()
            .map(|p| erase(&promoted_param_ty(p)))
            .collect();
        CheckedFuncTy::new(ret, params, true)
    }
}

fn erase_func_ty(ty: &QFuncTy) -> CheckedFuncTy {
    // A prototype-less entity (a bare `()` or an old-style definition in its
    // history) is variadic as far as calls through it are concerned: every
    // argument travels as a promoted variadic argument, and an old-style
    // definition receives its parameters in their promoted types (the
    // prototype composited with it has the same promoted forms).
    let mut sig = ty.func_ty();
    if ty.kr {
        sig.params = sig.params.iter().map(promoted_param_ty).collect();
    }
    sig.varargs = ty.varargs || ty.kr || !ty.prototyped;
    erase_sig(&sig)
}

// The layout of a structure, union or complex value passed or returned by
// value; `None` for other types and for a record that is still incomplete.
fn record_value_layout(ty: &CType) -> Option<Layout> {
    ty.is_agg_value().then(|| ty.layout())?
}

/// Validate a `CType` as a scalar in the currently supported subset: integer
/// types (`bool`..`long long`, both signednesses), the real floating types,
/// and pointers to `void`, any supported object, or a supported function.
fn into_supported_scalar(ty: CType) -> std::result::Result<CType, CType> {
    match ty.unatomic() {
        CType::Int(_)
        | CType::Float
        | CType::Double
        | CType::LongDouble
        | CType::Float32
        | CType::Float64
        | CType::Float32x
        | CType::Float64x
        | CType::Float128
        | CType::Float16
        | CType::Nullptr => Ok(ty),
        CType::Enum(e) if e.0.underlying().is_some() => Ok(ty),
        CType::Ptr(inner) if supported_pointee(inner) => Ok(ty),
        _ => Err(ty),
    }
}

/// A supported scalar, a structure or union (whose members were checked
/// when it was defined), or an array (of any rank) of one.
fn supported_object(ty: &CType) -> bool {
    match ty.unatomic() {
        CType::Array(elem, _) | CType::Vla(elem, _) => supported_object(elem),
        CType::Vector(elem, _) => supported_object(elem),
        CType::Ptr(inner) => supported_pointee(inner),
        CType::Int(_)
        | CType::Enum(_)
        | CType::Float
        | CType::Double
        | CType::LongDouble
        | CType::Float32
        | CType::Float64
        | CType::Float32x
        | CType::Float64x
        | CType::Float128
        | CType::Float16
        | CType::Complex(_)
        | CType::Record(_)
        | CType::Nullptr
        | CType::VaListTag => true,
        _ => false,
    }
}

// What a supported pointer may point to. A function type's parameters were
// validated as it was formed (`resolve_func_params`); its return was not:
// `void`, a supported scalar, or a structure or union (complete or not:
// only a call through the pointer needs it complete, 6.5.2.2p1).
fn supported_pointee(ty: &CType) -> bool {
    match ty.unatomic() {
        CType::Void => true,
        CType::Func(sig) => {
            *sig.ret.unatomic() == CType::Void
                || sig.ret.is_agg_value()
                || matches!(sig.ret.unatomic(), CType::Enum(_))
                || into_supported_scalar(sig.ret.clone()).is_ok()
        }
        _ => supported_object(ty),
    }
}

// Two definitions of one tag with the same members in the same order: same
// names, compatible types (C23 6.2.7p1), hence the same layout.
fn same_content(a: &RecordRef, b: &RecordRef) -> bool {
    let (Some(a), Some(b)) = (a.0.def(), b.0.def()) else {
        return false;
    };
    a.layout == b.layout
        && a.members.len() == b.members.len()
        && a.members.iter().zip(&b.members).all(|(x, y)| {
            x.name == y.name && x.offset == y.offset && x.bits == y.bits && x.ty.compatible(&y.ty)
        })
}

// The access unit of a bit-field of declared type `ty` occupying `width`
// bits from bit `start` of a record of `size` bytes: the smallest
// naturally aligned power-of-two unit holding them all — at most a unit of
// the type, which holds them unless the bit-field is packed — if that lies
// within the record, else exactly the bytes they span (as many as nine).
fn place_bit_field(start: u128, width: u32, ty: &CType, size: u64) -> (u64, BitField) {
    let first = (start / 8) as u64;
    let last = ((start + u128::from(width) - 1) / 8) as u64;
    let (offset, bytes) = [1, 2, 4, 8, 16]
        .into_iter()
        .find(|s| first / s == last / s)
        .map(|s| (first / s * s, s))
        .filter(|&(at, s)| at + s <= size)
        .unwrap_or((first, last - first + 1));
    let signed = ty.int().is_some_and(IntTy::is_signed);
    let shift = (start - u128::from(offset) * 8) as u32;
    (offset, BitField { size: bytes as u8, shift, width, signed })
}

// The precision of a bit-field's declared integer type: its width, or one
// value bit for `bool`.
fn bit_precision(ity: IntTy) -> u32 {
    ity.precision()
}

// gcc's type for a bit-field of `width` bits whose values fit in `int`
// without being one of the standard types (N3220 6.7.3.2p11: "a signed or
// unsigned integer type consisting of the specified number of bits"): it
// promotes to `int`, matches no `_Generic` association, and its `sizeof`
// is the smallest power-of-two number of bytes holding it.
#[derive(Debug, Clone, Copy)]
struct NarrowBits {
    width: u32,
    signed: bool,
}

impl NarrowBits {
    // a standard type of the same size, for `sizeof`
    fn sized_like(self) -> CType {
        CType::Int(match self.width {
            0..=8 => IntTy::UChar,
            9..=16 => IntTy::UShort,
            17..=32 => IntTy::UInt,
            33..=64 => IntTy::ULong,
            _ => IntTy::UInt128,
        })
    }
}

impl std::fmt::Display for NarrowBits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sign = if self.signed { "" } else { "unsigned " };
        write!(f, "{sign}int:{}", self.width)
    }
}

// The type a bit-field of declared type `declared` reads as (gcc): the
// declared type when the width is its precision, else the standard type
// of exactly that width and signedness, else the narrow N-bit type.
fn bit_field_ty(declared: &CType, width: u32) -> std::result::Result<CType, NarrowBits> {
    let declared = declared.without_top_quals();
    let ity = declared.int().expect("bit-fields have integer types");
    if width == bit_precision(ity) {
        return Ok(declared);
    }
    let signed = ity.is_signed();
    let std = match width {
        8 if signed => IntTy::SChar,
        8 => IntTy::UChar,
        16 if signed => IntTy::Short,
        16 => IntTy::UShort,
        32 if signed => IntTy::Int,
        32 => IntTy::UInt,
        64 if signed => IntTy::Long,
        64 => IntTy::ULong,
        _ => return Err(NarrowBits { width, signed }),
    };
    Ok(CType::Int(std))
}

// The value of a bit-field read or stored, `val` being of its declared
// type: converted to the type it reads as, a narrow one promoted to `int`
// at once (gcc promotes every bit-field narrower than `int` to `int`).
// A wide (>32) narrow value does not fit `int`, so it is not promoted: it
// rides in its declared type (loads, assignments and updates already
// yield the field's sign- or zero-extended value there), tagged with its
// N-bit type so arithmetic can wrap at `width` where gcc's typing of the
// N-bit type is observable.
fn bit_field_value(val: ValExpr, declared: &CType, bits: BitField) -> CheckedVal {
    let v = CheckedVal::from_scalar(val, declared.without_top_quals(), ConstVal::NotIce);
    match bit_field_ty(declared, bits.width) {
        Ok(ty) => convert_val(v, ty),
        Err(narrow) if narrow.width > 32 => CheckedVal { bit_field: Some(narrow), ..v },
        Err(narrow) => CheckedVal { bit_field: Some(narrow), ..convert_val(v, CType::INT) },
    }
}

// A wide (>32) narrow bit-field value in an arithmetic context: its N-bit
// type plus the declared integer type carrying its value.
#[derive(Debug, Clone, Copy)]
struct WideBits {
    narrow: NarrowBits,
    rep: IntTy,
}

fn wide_bits(v: &CheckedVal) -> Option<WideBits> {
    let narrow = v.bit_field.filter(|n| n.width > 32)?;
    Some(WideBits {
        narrow,
        rep: v.scalar_ty().int().expect("wide bit-fields are integers"),
    })
}

// The usual-arithmetic-conversion winner for a wide bit-field operand
// (gcc): a standard operand of its promoted type, or a wide narrow type.
#[derive(Clone, Copy)]
enum UacKind {
    Std(IntTy),
    Wide(WideBits),
}

fn uac_kind(v: &CheckedVal) -> UacKind {
    match wide_bits(v) {
        Some(w) => UacKind::Wide(w),
        None => UacKind::Std(v.scalar_ty().int().expect("integer operand")),
    }
}

// gcc ranks a wide narrow type by its precision against a standard type's
// promoted precision (so it beats `int`/`unsigned`, at 32 bits, and loses
// to every 64-bit standard type), and two narrow types by the usual rules
// with width as rank. Standard-vs-standard keeps `IntTy::usual_arith`.
fn uac_winner(a: UacKind, b: UacKind) -> UacKind {
    match (a, b) {
        (UacKind::Std(x), UacKind::Std(y)) => UacKind::Std(IntTy::usual_arith(x, y)),
        (UacKind::Wide(w), UacKind::Std(y)) => {
            if w.narrow.width > y.promote().bits() {
                UacKind::Wide(w)
            } else {
                UacKind::Std(y.promote())
            }
        }
        (UacKind::Std(x), UacKind::Wide(w)) => uac_winner(UacKind::Wide(w), UacKind::Std(x)),
        (UacKind::Wide(x), UacKind::Wide(y)) => {
            if x.narrow.signed == y.narrow.signed {
                UacKind::Wide(if x.narrow.width >= y.narrow.width {
                    x
                } else {
                    y
                })
            } else {
                let (s, u) = if x.narrow.signed { (x, y) } else { (y, x) };
                // the unsigned wins at equal or greater width; below it
                // the signed type holds every unsigned value
                UacKind::Wide(if u.narrow.width >= s.narrow.width {
                    u
                } else {
                    s
                })
            }
        }
    }
}

// Convert `v` to a wide narrow type: to its representative declared type,
// then reduced modulo 2^width (sign-extended per signedness), tagged.
fn wrap_wide(v: CheckedVal, w: &WideBits) -> CheckedVal {
    let span = v.span().clone();
    let mut v = convert_val(v, CType::Int(w.rep));
    let up = w.rep.bits() - w.narrow.width;
    let lit = |x: i128| ValExpr::int_lit(x, w.rep, span.clone());
    v.val = if w.narrow.signed {
        ValExpr::int_bin(
            IBinOp::AShr,
            ValExpr::int_bin(IBinOp::Shl, v.val, lit(i128::from(up)), span.clone()),
            lit(i128::from(up)),
            span,
        )
    } else {
        let mask = u128::MAX >> (128 - w.narrow.width);
        ValExpr::int_bin(IBinOp::And, v.val, lit(mask as i128), span)
    };
    if let ConstVal::Known(x) = v.const_val {
        let bits = BitField {
            size: 16,
            shift: 0,
            width: w.narrow.width,
            signed: w.narrow.signed,
        };
        v.const_val = ConstVal::Known(bits.truncate_128(x));
    }
    v.bit_field = Some(w.narrow);
    v
}

// The names an anonymous member contributes to its enclosing record.
fn collect_member_names(ty: &CType, out: &mut Vec<String>) {
    let Some(def) = ty.record().and_then(|r| r.0.def()) else {
        return;
    };
    for m in &def.members {
        match &m.name {
            Some(n) => out.push(n.clone()),
            None => collect_member_names(&m.ty, out),
        }
    }
}

fn member_has_name(m: &Member, name: &str) -> bool {
    match &m.name {
        Some(n) => n == name,
        None => m.ty.record().is_some_and(|r| r.0.member(name).is_some()),
    }
}

/// Whether an array type may be initialized from a string literal of encoding
/// `enc` (C17 6.7.9p14–p15, C23 6.7.10p15–p16): narrow/UTF-8 literals initialize
/// any character-type array (`char`, `signed char`, `unsigned char`); wide/UTF-16/
/// UTF-32 literals require an element type compatible with `wchar_t`/`char16_t`/
/// `char32_t` respectively (ignoring top-level element qualifiers).
fn can_init_array_from_string(ty: &CType, enc: StrEnc) -> bool {
    let CType::Array(elem, _) = ty.unqual_top() else {
        return false;
    };
    match (enc, elem.unqual_top()) {
        (StrEnc::Plain | StrEnc::Utf8, CType::Int(IntTy::Char | IntTy::SChar | IntTy::UChar)) => {
            true
        }
        (StrEnc::Wide, CType::Int(IntTy::Int)) => true,
        (StrEnc::Utf16, CType::Int(IntTy::UShort)) => true,
        (StrEnc::Utf32, CType::Int(IntTy::UInt)) => true,
        _ => false,
    }
}

/// A structure or union type carrying a flexible array member
/// (6.7.2.1p18): ISO C forbids such a type as a member of a structure
/// or as an element of an array, but gcc accepts both as an extension
/// (a `-Wpedantic` warning), typing them by their fixed part; as a
/// union member it does not even warn.
fn has_flexible_member(ty: &CType) -> bool {
    matches!(ty.unqual_top(), CType::Record(r) if r.0.def().is_some_and(|d| d.flexible))
}

fn string_literal_type(value: &[u8], enc: StrEnc, mode: LangMode) -> CType {
    let elem = match enc {
        StrEnc::Plain => IntTy::Char,
        StrEnc::Utf8 => {
            if mode.std >= Std::C23 {
                IntTy::UChar
            } else {
                IntTy::Char
            }
        }
        StrEnc::Wide => IntTy::Int,
        StrEnc::Utf16 => IntTy::UShort,
        StrEnc::Utf32 => IntTy::UInt,
    };
    let count = (value.len() / enc.unit_bytes()) as u64 + 1;
    CType::Array(Box::new(CType::Int(elem)), Some(count))
}

/// The declared type of an object with static storage duration, within the
/// supported subset. An unknown-bound array is fine until it must be
/// defined (`define_static_obj` checks completeness then).
fn check_static_type(ty: &CType, name: &str, span: &Span) -> Result<()> {
    if *ty.unatomic() == CType::Void {
        return Err(span
            .clone()
            .into_error(anyhow!("variable `{name}` declared `void`")));
    }
    if !supported_object(ty) {
        return Err(span.clone().into_error(anyhow!(
            "`{ty}` objects of static storage duration are not yet supported (TBD)"
        )));
    }
    Ok(())
}

/// A `const` object (an array is as qualified as its elements, 6.7.4.1p10),
/// which may live in read-only storage: modifying it is undefined (6.7.4.1p7).
fn is_readonly(ty: &CType) -> bool {
    match ty.unqual_top() {
        CType::Array(elem, _) | CType::Vla(elem, _) => is_readonly(elem),
        _ => ty.quals().contains(Quals::CONST),
    }
}

/// The value of a static initializer (N3220 6.6p7–p9): an arithmetic
/// constant — an integer in canonical form, a `float`/`double` value held
/// as an `f64` exactly representable in its C type, as `FloatLit` is, or a
/// `long double` one as its exact `F80` — or an address constant: a static
/// object's or a function's address plus a byte offset.
#[derive(Clone, Copy)]
enum StaticConst {
    Int(i128),
    Float(f64),
    LongDouble(F80),
    Float128(u128),
    Addr(RelocTarget, i64),
    LabelDiff { func: FuncId, lhs: LabelId, rhs: LabelId, addend: i64 },
}

impl StaticConst {
    fn truth(self) -> Option<bool> {
        match self {
            Self::Int(v) => Some(v != 0),
            Self::Float(x) => Some(x != 0.0),
            Self::LongDouble(x) => Some(!x.is_zero()),
            Self::Float128(b) => Some(!crate::types::F128(b).is_zero()),
            Self::Addr(..) | Self::LabelDiff { .. } => None,
        }
    }
}

#[derive(Clone, Copy)]
struct ConstantProbe {
    fold_string_loads: bool,
    fenv: bool,
}

/// Fold a static initializer to an arithmetic or address constant, or
/// `None` if it is not one. Integer operations fold through the same
/// `ConstVal` rules as integer constant expressions; floating ones are
/// evaluated in their own type with IEEE round-to-nearest, as at run time
/// (FLT_EVAL_METHOD 0); anything reading an object's value is not constant.
fn static_const(e: &ValExpr, statics: &IdTable<GlobalId, StaticObj>) -> Option<StaticConst> {
    fold_const(e, statics, None)
}

fn fold_const(
    e: &ValExpr,
    statics: &IdTable<GlobalId, StaticObj>,
    probe: Option<ConstantProbe>,
) -> Option<StaticConst> {
    let fold = |e: &ValExpr| fold_const(e, statics, probe);
    let fenv = probe.is_some_and(|p| p.fenv);
    let int = |e: &ValExpr| match fold(e)? {
        StaticConst::Int(v) => Some(v),
        _ => None,
    };
    let float = |e: &ValExpr| match fold(e)? {
        StaticConst::Float(x) => Some(x),
        _ => None,
    };
    let long_double = |e: &ValExpr| match fold(e)? {
        StaticConst::LongDouble(x) => Some(x),
        _ => None,
    };
    let float128 = |e: &ValExpr| match fold(e)? {
        StaticConst::Float128(b) => Some(crate::types::F128(b)),
        _ => None,
    };
    // a scalar tested against zero (`!`, `&&`, `||`, `?:`); a NaN is true
    let truth = |e: &ValExpr| fold(e)?.truth();
    let known = |c: ConstVal| match c {
        ConstVal::Known(v) => Some(StaticConst::Int(v)),
        _ => None,
    };
    // round an exact or `f64` result into the expression's floating type
    let in_type = |x: f64| match e.ty() {
        ScalarTy::Float | ScalarTy::Float32 => Some(StaticConst::Float(f64::from(x as f32))),
        ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => Some(StaticConst::Float(x)),
        ScalarTy::Float16 => Some(StaticConst::Float(crate::types::F16::from_f64(x).to_f64())),
        ScalarTy::Int(_)
        | ScalarTy::Ptr
        | ScalarTy::LongDouble
        | ScalarTy::Float64x
        | ScalarTy::Float128 => None,
    };
    match e.kind() {
        ValExprKind::IntLit(v) => Some(StaticConst::Int(*v)),
        // a function designator's address (6.3.2.1p4)
        ValExprKind::FuncAddr(id) => Some(StaticConst::Addr(RelocTarget::Func(*id), 0)),
        ValExprKind::LabelAddr(func, label) => {
            Some(StaticConst::Addr(RelocTarget::Label(*func, *label), 0))
        }
        ValExprKind::FloatLit(x) => Some(StaticConst::Float(*x)),
        ValExprKind::LongDoubleLit(x) => Some(StaticConst::LongDouble(*x)),
        ValExprKind::Float128Lit(b) => Some(StaticConst::Float128(*b)),
        ValExprKind::Float16Lit(b) => Some(StaticConst::Float(crate::types::F16(*b).to_f64())),
        ValExprKind::FloatNeg(expr) if e.ty() == ScalarTy::Float128 => {
            Some(StaticConst::Float128((-float128(expr)?).0))
        }
        ValExprKind::FloatNeg(expr) if e.ty() == ScalarTy::LongDouble => {
            Some(StaticConst::LongDouble(-long_double(expr)?))
        }
        ValExprKind::FloatNeg(expr) => Some(StaticConst::Float(-float(expr)?)),
        ValExprKind::FloatBin { op, lhs, rhs } if !fenv && e.ty() == ScalarTy::Float128 => {
            let (l, r) = (float128(lhs)?, float128(rhs)?);
            if probe.is_some() && *op == FBinOp::Div && r.is_zero() {
                return None;
            }
            Some(StaticConst::Float128(
                match op {
                    FBinOp::Add => l + r,
                    FBinOp::Sub => l - r,
                    FBinOp::Mul => l * r,
                    FBinOp::Div => l / r,
                }
                .0,
            ))
        }
        // `long double` arithmetic rounds once, from the exact result
        ValExprKind::FloatBin { op, lhs, rhs } if !fenv && e.ty() == ScalarTy::LongDouble => {
            let (l, r) = (long_double(lhs)?, long_double(rhs)?);
            if probe.is_some() && *op == FBinOp::Div && r.is_zero() {
                return None;
            }
            Some(StaticConst::LongDouble(match op {
                FBinOp::Add => l + r,
                FBinOp::Sub => l - r,
                FBinOp::Mul => l * r,
                FBinOp::Div => l / r,
            }))
        }
        ValExprKind::FloatCmp { pred, lhs, rhs } if !fenv && lhs.ty() == ScalarTy::Float128 => {
            let order = float128(lhs)?.compare(float128(rhs)?);
            let holds = match pred {
                FPred::UNe => order != Some(Ordering::Equal),
                FPred::OEq => order == Some(Ordering::Equal),
                FPred::OLt | FPred::QLt => order == Some(Ordering::Less),
                FPred::OLe | FPred::QLe => matches!(order, Some(Ordering::Less | Ordering::Equal)),
                FPred::OGt | FPred::QGt => order == Some(Ordering::Greater),
                FPred::OGe | FPred::QGe => {
                    matches!(order, Some(Ordering::Greater | Ordering::Equal))
                }
                FPred::ONe => matches!(order, Some(Ordering::Less | Ordering::Greater)),
                FPred::Uno => order.is_none(),
            };
            Some(StaticConst::Int(i128::from(holds)))
        }
        ValExprKind::FloatCmp { pred, lhs, rhs } if !fenv && lhs.ty() == ScalarTy::LongDouble => {
            let order = long_double(lhs)?.compare(long_double(rhs)?);
            let holds = match pred {
                FPred::UNe => order != Some(Ordering::Equal),
                FPred::OEq => order == Some(Ordering::Equal),
                FPred::OLt | FPred::QLt => order == Some(Ordering::Less),
                FPred::OLe | FPred::QLe => matches!(order, Some(Ordering::Less | Ordering::Equal)),
                FPred::OGt | FPred::QGt => order == Some(Ordering::Greater),
                FPred::OGe | FPred::QGe => {
                    matches!(order, Some(Ordering::Greater | Ordering::Equal))
                }
                FPred::ONe => matches!(order, Some(Ordering::Less | Ordering::Greater)),
                FPred::Uno => order.is_none(),
            };
            Some(StaticConst::Int(i128::from(holds)))
        }
        // `f32` operands are exact in `f64`, whose 53 bits make one more
        // rounding to `f32` of a +, -, *, / result innocuous
        ValExprKind::FloatBin { op, lhs, rhs } if !fenv => {
            let (l, r) = (float(lhs)?, float(rhs)?);
            if probe.is_some() && *op == FBinOp::Div && r == 0.0 {
                return None;
            }
            in_type(match op {
                FBinOp::Add => l + r,
                FBinOp::Sub => l - r,
                FBinOp::Mul => l * r,
                FBinOp::Div => l / r,
            })
        }
        ValExprKind::FloatCmp { pred, lhs, rhs } if !fenv => {
            let (l, r) = (float(lhs)?, float(rhs)?);
            let holds = pred.eval(l, r);
            Some(StaticConst::Int(i128::from(holds)))
        }
        ValExprKind::AddrOf(place) | ValExprKind::ArrayDecay(place) => {
            static_place(place, statics, probe)
        }
        ValExprKind::Convert(inner) if !fenv || (!e.ty().is_float() && !inner.ty().is_float()) => {
            static_const_convert(fold(inner)?, inner.ty(), e.ty())
        }
        ValExprKind::PtrStep { ptr, index, dir, elem_size, .. } => {
            let step = i64::try_from(int(index)?).ok()?.checked_mul(*elem_size)?;
            let step = match dir {
                PtrStepDir::Add => step,
                PtrStepDir::Sub => step.checked_neg()?,
            };
            match fold(ptr)? {
                StaticConst::Int(v) => Some(StaticConst::Int(i128::from(
                    (v as u64).wrapping_add(step as u64),
                ))),
                StaticConst::Addr(id, off) => Some(StaticConst::Addr(id, off.checked_add(step)?)),
                StaticConst::Float(_)
                | StaticConst::LongDouble(_)
                | StaticConst::Float128(_)
                | StaticConst::LabelDiff { .. } => None,
            }
        }
        // GNU C folds the distance between two addresses in one object
        // or between two labels in one function.
        ValExprKind::PtrDiff { lhs, rhs, elem_size } => match (fold(lhs)?, fold(rhs)?) {
            (StaticConst::Addr(a, x), StaticConst::Addr(b, y)) if a == b => {
                let bytes = x.checked_sub(y)?;
                (bytes % elem_size == 0).then_some(StaticConst::Int(i128::from(bytes / elem_size)))
            }
            (
                StaticConst::Addr(RelocTarget::Label(f1, l1), o1),
                StaticConst::Addr(RelocTarget::Label(f2, l2), o2),
            ) if f1 == f2 && *elem_size == 1 => Some(StaticConst::LabelDiff {
                func: f1,
                lhs: l1,
                rhs: l2,
                addend: o1.checked_sub(o2)?,
            }),
            _ => None,
        },
        ValExprKind::IntUn { op, expr } => match (op, fold(expr)?) {
            (IntUnOp::Neg, StaticConst::LabelDiff { func, lhs, rhs, addend }) => {
                Some(StaticConst::LabelDiff {
                    func,
                    lhs: rhs,
                    rhs: lhs,
                    addend: addend.checked_neg()?,
                })
            }
            (_, StaticConst::Int(v)) => {
                known(ConstVal::Known(v).int_un(*op, e.ty().int()?, e.span()))
            }
            _ => None,
        },
        ValExprKind::LogNot(expr) => Some(StaticConst::Int(i128::from(!truth(expr)?))),
        ValExprKind::IntBin { op, lhs, rhs } => match (op, fold(lhs)?, fold(rhs)?) {
            (
                IBinOp::Add,
                StaticConst::LabelDiff { func, lhs, rhs, addend },
                StaticConst::Int(c),
            )
            | (
                IBinOp::Add,
                StaticConst::Int(c),
                StaticConst::LabelDiff { func, lhs, rhs, addend },
            ) => Some(StaticConst::LabelDiff {
                func,
                lhs,
                rhs,
                addend: addend.checked_add(i64::try_from(c).ok()?)?,
            }),
            (
                IBinOp::Sub,
                StaticConst::LabelDiff { func, lhs, rhs, addend },
                StaticConst::Int(c),
            ) => Some(StaticConst::LabelDiff {
                func,
                lhs,
                rhs,
                addend: addend.checked_sub(i64::try_from(c).ok()?)?,
            }),
            (
                IBinOp::Sub,
                StaticConst::Addr(RelocTarget::Label(f1, l1), o1),
                StaticConst::Addr(RelocTarget::Label(f2, l2), o2),
            ) if f1 == f2 => {
                if l1 == l2 {
                    Some(StaticConst::Int(i128::from(o1.checked_sub(o2)?)))
                } else {
                    Some(StaticConst::LabelDiff {
                        func: f1,
                        lhs: l1,
                        rhs: l2,
                        addend: o1.checked_sub(o2)?,
                    })
                }
            }
            (_, StaticConst::Int(l), StaticConst::Int(r)) => known(ConstVal::Known(l).int_bin(
                ConstVal::Known(r),
                *op,
                e.ty().int()?,
                rhs.ty().int()?,
                e.span(),
            )),
            _ => None,
        },
        ValExprKind::Cmp { pred, lhs, rhs } => {
            known(ConstVal::Known(int(lhs)?).cmp(ConstVal::Known(int(rhs)?), *pred))
        }
        ValExprKind::Logic { op, lhs, rhs } => {
            let l = truth(lhs)?;
            if l == (*op == LogicOp::Or) {
                Some(StaticConst::Int(i128::from(l)))
            } else {
                Some(StaticConst::Int(i128::from(truth(rhs)?)))
            }
        }
        ValExprKind::Cond { cond, then, els } => {
            if truth(cond)? {
                fold(then)
            } else {
                fold(els)
            }
        }
        ValExprKind::Load(place)
            if probe.is_some_and(|p| p.fold_string_loads)
                && !place.volatile()
                && !place.atomic() =>
        {
            if let Some(StaticConst::Addr(RelocTarget::Global(id), offset)) =
                static_place(place, statics, probe)
                && statics[id].is_string_literal()
            {
                return fold_string_load(&statics[id], offset, e.ty().int()?);
            }
            fold_complex_part(place, statics)
        }
        // a part of a complex constant (`(double) z`, `__real__ z`)
        ValExprKind::Load(place) => fold_complex_part(place, statics),
        ValExprKind::BitOp { op, expr } => {
            let v = int(expr)?;
            let param_ty = expr.ty().int()?;
            Some(StaticConst::Int(Sema::eval_bit_op(*op, param_ty, v)?))
        }
        ValExprKind::ComplexTest { expr, .. } if !fenv => {
            let (_, re, im) = static_complex(expr, statics)?;
            let nonzero = |x| match x {
                StaticConst::Int(x) => Some(x != 0),
                StaticConst::Float(x) => Some(x != 0.0),
                StaticConst::LongDouble(x) => Some(!x.is_zero()),
                StaticConst::Float128(b) => Some(b != 0),
                StaticConst::Addr(..) | StaticConst::LabelDiff { .. } => None,
            };
            Some(StaticConst::Int(i128::from(nonzero(re)? || nonzero(im)?)))
        }
        ValExprKind::ComplexCmp { ne, lhs, rhs, real } if !fenv => {
            let parts = |o: &ComplexOperand| match o {
                ComplexOperand::Real(v) => {
                    let zero = match real {
                        ScalarTy::Int(_) => StaticConst::Int(0),
                        ScalarTy::LongDouble => StaticConst::LongDouble(F80::from_f64(0.0)),
                        _ => StaticConst::Float(0.0),
                    };
                    Some((fold(v)?, zero))
                }
                ComplexOperand::Complex(e) => {
                    static_complex(e, statics).map(|(_, re, im)| (re, im))
                }
            };
            let equal = |a, b| match (a, b) {
                (StaticConst::Int(a), StaticConst::Int(b)) => Some(a == b),
                (StaticConst::Float(a), StaticConst::Float(b)) => Some(a == b),
                (StaticConst::LongDouble(a), StaticConst::LongDouble(b)) => {
                    Some(a.compare(b) == Some(Ordering::Equal))
                }
                _ => None,
            };
            let ((a, b), (c, d)) = (parts(lhs)?, parts(rhs)?);
            let eq = equal(a, c)? && equal(b, d)?;
            Some(StaticConst::Int(i128::from(eq != *ne)))
        }
        _ => None,
    }
}

fn fold_complex_part(place: &Place, statics: &IdTable<GlobalId, StaticObj>) -> Option<StaticConst> {
    let PlaceKind::Member { base, offset, .. } = place.kind() else {
        return None;
    };
    let PlaceKind::Agg(agg) = base.kind() else {
        return None;
    };
    let (_, re, im) = static_complex(agg, statics)?;
    Some(if *offset == 0 { re } else { im })
}

fn fold_string_load(obj: &StaticObj, offset: i64, ty: IntTy) -> Option<StaticConst> {
    let GlobalInit::Data { chunks, .. } = obj.init()? else {
        return None;
    };
    let [DataChunk::Bytes(bytes)] = chunks.as_slice() else {
        return None;
    };
    let start = usize::try_from(offset).ok()?;
    let width = (ty.bits() / 8) as usize;
    if obj.layout()?.align != width as u64 || !start.is_multiple_of(width) {
        return None;
    }
    let mut word = [0u8; 16];
    word[..width].copy_from_slice(bytes.get(start..start.checked_add(width)?)?);
    Some(StaticConst::Int(ty.wrap_const(i128::from_le_bytes(word))))
}

/// The address a place designates, if it is an address constant: a static
/// object (not thread-local — a thread-local address is a run-time per-thread
/// value, 6.6p9), `*p` / `p[i]` of an address constant `p`, or a member of
/// either at its byte offset (`&s.m`, 6.6p9).
fn static_place(
    place: &Place,
    statics: &IdTable<GlobalId, StaticObj>,
    probe: Option<ConstantProbe>,
) -> Option<StaticConst> {
    match place.kind() {
        PlaceKind::Static(id) => {
            (!statics[*id].thread_local()).then_some(StaticConst::Addr(RelocTarget::Global(*id), 0))
        }
        PlaceKind::Deref(ptr) => fold_const(ptr, statics, probe),
        PlaceKind::Member { base, offset, .. } => match static_place(base, statics, probe)? {
            StaticConst::Addr(id, off) => Some(StaticConst::Addr(
                id,
                off.checked_add(i64::try_from(*offset).ok()?)?,
            )),
            StaticConst::Int(v) => Some(StaticConst::Int(i128::from(
                (v as u64).wrapping_add(*offset),
            ))),
            StaticConst::Float(_)
            | StaticConst::LongDouble(_)
            | StaticConst::Float128(_)
            | StaticConst::LabelDiff { .. } => None,
        },
        PlaceKind::Local(_) | PlaceKind::Agg(_) | PlaceKind::BitField { .. } => None,
    }
}

/// Fold a complex static initializer to its real type and the constants of
/// its two parts, each computed as at run time.
fn static_complex(
    e: &AggExpr,
    statics: &IdTable<GlobalId, StaticObj>,
) -> Option<(ScalarTy, StaticConst, StaticConst)> {
    if let AggExprKind::Cond { cond, then, els } = e.kind() {
        let arm = if static_const(cond, statics)?.truth()? {
            then
        } else {
            els
        };
        return static_complex(arm, statics);
    }
    let AggExprKind::Complex(c) = e.kind() else {
        return None;
    };
    let real = c.real();
    let parts = |e: &AggExpr| static_complex(e, statics).map(|(_, re, im)| (re, im));
    let operand = |o: &ComplexOperand| match o {
        ComplexOperand::Real(v) => static_const(v, statics).map(|x| (x, None)),
        ComplexOperand::Complex(e) => parts(e).map(|(re, im)| (re, Some(im))),
    };
    let (re, im) = match c.kind() {
        ComplexKind::Make { re, im } => (static_const(re, statics)?, static_const(im, statics)?),
        ComplexKind::Convert { expr, from } => {
            let (re, im) = parts(expr)?;
            (
                static_const_convert(re, *from, real)?,
                static_const_convert(im, *from, real)?,
            )
        }
        ComplexKind::Neg(expr) => {
            let (re, im) = parts(expr)?;
            if let Some(ity) = real.int() {
                let (StaticConst::Int(re), StaticConst::Int(im)) = (re, im) else {
                    return None;
                };
                (
                    StaticConst::Int(ity.wrap_const(re.wrapping_neg())),
                    StaticConst::Int(ity.wrap_const(im.wrapping_neg())),
                )
            } else {
                (float_const_neg(re)?, float_const_neg(im)?)
            }
        }
        ComplexKind::Conj(expr) => {
            let (re, im) = parts(expr)?;
            if let Some(ity) = real.int() {
                let StaticConst::Int(im) = im else {
                    return None;
                };
                (re, StaticConst::Int(ity.wrap_const(im.wrapping_neg())))
            } else {
                (re, float_const_neg(im)?)
            }
        }
        // with a real operand on one side, only the parts it meets change
        // (Annex G.5.1)
        ComplexKind::Bin { op, lhs, rhs } if real.int().is_some() => {
            let ity = real.int().unwrap();
            let int_op =
                |(a, b): (StaticConst, Option<StaticConst>)| -> Option<(i128, Option<i128>)> {
                    let StaticConst::Int(a) = a else { return None };
                    let b = match b {
                        Some(StaticConst::Int(v)) => Some(v),
                        Some(_) => return None,
                        None => None,
                    };
                    Some((a, b))
                };
            let (l, r) = (int_op(operand(lhs)?)?, int_op(operand(rhs)?)?);
            let (re, im) = complex_int_const_bin(*op, ity, l, r)?;
            (StaticConst::Int(re), StaticConst::Int(im))
        }
        ComplexKind::Bin { op, lhs, rhs } => {
            let bin = |op, l, r| float_const_bin(op, real, l, r);
            match (operand(lhs)?, operand(rhs)?, *op) {
                ((a, Some(b)), (c, Some(d)), op @ (FBinOp::Add | FBinOp::Sub)) => {
                    (bin(op, a, c)?, bin(op, b, d)?)
                }
                ((a, Some(b)), (c, None), op @ (FBinOp::Add | FBinOp::Sub)) => (bin(op, a, c)?, b),
                ((a, None), (c, Some(d)), FBinOp::Add) => (bin(FBinOp::Add, a, c)?, d),
                ((a, None), (c, Some(d)), FBinOp::Sub) => {
                    (bin(FBinOp::Sub, a, c)?, float_const_neg(d)?)
                }
                ((a, None), (c, Some(d)), FBinOp::Mul) => {
                    (bin(FBinOp::Mul, a, c)?, bin(FBinOp::Mul, a, d)?)
                }
                ((a, Some(b)), (c, None), op @ (FBinOp::Mul | FBinOp::Div)) => {
                    (bin(op, a, c)?, bin(op, b, c)?)
                }
                // the formula, as at run time; a NaN part (which the
                // run time would try to recover) is not folded
                ((a, Some(b)), (c, Some(d)), FBinOp::Mul) => {
                    let x = bin(
                        FBinOp::Sub,
                        bin(FBinOp::Mul, a, c)?,
                        bin(FBinOp::Mul, b, d)?,
                    )?;
                    let y = bin(
                        FBinOp::Add,
                        bin(FBinOp::Mul, a, d)?,
                        bin(FBinOp::Mul, b, c)?,
                    )?;
                    (finite_const(x)?, finite_const(y)?)
                }
                ((a, b), (c, Some(d)), FBinOp::Div) => {
                    let b = b.unwrap_or(StaticConst::Float(0.0));
                    complex_const_div(real, [a, b, c, d])?
                }
                _ => return None,
            }
        }
        ComplexKind::Update { .. } => return None,
    };
    Some((real, re, im))
}

fn static_const_convert(val: StaticConst, from: ScalarTy, to: ScalarTy) -> Option<StaticConst> {
    let in_type = |x: f64| {
        Some(StaticConst::Float(match to {
            ScalarTy::Float | ScalarTy::Float32 => f64::from(x as f32),
            ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => x,
            ScalarTy::Float16 => crate::types::F16::from_f64(x).to_f64(),
            _ => return None,
        }))
    };
    match val {
        StaticConst::Float128(b) => {
            let x = crate::types::F128(b);
            match to {
                ScalarTy::Float128 => Some(val),
                ScalarTy::Float16 => Some(StaticConst::Float(
                    crate::types::F16::from_f64(x.to_f64()).to_f64(),
                )),
                ScalarTy::Float | ScalarTy::Float32 => {
                    Some(StaticConst::Float(f64::from(x.to_f32()) as f64))
                }
                ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => {
                    Some(StaticConst::Float(x.to_f64()))
                }
                ScalarTy::LongDouble | ScalarTy::Float64x => {
                    Some(StaticConst::LongDouble(x.to_f80()))
                }
                ScalarTy::Int(IntTy::Bool) => Some(StaticConst::Int(i128::from(!x.is_zero()))),
                ScalarTy::Int(i) => x
                    .trunc_int128()
                    .and_then(|(neg, mag)| i.from_signed_mag(neg, mag))
                    .map(StaticConst::Int),
                ScalarTy::Ptr => None,
            }
        }
        StaticConst::Int(v) if to == ScalarTy::Float128 => {
            let neg = from.is_signed() && v < 0;
            let mag = if neg { v.unsigned_abs() } else { v as u128 };
            Some(StaticConst::Float128(
                crate::types::F128::from_int128(neg, mag).0,
            ))
        }
        StaticConst::Float(x) if to == ScalarTy::Float128 => {
            Some(StaticConst::Float128(crate::types::F128::from_f64(x).0))
        }
        StaticConst::LongDouble(x) if to == ScalarTy::Float128 => {
            Some(StaticConst::Float128(crate::types::F128::from_f80(x).0))
        }
        StaticConst::Int(v) if to == ScalarTy::LongDouble || to == ScalarTy::Float64x => {
            let neg = from.is_signed() && v < 0;
            let mag = if neg { v.unsigned_abs() } else { v as u128 };
            Some(StaticConst::LongDouble(F80::from_int128(neg, mag)))
        }
        StaticConst::Float(x) if to == ScalarTy::LongDouble || to == ScalarTy::Float64x => {
            Some(StaticConst::LongDouble(F80::from_f64(x)))
        }
        StaticConst::LongDouble(x) => match to {
            ScalarTy::LongDouble | ScalarTy::Float64x => Some(StaticConst::LongDouble(x)),
            ScalarTy::Float | ScalarTy::Float32 => Some(StaticConst::Float(x.to_float(true))),
            ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => {
                Some(StaticConst::Float(x.to_float(false)))
            }
            ScalarTy::Float128 => Some(StaticConst::Float128(crate::types::F128::from_f80(x).0)),
            ScalarTy::Float16 => Some(StaticConst::Float(
                crate::types::F16::from_f64(x.to_float(false)).to_f64(),
            )),
            ScalarTy::Int(IntTy::Bool) => Some(StaticConst::Int(i128::from(!x.is_zero()))),
            ScalarTy::Int(i) => x
                .trunc_int128()
                .and_then(|(neg, mag)| i.from_signed_mag(neg, mag))
                .map(StaticConst::Int),
            ScalarTy::Ptr => None,
        },
        StaticConst::Int(v) => match (from, to) {
            (ScalarTy::Int(i), ScalarTy::Float16) => {
                let neg = i.is_signed() && v < 0;
                let mag = if neg { v.unsigned_abs() } else { v as u128 };
                Some(StaticConst::Float(
                    crate::types::F16::from_int128(neg, mag).to_f64(),
                ))
            }
            (ScalarTy::Int(i), ScalarTy::Float | ScalarTy::Float32) if !i.is_signed() => {
                Some(StaticConst::Float(f64::from(v as u128 as f32)))
            }
            (ScalarTy::Int(_), ScalarTy::Float | ScalarTy::Float32) => {
                Some(StaticConst::Float(f64::from(v as f32)))
            }
            (ScalarTy::Int(i), ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x)
                if !i.is_signed() =>
            {
                Some(StaticConst::Float(v as u128 as f64))
            }
            (ScalarTy::Int(_), ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x) => {
                Some(StaticConst::Float(v as f64))
            }
            (from, ScalarTy::Int(to)) => Some(StaticConst::Int(convert_int_const(v, from, to))),
            (_, ScalarTy::Ptr) => Some(StaticConst::Int(i128::from(v as u64))),
            _ => None,
        },
        StaticConst::Float(x) => match to {
            ScalarTy::Float
            | ScalarTy::Double
            | ScalarTy::Float32
            | ScalarTy::Float64
            | ScalarTy::Float32x => in_type(x),
            ScalarTy::Int(IntTy::Bool) => Some(StaticConst::Int(i128::from(x != 0.0))),
            ScalarTy::Int(i) => float_to_int(x, i).map(StaticConst::Int),
            ScalarTy::Ptr | ScalarTy::LongDouble | ScalarTy::Float64x | ScalarTy::Float128 => None,
            ScalarTy::Float16 => in_type(x),
        },
        addr @ StaticConst::Addr(..) if to.machine_ty().size() == 8 => Some(addr),
        StaticConst::Addr(..) => None,
        diff @ StaticConst::LabelDiff { .. } if matches!(to, ScalarTy::Int(i) if i != IntTy::Bool) => {
            Some(diff)
        }
        StaticConst::LabelDiff { .. } => None,
    }
}

fn int_const_div(a: i128, b: i128, ity: IntTy) -> Option<i128> {
    if b == 0 {
        return None;
    }
    if ity.is_signed() {
        let min = match ity {
            IntTy::Int128 => i128::MIN,
            _ => ity.range().0,
        };
        if a == min && b == -1 {
            return None;
        }
        Some(ity.wrap_const(a.wrapping_div(b)))
    } else {
        Some(ity.wrap_const(((a as u128) / (b as u128)) as i128))
    }
}

fn complex_int_const_bin(
    op: FBinOp,
    ity: IntTy,
    (a, b): (i128, Option<i128>),
    (c, d): (i128, Option<i128>),
) -> Option<(i128, i128)> {
    let w = |v: i128| ity.wrap_const(v);
    let add = |x: i128, y: i128| w(x.wrapping_add(y));
    let sub = |x: i128, y: i128| w(x.wrapping_sub(y));
    let mul = |x: i128, y: i128| w(x.wrapping_mul(y));
    let div = |x: i128, y: i128| int_const_div(x, y, ity);
    Some(match (op, b, d) {
        (FBinOp::Add, Some(b), Some(d)) => (add(a, c), add(b, d)),
        (FBinOp::Add, Some(b), None) => (add(a, c), b),
        (FBinOp::Add, None, Some(d)) => (add(a, c), d),
        (FBinOp::Sub, Some(b), Some(d)) => (sub(a, c), sub(b, d)),
        (FBinOp::Sub, Some(b), None) => (sub(a, c), b),
        (FBinOp::Sub, None, Some(d)) => (sub(a, c), w(d.wrapping_neg())),
        (FBinOp::Mul, Some(b), Some(d)) => (sub(mul(a, c), mul(b, d)), add(mul(a, d), mul(b, c))),
        (FBinOp::Mul, Some(b), None) => (mul(a, c), mul(b, c)),
        (FBinOp::Mul, None, Some(d)) => (mul(a, c), mul(a, d)),
        (FBinOp::Div, Some(b), None) => (div(a, c)?, div(b, c)?),
        (FBinOp::Div, b, Some(d)) => {
            let b = b.unwrap_or(0);
            let lt = if ity.is_signed() {
                c.unsigned_abs() < d.unsigned_abs()
            } else {
                (c as u128) < (d as u128)
            };
            if lt {
                let r = div(c, d)?;
                let denom = add(d, mul(c, r));
                (
                    div(add(mul(a, r), b), denom)?,
                    div(sub(mul(b, r), a), denom)?,
                )
            } else {
                let r = div(d, c)?;
                let denom = add(c, mul(d, r));
                (
                    div(add(a, mul(b, r)), denom)?,
                    div(sub(b, mul(a, r)), denom)?,
                )
            }
        }
        (_, None, None) => return None,
    })
}

fn is_int_ice_val(e: &ValExpr) -> bool {
    e.ty().int().is_some()
        && match e.kind() {
            ValExprKind::IntLit(_) => true,
            ValExprKind::Convert(inner)
            | ValExprKind::IntUn { expr: inner, .. }
            | ValExprKind::LogNot(inner) => is_int_ice_val(inner),
            ValExprKind::IntBin { lhs, rhs, .. }
            | ValExprKind::Cmp { lhs, rhs, .. }
            | ValExprKind::Logic { lhs, rhs, .. } => is_int_ice_val(lhs) && is_int_ice_val(rhs),
            ValExprKind::Cond { cond, then, els } => {
                is_int_ice_val(cond) && is_int_ice_val(then) && is_int_ice_val(els)
            }
            ValExprKind::Load(p) => matches!(
                p.kind(),
                PlaceKind::Member { base, .. } if matches!(base.kind(), PlaceKind::Agg(a) if is_int_ice_complex(a))
            ),
            ValExprKind::ComplexTest { expr, real } => {
                real.int().is_some() && is_int_ice_complex(expr)
            }
            ValExprKind::ComplexCmp { lhs, rhs, real, .. } => {
                real.int().is_some() && is_int_ice_operand(lhs) && is_int_ice_operand(rhs)
            }
            _ => false,
        }
}

fn is_int_ice_operand(o: &ComplexOperand) -> bool {
    match o {
        ComplexOperand::Real(v) => is_int_ice_val(v),
        ComplexOperand::Complex(e) => is_int_ice_complex(e),
    }
}

fn is_int_ice_complex(e: &AggExpr) -> bool {
    match e.kind() {
        AggExprKind::Cond { cond, then, els } => {
            is_int_ice_val(cond) && is_int_ice_complex(then) && is_int_ice_complex(els)
        }
        AggExprKind::Complex(c) if c.real().int().is_some() => match c.kind() {
            ComplexKind::Make { re, im } => is_int_ice_val(re) && is_int_ice_val(im),
            ComplexKind::Convert { expr, from } => from.int().is_some() && is_int_ice_complex(expr),
            ComplexKind::Neg(expr) | ComplexKind::Conj(expr) => is_int_ice_complex(expr),
            ComplexKind::Bin { lhs, rhs, .. } => is_int_ice_operand(lhs) && is_int_ice_operand(rhs),
            ComplexKind::Update { .. } => false,
        },
        _ => false,
    }
}

fn ice_complex_operand(o: &ComplexOperand) -> Option<(i128, i128)> {
    match o {
        ComplexOperand::Real(v) if is_int_ice_val(v) => match static_const(v, &IdTable::new())? {
            StaticConst::Int(x) => Some((x, 0)),
            _ => None,
        },
        ComplexOperand::Complex(e) => ice_complex(e),
        _ => None,
    }
}

fn ice_complex(e: &AggExpr) -> Option<(i128, i128)> {
    if !is_int_ice_complex(e) {
        return None;
    }
    match static_complex(e, &IdTable::new())? {
        (ScalarTy::Int(_), StaticConst::Int(re), StaticConst::Int(im)) => Some((re, im)),
        _ => None,
    }
}

// a finite floating constant, or `None`
fn finite_const(x: StaticConst) -> Option<StaticConst> {
    let finite = match x {
        StaticConst::Float(x) => x.is_finite(),
        StaticConst::LongDouble(x) => x.to_float(false).is_finite(),
        _ => false,
    };
    finite.then_some(x)
}

// `(a+bi)/(c+di)` folded through `long double`, whose extra precision
// leaves the parts' final rounding to `real` all but correct; only a
// finite result is folded.
fn complex_const_div(
    real: ScalarTy,
    parts: [StaticConst; 4],
) -> Option<(StaticConst, StaticConst)> {
    let wide = |x| match x {
        StaticConst::Float(x) => Some(F80::from_f64(x)),
        StaticConst::LongDouble(x) => Some(x),
        _ => None,
    };
    let [a, b, c, d] = [
        wide(parts[0])?,
        wide(parts[1])?,
        wide(parts[2])?,
        wide(parts[3])?,
    ];
    let denom = c * c + d * d;
    let re = (a * c + b * d) / denom;
    let im = (b * c - a * d) / denom;
    let narrow = |x: F80| {
        let x = match real {
            ScalarTy::LongDouble => StaticConst::LongDouble(x),
            ScalarTy::Float => StaticConst::Float(x.to_float(true)),
            _ => StaticConst::Float(x.to_float(false)),
        };
        finite_const(x)
    };
    Some((narrow(re)?, narrow(im)?))
}

fn float_const_neg(x: StaticConst) -> Option<StaticConst> {
    match x {
        StaticConst::Float(x) => Some(StaticConst::Float(-x)),
        StaticConst::LongDouble(x) => Some(StaticConst::LongDouble(-x)),
        _ => None,
    }
}

// `l op r` at the floating type `ty`, as `static_const` folds `FloatBin`
fn float_const_bin(
    op: FBinOp,
    ty: ScalarTy,
    l: StaticConst,
    r: StaticConst,
) -> Option<StaticConst> {
    match (l, r) {
        (StaticConst::LongDouble(l), StaticConst::LongDouble(r)) => {
            Some(StaticConst::LongDouble(match op {
                FBinOp::Add => l + r,
                FBinOp::Sub => l - r,
                FBinOp::Mul => l * r,
                FBinOp::Div => l / r,
            }))
        }
        (StaticConst::Float(l), StaticConst::Float(r)) => {
            let x = match op {
                FBinOp::Add => l + r,
                FBinOp::Sub => l - r,
                FBinOp::Mul => l * r,
                FBinOp::Div => l / r,
            };
            Some(StaticConst::Float(match ty {
                ScalarTy::Float => f64::from(x as f32),
                _ => x,
            }))
        }
        _ => None,
    }
}

/// A floating value converted to an integer type (6.3.1.4p1): truncated
/// toward zero; one out of the type's range (or NaN) is undefined, so not a
/// constant.
fn float_to_int(x: f64, ty: IntTy) -> Option<i128> {
    const TWO_127: f64 = 170141183460469231731687303715884105728.0;
    const TWO_128: f64 = 340282366920938463463374607431768211456.0;
    let t = x.trunc();
    if !t.is_finite() {
        return None;
    }
    match ty {
        IntTy::Bool => Some(i128::from(x != 0.0)),
        IntTy::UInt128 => (0.0..TWO_128).contains(&t).then_some(t as u128 as i128),
        IntTy::Int128 => (-TWO_127..TWO_127).contains(&t).then_some(t as i128),
        _ => {
            if !(-TWO_127..TWO_127).contains(&t) {
                return None;
            }
            let n = t as i128;
            ty.fits_signed(n).then_some(n)
        }
    }
}

/// The byte image of a scalar static object (little-endian; a floating
/// value in its IEEE 754 binary32/binary64 encoding; an address an 8-byte
/// `R_X86_64_64`-style relocation over zero bytes). An all-zero image is
/// `Zero`, so it lands in `.bss` like an uninitialized object (`-0.0` is not
/// all zero bits).
fn scalar_image(ty: ScalarTy, value: StaticConst) -> GlobalInit {
    let mut bytes = vec![0; ty.machine_ty().size()];
    let mut relocs = Vec::new();
    write_scalar(&mut bytes, &mut relocs, 0, ty, value);
    finish_image(bytes, relocs)
}

/// The byte image of a static aggregate from its flattened initializer
/// (N3220 6.7.10p11): each store, in list order, must be an arithmetic or
/// address constant; a later store replaces what an earlier one wrote over
/// the same bytes (p20), and bytes no store covers are zero (p22).
fn static_image(
    size: u64,
    stores: Vec<(u64, InitValue)>,
    statics: &IdTable<GlobalId, StaticObj>,
    span: &Span,
) -> Result<GlobalInit> {
    // Cap the PROGBITS image size of a nonzero-initialized object so a
    // pathological array cannot blow up the output object file on disk;
    // an all-zero mutable object lands in `.bss` as `Zero`.
    const MAX_INITIALIZED_SIZE: u64 = 2 * 1024 * 1024 * 1024;
    let not_constant = |span: &Span| {
        span.clone()
            .into_error(anyhow!("initializer element is not constant"))
    };
    // Fold the stores sparsely, one scalar at a time: each replaces what
    // an earlier store wrote over its bytes, relocations included, and
    // only nonzero bytes are kept. The object's own size is never
    // allocated until a nonzero byte or relocation proves it needed.
    let mut sparse: BTreeMap<u64, u8> = BTreeMap::new();
    let mut relocs: BTreeMap<u64, DataReloc> = BTreeMap::new();
    for (offset, value) in stores {
        // a bit-field's value replaces only its own bits of the bytes it
        // shares with neighbouring bit-fields
        if let InitValue::Bits(v, bits) = &value {
            let Some(StaticConst::Int(raw)) = static_const(v, statics) else {
                return Err(not_constant(v.span()));
            };
            // A unit may be up to 17 bytes (a packed 128-bit field starting
            // mid-byte): split the shifted mask and value across the low 16
            // bytes (`u128`) and an optional 17th byte (`u8`).
            let mask = bits.mask_128();
            let val = (raw as u128) & mask;
            let shift = bits.shift;
            let field_lo = mask << shift;
            let placed_lo = val << shift;
            let (field_hi, placed_hi) = if shift > 0 && shift + bits.width > 128 {
                let r = 128 - shift;
                ((mask >> r) as u8, (val >> r) as u8)
            } else {
                (0u8, 0u8)
            };
            for i in 0..u64::from(bits.size) {
                let (m, b) = if i < 16 {
                    ((field_lo >> (8 * i)) as u8, (placed_lo >> (8 * i)) as u8)
                } else {
                    (field_hi, placed_hi)
                };
                if m == 0 {
                    continue;
                }
                let at = offset + i;
                let reloc_from = at.saturating_sub(7);
                let overlapping: Vec<u64> = relocs
                    .range(reloc_from..=at)
                    .filter(|&(&r, rel)| r + rel.target.width() as u64 > at)
                    .map(|(&r, _)| r)
                    .collect();
                for r in overlapping {
                    relocs.remove(&r);
                }
                let old = sparse.get(&at).copied().unwrap_or(0);
                let new = (old & !m) | (b & m);
                if new == 0 {
                    sparse.remove(&at);
                } else {
                    sparse.insert(at, new);
                }
            }
            continue;
        }
        // a structure value is never constant (6.6p7); a complex one stores
        // its two parts
        let parts = match value {
            InitValue::Scalar(v) => {
                let value = static_const(&v, statics).ok_or_else(|| not_constant(v.span()))?;
                vec![(offset, v.ty(), value)]
            }
            InitValue::Agg(a) => match static_complex(&a, statics) {
                Some((real, re, im)) => {
                    let size = real.machine_ty().size() as u64;
                    vec![(offset, real, re), (offset + size, real, im)]
                }
                None if matches!(a.kind(), AggExprKind::Complex(_)) => {
                    return Err(not_constant(&a.span));
                }
                None => return Err(not_constant(span)),
            },
            InitValue::Bits(..) => unreachable!("bit-field stores are folded above"),
        };
        for (offset, ty, value) in parts {
            store_static_scalar(&mut sparse, &mut relocs, offset, ty, value);
        }
    }
    if sparse.is_empty() && relocs.is_empty() {
        return Ok(GlobalInit::Zero);
    }
    let relocs: Vec<DataReloc> = relocs.into_values().collect();
    if size > MAX_INITIALIZED_SIZE {
        return Err(span
            .clone()
            .into_error(anyhow!("object too large to initialize")));
    }
    // Pack nonzero bytes into chunks separated by compact zero runs so
    // compiler memory stays proportional to nonzero content, not `size`.
    const MIN_ZERO_RUN: u64 = 16;
    let mut chunks: Vec<DataChunk> = Vec::new();
    let mut cursor: u64 = 0;
    for (at, b) in sparse {
        let gap = at - cursor;
        if gap >= MIN_ZERO_RUN {
            chunks.push(DataChunk::Zero(gap as usize));
            chunks.push(DataChunk::Bytes(vec![b]));
        } else {
            match chunks.last_mut() {
                Some(DataChunk::Bytes(buf)) => {
                    buf.resize(buf.len() + gap as usize, 0);
                    buf.push(b);
                }
                _ => {
                    let mut buf = vec![0; gap as usize + 1];
                    buf[gap as usize] = b;
                    chunks.push(DataChunk::Bytes(buf));
                }
            }
        }
        cursor = at + 1;
    }
    let tail = size - cursor;
    if tail > 0 {
        if tail < MIN_ZERO_RUN
            && let Some(DataChunk::Bytes(buf)) = chunks.last_mut()
        {
            buf.resize(buf.len() + tail as usize, 0);
        } else {
            chunks.push(DataChunk::Zero(tail as usize));
        }
    }
    Ok(GlobalInit::Data { chunks, relocs })
}

// One scalar store of a static image, replacing what earlier stores wrote
// over its bytes, relocations included.
fn store_static_scalar(
    sparse: &mut BTreeMap<u64, u8>,
    relocs: &mut BTreeMap<u64, DataReloc>,
    offset: u64,
    ty: ScalarTy,
    value: StaticConst,
) {
    let width = ty.machine_ty().size() as u64;
    let end = offset + width;
    let mut buf = vec![0; width as usize];
    let mut own_relocs = Vec::new();
    write_scalar(&mut buf, &mut own_relocs, 0, ty, value);
    // Drop only the bytes this store replaces, by range: a whole-map
    // `retain` per store is quadratic in the number of stores (a
    // 900k-character string literal has one store per character).
    while let Some(at) = sparse.range(offset..end).next().map(|(&at, _)| at) {
        sparse.remove(&at);
    }
    let reloc_from = offset.saturating_sub(7);
    let overlapping: Vec<u64> = relocs
        .range(reloc_from..end)
        .filter(|&(&r, rel)| r + rel.target.width() as u64 > offset)
        .map(|(&r, _)| r)
        .collect();
    for at in overlapping {
        relocs.remove(&at);
    }
    for (i, b) in buf.iter().enumerate() {
        if *b != 0 {
            sparse.insert(offset + i as u64, *b);
        }
    }
    for mut r in own_relocs {
        r.offset = offset as usize + r.offset;
        relocs.insert(r.offset as u64, r);
    }
}

/// Write one scalar constant into an image at `offset`, replacing whatever
/// an earlier store put there, relocations included.
fn write_scalar(
    bytes: &mut [u8],
    relocs: &mut Vec<DataReloc>,
    offset: usize,
    ty: ScalarTy,
    value: StaticConst,
) {
    let size = ty.machine_ty().size();
    relocs.retain(|r| r.offset + r.target.width() <= offset || r.offset >= offset + size);
    // x87 extended: the significand, then sign and exponent, then six zero
    // bytes of padding (as gcc emits them)
    if let StaticConst::Float128(b) = value {
        let slot = &mut bytes[offset..offset + size];
        slot.copy_from_slice(&b.to_le_bytes()[..size]);
        return;
    }
    if let StaticConst::LongDouble(x) = value {
        let slot = &mut bytes[offset..offset + size];
        slot[..8].copy_from_slice(&x.mant.to_le_bytes());
        slot[8..10].copy_from_slice(&x.sign_exp.to_le_bytes());
        slot[10..].fill(0);
        return;
    }
    let bits: i128 = match value {
        StaticConst::Addr(target, addend) => {
            relocs.push(DataReloc { offset, target, addend });
            0
        }
        StaticConst::LabelDiff { func, lhs, rhs, addend } => {
            relocs.push(DataReloc {
                offset,
                target: RelocTarget::LabelDiff { func, lhs, rhs, width: size as u8 },
                addend,
            });
            0
        }
        StaticConst::Int(v) => v,
        StaticConst::Float(x) if matches!(ty, ScalarTy::Float | ScalarTy::Float32) => {
            i128::from(crate::types::f32_bits(x))
        }
        StaticConst::Float(x) if ty == ScalarTy::Float16 => {
            i128::from(crate::types::F16::from_f64(x).0)
        }
        StaticConst::Float(x) => i128::from(x.to_bits()),
        StaticConst::LongDouble(_) | StaticConst::Float128(_) => {
            unreachable!("written above")
        }
    };
    bytes[offset..offset + size].copy_from_slice(&bits.to_le_bytes()[..size]);
}

/// An all-zero image without relocations is `Zero`, so it lands in `.bss`
/// like an uninitialized object.
fn finish_image(bytes: Vec<u8>, relocs: Vec<DataReloc>) -> GlobalInit {
    if relocs.is_empty() && bytes.iter().all(|&b| b == 0) {
        GlobalInit::Zero
    } else {
        GlobalInit::bytes(bytes, relocs)
    }
}

/// An lvalue of array type is not *modifiable* (N3220 6.3.2.1p1), so it cannot
/// be assigned, compound-assigned, or stepped; `*v` of a `void *` designates
/// no object at all.
fn check_modifiable(lv: &CheckedPlace) -> Result<CType> {
    match &lv.ty {
        PlaceTy::Array(ty) => Err(lv
            .span
            .clone()
            .into_error(anyhow!("array type `{ty}` is not assignable"))),
        PlaceTy::Void => Err(lv
            .span
            .clone()
            .into_error(anyhow!("invalid use of void expression"))),
        // `check_place` turns designators away before an update reaches here
        PlaceTy::Func(_) => unreachable!("a function designator is not an lvalue"),
        // a modifiable lvalue is neither an array, incomplete, nor
        // const-qualified (6.3.2.1p1)
        PlaceTy::Scalar(scalar) | PlaceTy::Complex(scalar) | PlaceTy::Vector(scalar)
            if scalar.quals().contains(Quals::CONST) =>
        {
            Err(lv
                .span
                .clone()
                .into_error(anyhow!("assignment of read-only lvalue of type `{scalar}`")))
        }
        PlaceTy::Scalar(scalar) if matches!(scalar.unatomic(), CType::Enum(e) if e.0.underlying().is_none()) => {
            Err(lv
                .span
                .clone()
                .into_error(anyhow!("invalid use of incomplete type `{scalar}`")))
        }
        PlaceTy::Scalar(scalar) | PlaceTy::Complex(scalar) | PlaceTy::Vector(scalar) => {
            Ok(scalar.clone())
        }
        // nor, for a structure or union, complete with a `const` member at
        // any depth
        PlaceTy::Record(ty) => {
            let record = ty.record().expect("a record place has record type");
            let msg = if ty.quals().contains(Quals::CONST) {
                format!("assignment of read-only lvalue of type `{ty}`")
            } else if record.0.def().is_none() {
                format!("invalid use of incomplete type `{ty}`")
            } else if record.0.has_const_member() {
                format!("assignment of `{ty}`, which has a read-only member")
            } else {
                return Ok(ty.clone());
            };
            Err(lv.span.clone().into_error(anyhow!("{msg}")))
        }
    }
}

fn asm_scalar_type(
    sty: ScalarTy,
    reg: Option<crate::types::AsmRegClass>,
    allow_mem: bool,
    span: &Span,
) -> Result<crate::types::Type> {
    use crate::types::{AsmRegClass, Type};
    let ty = match sty {
        ScalarTy::Int(i) => match i.bits() {
            8 => Type::I8,
            16 => Type::I16,
            32 => Type::I32,
            64 => Type::I64,
            _ => {
                return Err(span
                    .clone()
                    .into_error(anyhow!("unsupported integer width in `asm` operand")));
            }
        },
        ScalarTy::Ptr => Type::Ptr,
        ScalarTy::Float | ScalarTy::Float32 => Type::F32,
        ScalarTy::Double | ScalarTy::Float64 | ScalarTy::Float32x => Type::F64,
        _ => {
            return Err(span
                .clone()
                .into_error(anyhow!("unsupported floating-point type in `asm` operand")));
        }
    };
    if let Some(rc) = reg {
        match rc {
            AsmRegClass::Xmm if !allow_mem && matches!(ty, Type::I8 | Type::I16) => {
                return Err(span.clone().into_error(anyhow!(
                    "narrow integer cannot use XMM constraint `x` in `asm`"
                )));
            }
            AsmRegClass::AnyGpr
            | AsmRegClass::ByteGpr
            | AsmRegClass::LegacyGpr
            | AsmRegClass::Fixed(_)
            | AsmRegClass::Xmm => {}
        }
    }
    Ok(ty)
}

fn parse_asm_constraint(
    raw: &str,
    is_output: bool,
    outputs: &[crate::types::AsmOperandMeta],
    span: &Span,
) -> Result<crate::types::AsmConstraint> {
    use crate::types::{AsmConstraint, AsmDir, AsmRegClass};

    let s = raw.trim();
    if s.is_empty() {
        return Err(span
            .clone()
            .into_error(anyhow!("empty operand constraint in `asm`")));
    }

    let (dir, rest) = if is_output {
        if let Some(r) = s.strip_prefix('=') {
            (AsmDir::Out, r)
        } else if let Some(r) = s.strip_prefix('+') {
            (AsmDir::InOut, r)
        } else {
            return Err(span
                .clone()
                .into_error(anyhow!("output operand constraint lacks `=`")));
        }
    } else {
        if s.contains('=') {
            return Err(span
                .clone()
                .into_error(anyhow!("input operand constraint contains `=`")));
        }
        if s.contains('+') {
            return Err(span
                .clone()
                .into_error(anyhow!("input operand constraint contains `+`")));
        }
        if s.contains('&') {
            return Err(span
                .clone()
                .into_error(anyhow!("input operand constraint contains `&`")));
        }
        // Tied input: `[name]` or decimal operand number.
        if let Some(inner) = s.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            let Some(idx) = outputs
                .iter()
                .position(|o| o.name.as_deref() == Some(inner))
            else {
                return Err(span.clone().into_error(anyhow!(
                    "matching constraint `[{inner}]` references unknown output"
                )));
            };
            let target = &outputs[idx].constraint;
            return Ok(AsmConstraint {
                dir: AsmDir::In,
                earlyclobber: false,
                allow_reg: target.allow_reg,
                allow_mem: target.allow_mem,
                allow_imm: false,
                imm_int_only: false,
                tied_to: Some(idx),
            });
        }
        if s.bytes().all(|b| b.is_ascii_digit()) {
            let idx: usize = s.parse().map_err(|_| {
                span.clone().into_error(anyhow!(
                    "matching constraint references invalid operand number"
                ))
            })?;
            if idx >= outputs.len() {
                return Err(span.clone().into_error(anyhow!(
                    "matching constraint references invalid operand number"
                )));
            }
            let target = &outputs[idx].constraint;
            return Ok(AsmConstraint {
                dir: AsmDir::In,
                earlyclobber: false,
                allow_reg: target.allow_reg,
                allow_mem: target.allow_mem,
                allow_imm: false,
                imm_int_only: false,
                tied_to: Some(idx),
            });
        }
        (AsmDir::In, s)
    };

    let mut earlyclobber = false;
    let mut allow_reg: Option<AsmRegClass> = None;
    let mut allow_mem = false;
    let mut allow_imm = false;
    let mut imm_int_only = false;

    let set_reg = |slot: &mut Option<AsmRegClass>, rc: AsmRegClass| {
        if slot.is_none() || matches!(rc, AsmRegClass::Fixed(_)) {
            *slot = Some(rc);
        }
    };

    for ch in rest.chars() {
        match ch {
            '&' if is_output => earlyclobber = true,
            '%' | '*' | '#' | '?' | '!' => {}
            'r' | 'q' => set_reg(&mut allow_reg, AsmRegClass::AnyGpr),
            'Q' => set_reg(&mut allow_reg, AsmRegClass::ByteGpr),
            'R' => set_reg(&mut allow_reg, AsmRegClass::LegacyGpr),
            'a' => set_reg(&mut allow_reg, AsmRegClass::Fixed(0)),
            'b' => set_reg(&mut allow_reg, AsmRegClass::Fixed(3)),
            'c' => set_reg(&mut allow_reg, AsmRegClass::Fixed(1)),
            'd' => set_reg(&mut allow_reg, AsmRegClass::Fixed(2)),
            'S' => set_reg(&mut allow_reg, AsmRegClass::Fixed(6)),
            'D' => set_reg(&mut allow_reg, AsmRegClass::Fixed(7)),
            'x' | 'v' => set_reg(&mut allow_reg, AsmRegClass::Xmm),
            'm' | 'o' | 'V' => allow_mem = true,
            'g' => {
                set_reg(&mut allow_reg, AsmRegClass::AnyGpr);
                allow_mem = true;
                if !is_output {
                    allow_imm = true;
                }
            }
            'i' | 'e' | 's' | 'I' | 'J' | 'K' | 'L' | 'M' | 'N' | 'O' if !is_output => {
                allow_imm = true;
            }
            'n' if !is_output => {
                allow_imm = true;
                imm_int_only = true;
            }
            _ => {
                return Err(span
                    .clone()
                    .into_error(anyhow!("unsupported constraint `{raw}` in `asm`")));
            }
        }
    }

    if allow_reg.is_none() && !allow_mem && !allow_imm {
        return Err(span
            .clone()
            .into_error(anyhow!("invalid operand constraint `{raw}` in `asm`")));
    }

    Ok(AsmConstraint {
        dir,
        earlyclobber,
        allow_reg,
        allow_mem,
        allow_imm,
        imm_int_only,
        tied_to: None,
    })
}

fn parse_asm_clobber(
    raw: &str,
    clobbers: &mut crate::types::AsmClobbers,
    span: &Span,
) -> Result<()> {
    let s = raw.trim();
    if s == "memory" {
        clobbers.memory = true;
        return Ok(());
    }
    if matches!(s, "cc" | "flags" | "dirflag" | "fpsr") {
        clobbers.cc = true;
        return Ok(());
    }
    let reg = s.strip_prefix('%').unwrap_or(s).to_ascii_lowercase();
    if matches!(
        reg.as_str(),
        "rsp" | "esp" | "sp" | "spl" | "rbp" | "ebp" | "bp" | "bpl"
    ) {
        return Err(span.clone().into_error(anyhow!(
            "cannot clobber stack or frame pointer `{raw}` in `asm`"
        )));
    }
    if let Some(n) = reg.strip_prefix("xmm")
        && let Ok(idx) = n.parse::<u8>()
        && idx < 16
    {
        clobbers.xmm_mask |= 1u16 << idx;
        return Ok(());
    }
    let gpr = match reg.as_str() {
        "rax" | "eax" | "ax" | "al" | "ah" => Some(0u8),
        "rcx" | "ecx" | "cx" | "cl" | "ch" => Some(1),
        "rdx" | "edx" | "dx" | "dl" | "dh" => Some(2),
        "rbx" | "ebx" | "bx" | "bl" | "bh" => Some(3),
        "rsi" | "esi" | "si" | "sil" => Some(6),
        "rdi" | "edi" | "di" | "dil" => Some(7),
        _ => reg.strip_prefix('r').and_then(|rest| {
            let digits = rest.strip_suffix(['d', 'w', 'b']).unwrap_or(rest);
            let code: u8 = digits.parse().ok()?;
            (8..=15).contains(&code).then_some(code)
        }),
    };
    if let Some(code) = gpr {
        clobbers.gpr_mask |= 1u16 << code;
        return Ok(());
    }
    Err(span
        .clone()
        .into_error(anyhow!("unknown register name `{raw}` in `asm`")))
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

    // `__builtin_object_size` answers for the cases gcc resolves only
    // under optimization (matching gcc at -O0), checked as ICEs.
    #[test]
    fn object_size_static_answers() {
        let ok = "\
            int glob[30];
            int f(void) {
                int a[10];
                char buf[16];
                char *hp = buf;
                _Static_assert(__builtin_object_size(a, 0) == 40, \"whole\");
                _Static_assert(__builtin_object_size(&a[100], 0) == 0, \"oob\");
                _Static_assert(__builtin_object_size(a + 3, 1) == (unsigned long)-1, \"arith t1\");
                _Static_assert(__builtin_object_size(a + 3, 3) == 0, \"arith t3\");
                _Static_assert(__builtin_object_size(buf + 1, 0) == 15, \"arith t0\");
                _Static_assert(__builtin_object_size(hp, 0) == (unsigned long)-1, \"var copy\");
                _Static_assert(__builtin_object_size(glob + 5, 1) == (unsigned long)-1, \"glob arith\");
                _Static_assert(__builtin_object_size(\"hello\", 1) == 6, \"literal\");
                return 0;
            }";
        analyze(ok).unwrap();
        let bad = "int f(void) { int a[3]; return (int)__builtin_object_size(a, 4); }";
        let err = analyze(bad).unwrap_err();
        assert!(err.to_string().contains("between 0 and 3"), "{err}");
    }

    // `__builtin_dynamic_object_size`: static answers fold like
    // `__builtin_object_size`; a VLA's answer is a runtime value.
    #[test]
    fn dynamic_object_size_answers() {
        let ok = "\
            int glob[30];
            int f(void) {
                _Static_assert(__builtin_dynamic_object_size(glob, 0) == 120, \"static\");
                _Static_assert(__builtin_dynamic_object_size(glob, 3) == 120, \"static t3\");
                return 0;
            }";
        analyze(ok).unwrap();
        let runtime = "\
            int f(int n) {
                int a[n];
                _Static_assert(__builtin_dynamic_object_size(a, 0) == 20, \"runtime\");
                return 0;
            }";
        assert!(analyze(runtime).is_err());
        // but the call itself analyzes (and evaluates at run time)
        let call = "int f(int n) { int a[n]; return (int)__builtin_dynamic_object_size(a, 0); }";
        analyze(call).unwrap();
    }

    // `_chk` overflow warnings fire when the destination size and the
    // write length are both statically known (gcc -Wstringop-overflow).
    #[test]
    fn chk_overflow_warnings() {
        fn warnings_of(source: &str) -> Vec<String> {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT_FILE: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "chellsey-sema-chk-{}-{}.c",
                std::process::id(),
                NEXT_FILE.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::write(&path, source).unwrap();
            let sources = SourceManager::new();
            let tokens = Lexer::new(&sources, LangMode::default())
                .lex(&path)
                .unwrap();
            std::fs::remove_file(path).unwrap();
            let unit = Parser::new(tokens).parse().unwrap();
            let mut sema = Sema::new(LangMode::default());
            sema.analyze(unit).unwrap();
            sema.warnings().iter().map(|w| w.message.clone()).collect()
        }
        let over = warnings_of(
            "int f(char *s) { char buf[16]; __builtin___memcpy_chk(buf, s, 20, __builtin_object_size(buf, 0)); return buf[0]; }",
        );
        assert!(
            over.iter()
                .any(|m| m.contains("writing 20 bytes into a region of size 16")),
            "{over:?}"
        );
        let plain = warnings_of(
            "int f(char *s) { char buf[16]; __builtin_memcpy(buf, s, 20); return buf[0]; }",
        );
        assert!(
            plain
                .iter()
                .any(|m| m.contains("overflows the destination")),
            "{plain:?}"
        );
        let fit = warnings_of(
            "int f(char *s) { char buf[16]; __builtin___memcpy_chk(buf, s, 3, __builtin_object_size(buf, 0)); return buf[0]; }",
        );
        assert!(fit.iter().all(|m| !m.contains("overflows")), "{fit:?}");
        let bound = warnings_of(
            "int f(void) { char buf[16]; return __builtin___snprintf_chk(buf, 20, 0, __builtin_object_size(buf, 0), \"x\"); }",
        );
        assert!(
            bound
                .iter()
                .any(|m| m.contains("specified bound 20 exceeds destination size 16")),
            "{bound:?}"
        );
    }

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
        let tokens = Lexer::new(&sources, LangMode::default())
            .lex(&path)
            .unwrap();
        std::fs::remove_file(path).unwrap();
        let unit = Parser::new(tokens).parse().unwrap();
        Sema::new(LangMode::default()).analyze(unit)
    }

    // The memory accesses of the source's IR, one per line, in order.
    fn ir_accesses(source: &str) -> Vec<String> {
        let ir = crate::ir::lower(crate::hir::build(analyze(source).unwrap()));
        ir.to_string()
            .lines()
            .filter(|l| l.contains("load") || l.contains("store"))
            .map(|l| l.trim().to_owned())
            .collect()
    }

    // Each access carries its lvalue's volatility (6.7.4p8): through a
    // pointer to volatile, a volatile record's members and bit-fields, a
    // volatile global, and the initializer of a volatile aggregate local;
    // the pointer objects themselves and plain accesses stay unmarked.
    // A variable bound becomes a hidden `size_t` object initialized just
    // before the declaration that formed it; the array's storage is
    // allocated there (after the stack pointer is saved) and released
    // where its block ends and where a jump leaves it.
    #[test]
    fn variable_length_arrays_evaluate_bounds_once_and_release_storage() {
        let program =
            analyze("int f(int n) { int m = n; int a[m][3]; a[0][0] = m; return a[0][0]; }")
                .unwrap();
        let checked::StmtKind::Decls(decls) = program.funcs()[0].body()[1].kind() else {
            panic!("expected the bound and the array");
        };
        let ulong = ScalarTy::Int(IntTy::ULong);
        assert!(matches!(decls[0].kind(), LocalKind::Scalar { ty, init: Some(_) } if *ty == ulong));
        assert!(matches!(decls[1].kind(), LocalKind::Vla { align: 4, .. }));
        let lines = ir_stack_ops(
            "int f(int n) { int s = 0; for (int i = 0; i < n; i++) { int a[n]; a[0] = i; \
             if (i == 2) continue; if (i == 5) break; s += a[0]; } return s; }",
        );
        // one save and allocation; restores for `continue`, `break` and the
        // block's end
        let count = |op: &str| lines.iter().filter(|l| l.contains(op)).count();
        let ops = (count("stacksave"), count("alloca"), count("stackrestore"));
        assert_eq!(ops, (1, 1, 3));
        let err = analyze("int f(int n) { goto in; { int a[n]; in: a[0] = 1; return a[0]; } }")
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "jump into the scope of an identifier with variably modified type"
        );
    }

    // `sizeof` of a variable length array is computed at run time and is no
    // integer constant expression; its alignment, and the size of a
    // pointer to one, are constants. A definition's VLA parameter bounds
    // are hidden objects initialized on entry.
    #[test]
    fn variable_length_array_sizes_are_run_time_values() {
        let case = |e: &str| {
            format!("int f(int n) {{ int a[n]; switch (1) {{ case {e}: return 1; }} return 0; }}")
        };
        let err = analyze(&case("sizeof a")).unwrap_err().to_string();
        assert_eq!(err, "case label is not an integer constant expression");
        for constant in ["_Alignof(int[n])", "sizeof(int (*)[3])", "sizeof &a"] {
            analyze(&case(constant)).unwrap();
        }
        let program = analyze("int g(int n, int m, int a[n][m]) { return a[1][2]; }").unwrap();
        let checked::StmtKind::Decls(bounds) = program.funcs()[0].body()[0].kind() else {
            panic!("expected the entry bounds");
        };
        // `n` and `m`, though only `m` survives the adjustment
        assert_eq!(bounds.len(), 2);
    }

    // The stack operations of the source's IR, one per line, in order.
    fn ir_stack_ops(source: &str) -> Vec<String> {
        let ir = crate::ir::lower(crate::hir::build(analyze(source).unwrap()));
        ir.to_string()
            .lines()
            .filter(|l| l.contains("alloca") || l.contains("stack"))
            .map(|l| l.trim().to_owned())
            .collect()
    }

    #[test]
    fn accesses_carry_their_lvalue_volatility() {
        let source = "struct S { int a; int b : 3; }; volatile int g; int h;\n\
             int f(volatile int *p, volatile struct S *s, int *q) {\n\
               int x = *p; s->a = 1; s->b = 2; *q = 5; g++; h = 1;\n\
               volatile struct S t = { 1, 2 };\n\
               return x + t.a; }";
        let volatile: Vec<bool> = ir_accesses(source)
            .iter()
            .filter(|l| l.contains('['))
            .map(|l| l.contains("volatile"))
            .collect();
        // *p; s->a =; s->b = (unit load, store); *q =; g++ (load, store);
        // h =; t's zero fill, `a` and `b` (unit load, store); t.a
        let want = [
            true, true, true, true, false, true, true, false, true, true, true, true, true,
        ];
        assert_eq!(volatile, want, "{:#?}", ir_accesses(source));
    }

    #[test]
    fn fallthrough_must_directly_precede_a_switch_label() {
        let msg = "`fallthrough` attribute must directly precede a `case` or `default` label";
        for source in [
            "int main(void) { [[fallthrough]]; return 0; }",
            "int main(void) { switch (0) { case 0: [[fallthrough]]; return 1; default: return 0; } }",
            "int main(void) { __attribute__((fallthrough)); return 0; }",
            "[[fallthrough]]; int main(void) { return 0; }",
        ] {
            let error = analyze(source).unwrap_err();
            assert!(error.to_string().contains(msg), "{source}: {error}");
        }
        for source in [
            "int main(void) { switch (0) { case 0: [[fallthrough]]; default: return 0; } }",
            "int main(void) { switch (1) { case 1: __attribute__((fallthrough)); case 2: return 0; } }",
        ] {
            analyze(source).unwrap();
        }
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
        let expected_arr_ptr = ValueTy::Scalar(ScalarCType::Ptr(Box::new(CType::Array(
            Box::new(CType::INT),
            Some(3),
        ))));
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
        assert!(matches!(callee, Callee::Direct(id, _) if *id == f_id));
    }

    #[test]
    fn function_designators_decay_to_one_func_addr() {
        // `f`, `&f`, and `**f` are all the same pointer (6.3.2.1p4, 6.5.4.2p3)
        let program = analyze(
            "int f(int);
             int main(void) { int (*a)(int) = f, (*b)(int) = &f, (*c)(int) = **f; return 0; }",
        )
        .unwrap();
        let f_id = program.info().funcs().iter().next().unwrap().0;
        let checked::StmtKind::Decls(decls) = program.funcs()[0].body()[0].kind() else {
            panic!("expected declarations");
        };
        for decl in decls {
            let LocalKind::Scalar { init: Some(init), .. } = decl.kind() else {
                panic!("expected an initialized scalar");
            };
            let ValExprKind::FuncAddr(id) = init.kind() else {
                panic!("expected the function's address, got {init:?}");
            };
            assert_eq!(*id, f_id);
        }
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

    // gcc rejects these only past `-fsyntax-only`, so the differential
    // diagnostic files cannot cross-check them.
    #[test]
    fn va_start_needs_a_variadic_function_and_two_arguments() {
        let err = analyze("void f(int n) { __builtin_va_list ap; __builtin_va_start(ap, n); }")
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "`va_start` used in a function with fixed parameters"
        );

        let err = analyze("void f(int n, ...) { __builtin_va_list ap; __builtin_va_start(ap); }")
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "`__builtin_va_start` takes 2 argument(s), but 1 given"
        );

        analyze("void f(...) { __builtin_va_list ap; __builtin_c23_va_start(ap); }").unwrap();
    }

    #[test]
    fn library_builtins_lower_to_the_plain_function() {
        // `fabs`/`sqrt` check here (they call libm at link time, as the
        // plain functions do), `alloca` is a clean TBD, and unknown
        // `__builtin_` names stay undeclared calls.
        let program = analyze(
            "double f(double x) { return __builtin_fabs(x) + __builtin_sqrt(x); }\n\
             void g(void) { __builtin_abort(); }\n\
             float h(float x) { return __builtin_fmaxf(x, 1); }\n\
             long double c(long double _Complex z) { return __builtin_cabsl(__builtin_cexpl(z)); }\n\
             double _Complex p(double _Complex z) { return __builtin_cpow(z, 2); }\n\
             double r(double _Complex z) { return __builtin_creal(z); }",
        )
        .unwrap();
        let names: Vec<&str> = program
            .info()
            .funcs()
            .iter()
            .map(|(id, f)| {
                let _ = id;
                f.name()
            })
            .collect();
        assert!(names.contains(&"fabs"), "{names:?}");
        assert!(names.contains(&"sqrt"), "{names:?}");
        assert!(names.contains(&"abort"), "{names:?}");
        for name in ["fmaxf", "cabsl", "cexpl", "cpow"] {
            assert!(names.contains(&name), "{name}: {names:?}");
        }
        // gcc expands `__builtin_creal` inline: no `creal` entity at all
        assert!(!names.contains(&"creal"), "{names:?}");

        // `__builtin_alloca` is no library call: its `size_t` operand
        // feeds the stack allocation itself
        let program = analyze("void *f(void) { return __builtin_alloca(8); }").unwrap();
        let checked::StmtKind::Return(Some(ret)) = program.funcs()[0].body()[0].kind() else {
            panic!("expected a value return");
        };
        let ValExprKind::Alloca { size, align: 16 } = ret.kind() else {
            panic!("expected an alloca, got {ret:?}");
        };
        assert_eq!(size.ty(), ScalarTy::Int(IntTy::ULong));

        let err = analyze("int f(void) { return __builtin_wibble(1); }").unwrap_err();
        assert_eq!(
            err.to_string(),
            "call to undeclared function `__builtin_wibble`"
        );
    }

    #[test]
    fn quiet_comparison_builtins_lower_to_quiet_predicates() {
        // The six `<math.h>` quiet comparisons are floating comparisons
        // under the usual arithmetic conversions (an integer operand
        // converts to the floating common type); `islessgreater` is the
        // ordered-and-unequal predicate and `isunordered` the unordered
        // one, the other four the ordered relational predicates.
        let program = analyze(
            "int a(double x, double y) { return __builtin_isgreater(x, y); }\n\
             int b(float x, long double y) { return __builtin_isgreaterequal(x, y); }\n\
             int c(double x, int y) { return __builtin_isless(x, y); }\n\
             int d(long double x, float y) { return __builtin_islessequal(x, y); }\n\
             int e(float x, float y) { return __builtin_islessgreater(x, y); }\n\
             int f(double x, double y) { return __builtin_isunordered(x, y); }",
        )
        .unwrap();
        let preds: Vec<FPred> = program
            .funcs()
            .iter()
            .map(|f| {
                let checked::StmtKind::Return(Some(ret)) = &f.body()[0].kind() else {
                    panic!("expected a value return");
                };
                let ValExprKind::FloatCmp { pred, .. } = ret.kind() else {
                    panic!("expected a float comparison, got {ret:?}");
                };
                *pred
            })
            .collect();
        assert_eq!(
            preds,
            [
                FPred::QGt,
                FPred::QGe,
                FPred::QLt,
                FPred::QLe,
                FPred::ONe,
                FPred::Uno,
            ]
        );
        // floating literals fold in constant expressions, as gcc allows
        analyze(
            "_Static_assert(__builtin_isgreater(2.0, 1.0), \"gt\");\n\
             _Static_assert(__builtin_islessgreater(1.0L, 2.0L), \"lg\");\n\
             _Static_assert(__builtin_isunordered(__builtin_nan(\"\"), 1.0f), \"uno\");\n\
             static const int folded = __builtin_islessequal(2, 2.0);\n\
             int arr[__builtin_isgreater(3.0, 2.0) + 1];",
        )
        .unwrap();
        let err = analyze("int f(void) { return __builtin_isgreater(2, 1); }").unwrap_err();
        assert_eq!(
            err.to_string(),
            "`__builtin_isgreater` requires floating-point operands (got `int` and `int`)"
        );
        let err = analyze("int f(void) { return __builtin_isless(1.0); }").unwrap_err();
        assert_eq!(
            err.to_string(),
            "`__builtin_isless` takes 2 argument(s), but 1 given"
        );
    }

    #[test]
    fn tgmath_macros_select_by_argument_type() {
        // Each function returns one tgmath call; the callee it lowers to
        // is the float/double/long double form the arguments select
        // (the full macro set is exercised once in `all` below; these are
        // the differential cases the link-without-libm suite cannot run)
        let program = analyze(
            "#include <tgmath.h>\n\
             float a(float x) { return sqrt(x); }\n\
             double b(double x) { return sqrt(x); }\n\
             long double c(long double x) { return sqrt(x); }\n\
             double d(int x) { return sqrt(x); }\n\
             double e(float x) { return pow(x, 2); }\n\
             float e2(float x) { return pow(x, 2.0f); }\n\
             long double f(double x, long double y) { return pow(x, y); }\n\
             float g(float x) { return fma(x, x, x); }\n\
             double g2(float x) { return fma(x, x, 1); }\n\
             float fm(float x) { return fmod(x, x); }\n\
             float nt(float x) { return nexttoward(x, 2.0L); }\n\
             int h(long double x) { return ilogb(x); }\n\
             double i(double x, double *p) { return modf(x, p); }\n\
             float j(float x, float *p) { return modf(x, p); }\n\
             double _Complex cs(double _Complex z) { return sqrt(z); }\n\
             float ca(float _Complex z) { return fabs(z); }\n\
             double _Complex cp(float _Complex z, int n) { return pow(z, n); }\n\
             long double _Complex cl(long double z) { return cproj(z); }\n\
             int k(float x) { return signbit(x); }\n\
             double all(float x, double y, long double z, int *ip, double *dp) {\n\
                 double s = 0;\n\
                 s += acos(x); s += asin(y); s += atan(z); s += cos(x);\n\
                 s += sin(y); s += tan(z); s += acosh(x); s += asinh(y);\n\
                 s += atanh(z); s += cosh(x); s += sinh(y); s += tanh(z);\n\
                 s += exp(x); s += exp2(y); s += expm1(z); s += log(x);\n\
                 s += log10(y); s += log1p(z); s += log2(x); s += cbrt(y);\n\
                 s += ceil(z); s += floor(x); s += trunc(y); s += round(z);\n\
                 s += nearbyint(x); s += rint(y); s += fabs(z); s += logb(x);\n\
                 s += erf(y); s += erfc(z); s += tgamma(x); s += lgamma(y);\n\
                 s += atan2(x, y); s += hypot(y, z); s += fdim(x, y);\n\
                 s += fmax(y, z); s += fmin(x, z); s += fmod(x, x); s += remainder(y, z);\n\
                 s += copysign(x, y); s += nextafter(y, z);\n\
                 s += nexttoward(x, z); s += frexp(y, ip); s += frexp(z, ip);\n\
                 s += modf(y, dp); s += ldexp(x, 2); s += scalbn(z, 2);\n\
                 s += scalbln(y, 2); s += fma(x, y, z); s += remquo(y, z, ip);\n\
                 s += lrint(z); s += llrint(x); s += lround(y);\n\
                 s += llround(z); s += ilogb(x); s += signbit(z);\n\
                 return s;\n\
             }",
        )
        .unwrap();
        let callee = |idx: usize| -> String {
            let body = program.funcs()[idx].body();
            let checked::StmtKind::Return(Some(ret)) = body[0].kind() else {
                panic!("expected a return at {idx}");
            };
            let ValExprKind::Call { callee, .. } = ret.kind() else {
                panic!("expected a call at {idx}");
            };
            let Callee::Direct(id, _) = callee else {
                panic!("expected a direct call at {idx}");
            };
            program.info().funcs()[*id].name().to_owned()
        };
        let expected = [
            "sqrtf",
            "sqrt",
            "sqrtl",
            "sqrt",
            "pow",
            "powf",
            "powl",
            "fmaf",
            "fma",
            "fmodf",
            "nexttowardf",
            "ilogbl",
            "modf",
            "modff",
            "csqrt",
            "cabsf",
            "cpow",
            "cprojl",
        ];
        // a complex result returns as an aggregate
        let callee = |idx: usize| -> String {
            let body = program.funcs()[idx].body();
            let checked::StmtKind::ReturnAgg(agg) = body[0].kind() else {
                return callee(idx);
            };
            let checked::AggExprKind::Call { callee, .. } = agg.kind() else {
                panic!("expected a call at {idx}");
            };
            let Callee::Direct(id, _) = callee else {
                panic!("expected a direct call at {idx}");
            };
            program.info().funcs()[*id].name().to_owned()
        };
        for (idx, want) in expected.iter().enumerate() {
            assert_eq!(callee(idx), *want, "function {idx}");
        }
        // signbit normalizes glibc's 0x80 to exactly 1 even for floats
        let body = program.funcs()[expected.len()].body();
        let checked::StmtKind::Return(Some(ret)) = body[0].kind() else {
            panic!("expected a return");
        };
        assert!(matches!(
            ret.kind(),
            ValExprKind::Cmp { pred: IPred::Ne, .. }
        ));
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
    fn floating_operands_balance_to_the_floating_common_type() {
        let program = analyze(
            "int main(void) {
                 float f = 1;
                 long l = 2;
                 f + l;
                 f < 2.0;
                 f != f;
                 -f;
                 l *= 0.5f;
                 switch (3) { case (int)3.9: break; }
                 return 0;
             }",
        )
        .unwrap();
        let body = program.funcs()[0].body();
        let discarded = |idx: usize| {
            let checked::StmtKind::Expr(void_expr) = body[idx].kind() else {
                panic!("expected expr stmt at {idx}");
            };
            let VoidExprKind::Discard(expr) = void_expr.kind() else {
                panic!("expected a discarded value at stmt {idx}");
            };
            expr
        };
        // `long` converts to `float`; the sum is a float `FloatBin`
        let sum = discarded(2);
        assert_eq!(sum.ty(), ScalarTy::Float);
        let ValExprKind::FloatBin { op: FBinOp::Add, rhs, .. } = sum.kind() else {
            panic!("expected fadd");
        };
        assert!(
            matches!(rhs.kind(), ValExprKind::Convert(inner) if inner.ty() == ScalarTy::Int(IntTy::Long))
        );
        // `float < double` compares in double, ordered; `!=` is unordered
        let lt = discarded(3);
        assert_eq!(lt.ty(), ScalarTy::Int(IntTy::Int));
        assert!(
            matches!(lt.kind(), ValExprKind::FloatCmp { pred: FPred::OLt, lhs, .. } if lhs.ty() == ScalarTy::Double)
        );
        assert!(matches!(
            discarded(4).kind(),
            ValExprKind::FloatCmp { pred: FPred::UNe, .. }
        ));
        assert!(matches!(discarded(5).kind(), ValExprKind::FloatNeg(_)));
        // `long *= float` computes in float, typed as the `long` lvalue
        let update = discarded(6);
        assert_eq!(update.ty(), ScalarTy::Int(IntTy::Long));
        assert!(matches!(
            update.kind(),
            ValExprKind::Update {
                op: UpdateOp::Float { op: FBinOp::Mul, comp_ty: ScalarTy::Float, .. },
                ..
            }
        ));
        // `(int)3.9` folds to the case value 3
        let checked::StmtKind::Switch { body: sw, .. } = body[7].kind() else {
            panic!("expected switch");
        };
        let checked::StmtKind::Compound(stmts) = sw.kind() else {
            panic!("expected compound switch body");
        };
        assert!(matches!(
            stmts[0].kind(),
            checked::StmtKind::Label { kind: LabelKind::Case(3), .. }
        ));
    }

    #[test]
    fn a_real_operand_of_a_complex_operation_is_not_converted_to_complex() {
        let program = analyze(
            "int main(void) {
                 float _Complex z = 1;
                 long l = 2;
                 l - z;
                 z * 2.0;
                 z == 0;
                 l += z;
                 return 0;
             }",
        )
        .unwrap();
        let body = program.funcs()[0].body();
        let discarded = |idx: usize| {
            let checked::StmtKind::Expr(void_expr) = body[idx].kind() else {
                panic!("expected expr stmt at {idx}");
            };
            void_expr
        };
        let complex = |idx: usize| {
            let VoidExprKind::DiscardAgg(agg) = discarded(idx).kind() else {
                panic!("expected a discarded complex value at stmt {idx}");
            };
            let AggExprKind::Complex(c) = agg.kind() else {
                panic!("expected a complex operation at stmt {idx}");
            };
            c
        };
        // `long - float _Complex`: the `long` converts to `float` only, and
        // the difference is `float _Complex` (6.3.1.8p1)
        let diff = complex(2);
        assert_eq!(diff.real(), ScalarTy::Float);
        let ComplexKind::Bin { op: FBinOp::Sub, lhs, rhs } = diff.kind() else {
            panic!("expected a complex subtraction");
        };
        assert!(matches!(lhs, ComplexOperand::Real(v) if v.ty() == ScalarTy::Float));
        assert!(rhs.is_complex());
        // `float _Complex * double` computes in `double _Complex`
        let prod = complex(3);
        assert_eq!(prod.real(), ScalarTy::Double);
        let ComplexKind::Bin { op: FBinOp::Mul, lhs, rhs } = prod.kind() else {
            panic!("expected a complex multiplication");
        };
        assert!(matches!(lhs, ComplexOperand::Complex(_)));
        assert!(matches!(rhs, ComplexOperand::Real(v) if v.ty() == ScalarTy::Double));
        // `z == 0` compares in `float _Complex` with a real zero
        let VoidExprKind::Discard(eq) = discarded(4).kind() else {
            panic!("expected a discarded comparison");
        };
        assert!(matches!(
            eq.kind(),
            ValExprKind::ComplexCmp { ne: false, real: ScalarTy::Float, .. }
        ));
        // `long += float _Complex` computes in `float _Complex`, stores a `long`
        let VoidExprKind::Discard(update) = discarded(5).kind() else {
            panic!("expected a discarded update");
        };
        assert_eq!(update.ty(), ScalarTy::Int(IntTy::Long));
        assert!(matches!(
            update.kind(),
            ValExprKind::Update {
                op: UpdateOp::Complex { op: FBinOp::Add, comp: ScalarTy::Float, .. },
                ..
            }
        ));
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
        assert!(
            matches!(p_init.kind(), ValExprKind::Call { callee: Callee::Direct(id, _), .. } if *id == g_id)
        );

        let main_body = program.funcs()[1].body();
        let checked::StmtKind::Decls(q_decl) = main_body[0].kind() else {
            panic!("expected q decl");
        };
        let LocalKind::Scalar { init: Some(q_init), .. } = q_decl[0].kind() else {
            panic!("expected q init");
        };
        assert!(
            matches!(q_init.kind(), ValExprKind::Call { callee: Callee::Direct(id, _), .. } if *id == g_id)
        );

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
        let arr = |n| {
            ValueTy::Scalar(ScalarCType::Ptr(Box::new(CType::Array(
                Box::new(CType::INT),
                n,
            ))))
        };
        let (arr3, arr4) = (arr(Some(3)), arr(Some(4)));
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
            assert!(matches!(expr.kind(), ValExprKind::IntLit(v) if *v == i128::from(val)));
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

    #[test]
    fn func_name_objects_are_lazy_per_function_and_spelling() {
        // a `sizeof`-only use needs the type but emits no string
        let program = analyze("int main(void) { return (int)sizeof(__func__); }").unwrap();
        assert!(
            program
                .info()
                .statics()
                .iter()
                .all(|(_, o)| !o.symbol().starts_with(".Lfunc.")),
            "unevaluated `__func__` must not emit a string"
        );
        // evaluated uses: one object per (function, spelling), distinct
        // from an identical string literal, holding `name\0` read-only
        let program = analyze(
            "const char *h(void) { return __func__; }\n\
             int main(void) { return __func__[0] + __FUNCTION__[0] + \"main\"[0]; }",
        )
        .unwrap();
        let statics = program.info().statics();
        let func_strs: Vec<_> = statics
            .iter()
            .filter(|(_, o)| o.symbol().starts_with(".Lfunc."))
            .collect();
        assert_eq!(func_strs.len(), 3);
        for (_, o) in &func_strs {
            assert!(o.readonly());
            let Some(GlobalInit::Data { chunks, .. }) = o.init() else {
                panic!("expected a byte image");
            };
            assert!(
                chunks == &[DataChunk::Bytes(b"h\0".to_vec())]
                    || chunks == &[DataChunk::Bytes(b"main\0".to_vec())],
                "{chunks:?}"
            );
        }
    }

    #[test]
    fn static_entities_share_ids_finalize_tentatives_and_intern_literals() {
        let program = analyze(
            "int a[]; extern int a[];\n\
             static int s = 2;\n\
             int *p = &s + 1;\n\
             int main(void) { extern int s; static int n; return s + n + \"hi\"[0] + \"hi\"[1]; }",
        )
        .unwrap();
        let statics = program.info().statics();
        let by_symbol = |sym: &str| statics.iter().find(|(_, o)| o.symbol() == sym).unwrap();
        // two declarations of `a`, one entity, tentatively defined as `int[1]`
        assert_eq!(
            statics
                .iter()
                .filter(|(_, o)| o.name() == Some("a"))
                .count(),
            1
        );
        let (_, a) = by_symbol("a");
        assert_eq!(a.layout(), Some(Layout { size: 4, align: 4 }));
        assert_eq!(a.init(), Some(&GlobalInit::Zero));
        // the block-scope `extern` keeps `s` internal; `&s + 1` is a relocation
        let (s_id, s) = by_symbol("s");
        assert_eq!(s.linkage(), Linkage::Internal);
        let (_, p) = by_symbol("p");
        let Some(GlobalInit::Data { relocs, .. }) = p.init() else {
            panic!("expected an address image");
        };
        let target = RelocTarget::Global(s_id);
        assert_eq!(relocs, &[DataReloc { offset: 0, target, addend: 4 }]);
        // a static local gets a private symbol; the literal a read-only array,
        // interned: both occurrences denote the one object
        assert!(statics.iter().any(|(_, o)| o.symbol().starts_with("n.")));
        assert_eq!(
            statics
                .iter()
                .filter(|(_, o)| o.symbol().starts_with(".Lstr."))
                .count(),
            1
        );
        let (_, lit) = statics
            .iter()
            .find(|(_, o)| o.symbol().starts_with(".Lstr."))
            .unwrap();
        assert!(lit.readonly());
        assert_eq!(
            lit.init(),
            Some(&GlobalInit::bytes(b"hi\0".to_vec(), vec![]))
        );
    }

    #[test]
    fn prefixed_string_literals_intern_with_element_alignment() {
        let program = analyze(
            "int main(void) {\n\
                 return (L\"a\" == L\"a\") + (u\"a\" == u\"a\") + (U\"a\" == U\"a\")\n\
                     + (int)(unsigned long)\"\\x61\\0\\0\";\n\
             }",
        )
        .unwrap();
        let lits: Vec<_> = program
            .info()
            .statics()
            .iter()
            .filter(|(_, o)| o.symbol().starts_with(".Lstr."))
            .map(|(_, o)| (o.layout(), o.init()))
            .collect();
        // L"a" (interned once, align 4, 8 bytes), u"a" (interned once, align 2, 4 bytes),
        // U"a" (interned once, align 4, 8 bytes), "\x61\0\0" (align 1, 4 bytes — distinct from u"a"!).
        assert_eq!(lits.len(), 4);
        assert!(lits.contains(&(
            Some(Layout { size: 8, align: 4 }),
            Some(&GlobalInit::bytes(vec![b'a', 0, 0, 0, 0, 0, 0, 0], vec![])),
        )));
        assert!(lits.contains(&(
            Some(Layout { size: 4, align: 2 }),
            Some(&GlobalInit::bytes(vec![b'a', 0, 0, 0], vec![])),
        )));
        assert!(lits.contains(&(
            Some(Layout { size: 4, align: 1 }),
            Some(&GlobalInit::bytes(vec![b'a', 0, 0, 0], vec![])),
        )));
    }

    #[test]
    fn sparse_static_initializers_keep_zero_runs_compact() {
        let program = analyze(
            "const int ro[1024];\n\
             char s[2][4096] = { \"1234\", };\n\
             int holes[64] = { [8] = 1, [48] = 2 };\n\
             int *ptrs[64] = { [16] = &holes[1] };",
        )
        .unwrap();
        let by_sym = |name: &str| {
            program
                .info()
                .statics()
                .iter()
                .find(|(_, o)| o.symbol() == name)
                .unwrap()
                .1
        };
        assert_eq!(by_sym("ro").init(), Some(&GlobalInit::Zero));
        assert_eq!(
            by_sym("s").init(),
            Some(&GlobalInit::Data {
                chunks: vec![DataChunk::Bytes(b"1234".to_vec()), DataChunk::Zero(8188)],
                relocs: vec![],
            })
        );
        assert_eq!(
            by_sym("holes").init(),
            Some(&GlobalInit::Data {
                chunks: vec![
                    DataChunk::Zero(32),
                    DataChunk::Bytes(vec![1]),
                    DataChunk::Zero(159),
                    DataChunk::Bytes(vec![2]),
                    DataChunk::Zero(63),
                ],
                relocs: vec![],
            })
        );
        let Some(GlobalInit::Data { chunks, relocs }) = by_sym("ptrs").init() else {
            panic!("expected sparse pointer image");
        };
        assert_eq!(chunks, &[DataChunk::Zero(512)]);
        assert_eq!(relocs.len(), 1);
        assert_eq!(relocs[0].offset, 128);
        assert_eq!(relocs[0].addend, 4);
    }

    #[test]
    fn pedantic_warnings_cover_all_nine_extensions_and_modes() {
        let warnings_for = |source: &str, mode: LangMode, diag: DiagOptions| -> Vec<String> {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT_PED: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "chellsey-ped-{}-{}.c",
                std::process::id(),
                NEXT_PED.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::write(&path, source).unwrap();
            let sources = SourceManager::new();
            let tokens = Lexer::new(&sources, mode).lex(&path).unwrap();
            std::fs::remove_file(path).unwrap();
            let unit = Parser::new(tokens).parse().unwrap();
            let mut sema = Sema::new(mode).with_diag(diag);
            sema.analyze(unit).unwrap();
            sema.take_warnings()
                .into_iter()
                .map(|w| w.message)
                .collect()
        };

        let c17 = LangMode::new(Std::C17, false);
        let c23 = LangMode::new(Std::C23, false);
        let gnu17 = LangMode::new(Std::C17, true);
        let plain = DiagOptions::default();
        let ped = DiagOptions { pedantic: true, ..plain };

        let cases = [
            ("void f(void *p) { (void)(p + 1); }", "void *", false),
            (
                "int f(void *p, void *q) { return (int)(p - q); }",
                "void *",
                false,
            ),
            (
                "int f(void) { return (int)sizeof(void); }",
                "`sizeof` on `void`",
                false,
            ),
            ("void f(void *p) { (void)p[0]; }", "void *", false),
            (
                "void g(void); void *f(void) { return g; }",
                "function pointer",
                false,
            ),
            (
                "void g(void); int f(void *p) { return p == g; }",
                "function pointer",
                false,
            ),
            (
                "void g(void); void *f(int c, void *p) { return c ? p : g; }",
                "function pointer",
                false,
            ),
            (
                "int f(void) { int a[2] = {}; return a[0]; }",
                "empty initializer",
                true,
            ),
            (
                "int f(void) { L: int x = 1; return x; }",
                "label before a declaration",
                true,
            ),
            (
                "void f(void) { L: }",
                "label at end of compound statement",
                true,
            ),
            (
                "void f(void) { for (static int i = 0; i < 1; i++) {} }",
                "non-`auto`/`register`",
                true,
            ),
            ("int f(int) { return 0; }", "omitting parameter name", true),
            ("int f(...);", "named argument before `...`", true),
        ];
        for (src, want, ok_in_c23) in cases {
            let ws = warnings_for(src, c17, plain);
            assert_eq!(ws.len(), 1, "c17 {src}: {ws:?}");
            assert!(ws[0].contains(want), "{ws:?}");
            assert_eq!(
                warnings_for(src, c23, plain).is_empty(),
                ok_in_c23,
                "c23 {src}"
            );
            assert!(warnings_for(src, gnu17, plain).is_empty(), "gnu17 {src}");
            assert_eq!(
                warnings_for(src, gnu17, ped).len(),
                1,
                "gnu17 -pedantic {src}"
            );
        }
    }

    #[test]
    fn pointer_sign_conversions_and_distinct_comparisons_match_gcc() {
        let warnings_for = |source: &str, mode: LangMode, diag: DiagOptions| -> Vec<Warning> {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT_SIGN: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "chellsey-sign-{}-{}.c",
                std::process::id(),
                NEXT_SIGN.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::write(&path, source).unwrap();
            let sources = SourceManager::new();
            let tokens = Lexer::new(&sources, mode).lex(&path).unwrap();
            std::fs::remove_file(path).unwrap();
            let unit = Parser::new(tokens).parse().unwrap();
            let mut sema = Sema::new(mode).with_diag(diag);
            sema.analyze(unit).unwrap();
            sema.take_warnings()
        };
        let c17 = LangMode::new(Std::C17, false);
        let gnu17 = LangMode::new(Std::C17, true);
        let plain = DiagOptions::default();
        let ped = DiagOptions { pedantic: true, ..plain };

        // Signedness-only conversions (initialization, argument, return,
        // with qualifiers added) are accepted with a pedantic warning.
        let sign_src = "int take(unsigned int *p) { return *p; } \
                        unsigned int *give(int *p) { return p; } \
                        int f(int *p, unsigned char *c) { \
                            unsigned int *q = p; q = give(p); \
                            char *d = c; const int *e = q; \
                            return take(p) + *d + *e; }";
        let ws = warnings_for(sign_src, c17, plain);
        assert_eq!(
            ws.len(),
            5,
            "c17: {}",
            ws.iter()
                .map(|w| w.message.clone())
                .collect::<Vec<_>>()
                .join(" | ")
        );
        assert!(ws.iter().all(|w| w.pedantic && !w.always));
        assert!(
            ws.iter()
                .all(|w| w.message.contains("differ in signedness"))
        );
        assert!(warnings_for(sign_src, gnu17, plain).is_empty());
        assert_eq!(warnings_for(sign_src, gnu17, ped).len(), 5);

        // Comparisons of distinct pointer types are accepted with an
        // always-on warning in every mode; a `void *` equality and a null
        // pointer constant stay silent, as does a qualifier-only difference.
        let distinct_src = "int f(int *p, long *q, unsigned int *u, void *v) { \
                                return (p == q) + (p < u) + (p < v) + (p == v) + (p == 0); }";
        for (mode, diag) in [(c17, plain), (gnu17, plain), (gnu17, ped)] {
            let ws = warnings_for(distinct_src, mode, diag);
            assert_eq!(ws.len(), 3, "{mode:?}: {ws:?}");
            assert!(ws.iter().all(|w| w.always && !w.pedantic));
            assert!(
                ws.iter()
                    .all(|w| w.message.contains("distinct pointer types"))
            );
        }
        let qual_src = "int f(int *p, const int *q) { return (p == q) + (p < q); }";
        assert!(warnings_for(qual_src, c17, plain).is_empty());
        assert!(warnings_for(qual_src, gnu17, plain).is_empty());

        // gcc still rejects sign-mismatched subtraction and conditional
        // arms, otherwise-incompatible assignments (incl. at the second
        // pointer level), and pointer/integer conversions and comparisons.
        for src in [
            "int f(int *p, unsigned int *q) { return (int)(p - q); }",
            "int f(int c, int *p, unsigned int *q) { return *(c ? p : q); }",
            "int f(int c, int *p, long *q) { return *(c ? p : q); }",
            "int f(long *p) { int *q = p; return *q; }",
            "int f(int **p) { unsigned int **q = p; return q != 0; }",
            "int f(_Bool *b) { unsigned char *p = b; return *p; }",
            "enum N { N = -1 }; int f(enum N *e) { unsigned int *p = e; return *p; }",
            "int f(_Atomic int *p) { unsigned int *q = p; return *q; }",
            "int f(int x) { int *p = x; return p != 0; }",
            "int f(int *p) { return p == 1; }",
        ] {
            assert!(analyze(src).is_err(), "accepted: {src}");
        }
    }

    #[test]
    fn member_access_on_atomic_record_is_diagnosed() {
        for src in [
            "struct S { int x; }; int f(_Atomic struct S s) { return s.x; }",
            "struct S { int x; }; int f(_Atomic struct S *p) { return p->x; }",
            "struct S { int x; }; unsigned long f(void) { return __builtin_offsetof(_Atomic struct S, x); }",
        ] {
            let err = analyze(src).unwrap_err().to_string();
            assert!(
                err.contains("cannot access member `x` of atomic type"),
                "unexpected error for `{src}`: {err}"
            );
        }
    }

    #[test]
    fn clear_range_handles_objects_past_2_to_61_bytes() {
        let span = Span { start: 0, end: 0, src: 0 };
        let make = |v| InitValue::Scalar(ValExpr::int_lit(v, IntTy::Int, span.clone()));
        let high = 1u64 << 61;
        let mut stores = vec![(0, make(1)), (high, make(2)), (high + 8, make(3))];
        clear_range(&mut stores, high, 4);
        assert_eq!(stores.len(), 2);
        assert_eq!(stores[0].0, 0);
        assert_eq!(stores[1].0, high + 8);

        let bug_a_size = 1_729_382_256_910_270_464u64 * 4;
        clear_range(&mut stores, 0, bug_a_size);
        assert!(stores.is_empty());
    }

    #[test]
    fn bit_field_placement_handles_bit_offsets_past_u64_max() {
        // Bit offset straddling u64::MAX: byte (2^61 - 1), bit 7, width 2
        // spans bits [2^64 - 1, 2^64 + 1).
        let boundary_byte = (1u64 << 61) - 1;
        let (off, bits) = place_bit_field(
            u128::from(boundary_byte) * 8 + 7,
            2,
            &CType::Int(IntTy::UChar),
            boundary_byte + 2,
        );
        assert_eq!(off, boundary_byte);
        assert_eq!(bits.size, 2);
        assert_eq!(bits.shift, 7);
        assert_eq!(bits.width, 2);

        // Record layout past 2^62 bytes keeps the true bit-field byte offset
        // instead of truncating `start` to `u64`.
        let program = analyze(
            "struct __attribute__((packed)) S {\n\
                 char big[2305843009213693951ULL];\n\
                 char a : 7;\n\
                 char b : 2;\n\
             };\n\
             struct T {\n\
                 char big[1ULL << 62];\n\
                 int bf : 1;\n\
             };\n\
             struct S s;\n\
             struct T t;\n\
             int main(void) { return 0; }",
        )
        .unwrap();
        let statics = program.info().statics();
        let (_, t) = statics.iter().find(|(_, o)| o.symbol() == "t").unwrap();
        assert_eq!(
            t.layout(),
            Some(Layout { size: (1u64 << 62) + 4, align: 4 })
        );
    }
}
