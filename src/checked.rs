//! Checked-program stage boundary between semantic analysis and HIR generation.
//!
//! Enforced by the Rust type system (unrepresentable):
//! - Namespace separation of `DeclId`, `ObjId`, `FuncId`, `LabelId`, `LoopId`,
//!   and `SwitchId`.
//! - `PlaceKind::Local(ObjId)` cannot name a function or prototype-only
//!   parameter (only storage-bearing objects receive an `ObjId`); objects of
//!   static storage duration and string literals are `PlaceKind::Static`
//!   (`GlobalId`), never a frame slot.
//! - `StmtKind::Continue(LoopId)` cannot target a `switch`; `BreakTarget` can
//!   target only a loop or switch.
//! - `ScalarTy` and `ScalarCType` exclude `void`, arrays, and functions
//!   (a function is reached only through a pointer: `FuncAddr`);
//!   `ObjectTy` excludes `void`, functions, and incomplete arrays.
//! - `CheckedFuncTy` parameters are scalars and its return type is `void`
//!   (`None`) or a scalar (`Some`).
//! - Aggregates (`AggExpr`) are a category of their own: they never produce a
//!   scalar value, only the storage holding them.
//! - Value categories (`Place`, `ValExpr`, `VoidExpr`) are distinct types with
//!   explicit reads (`Load`), address-taking (`AddrOf`), and array decay
//!   (`ArrayDecay`, N3220 6.3.2.1).
//! - Invariant-bearing fields stay private behind validating constructors.
//!
//! Enforced by node constructors (runtime assertions at construction):
//! - `Place::deref` requires a pointer operand.
//! - `ValExpr::int_un` requires an integer operand and derives its type from it.
//! - `ValExpr::int_bin` and `ValExpr::int_update` require integer operands,
//!   matching operand types for non-shifts, and operator signedness matching
//!   the computation type.
//! - `ValExpr::cmp` requires matching operand types and predicate signedness
//!   matching the operand signedness.
//! - `ValExpr::float_bin`, `float_cmp`, `float_neg`, and `float_update`
//!   require floating operands of one type (the update's computation type).
//! - `ValExpr::ptr_step`, `ValExpr::ptr_update`, and `ValExpr::ptr_diff`
//!   require pointer/integer operands and a nonnegative element stride.
//!   Only pointer differences require a nonzero stride.
//! - `ValExpr::cond` requires both arms to share one `ScalarTy`.
//! - `LocalDecl::scalar` requires any initializer to match the local's type.
//! - `LocalDecl::array` requires initializer stores to be in-bounds,
//!   element-aligned, and of one scalar element type.
//! - `ProgramInfo::define_static` requires the initializer image to fill the
//!   object's layout exactly.
//! - `Stmt::switch` requires an integer controlling expression.
//!
//! Enforced by sema construction discipline:
//! - Only `sema` calls the `pub(crate)` constructors.
//! - Referenced `ObjId`, `FuncId`, `LabelId`, `LoopId`, and `SwitchId` values
//!   refer to declarations, labels, or enclosing statements in scope.
//! - `Load`, `Assign`, `Update`, and `ArrayDecay` place types match the storage
//!   or pointed-to object type; `Call` arguments and return form match the
//!   callee's `CheckedFuncTy`; `Return` matches the enclosing function's return
//!   type; `case`/`default` labels sit inside a `Switch` with distinct values.

use crate::ast::{CType, Conv, IntTy, Layout, PTRDIFF};
use crate::diagnostic::Span;
use crate::types::{
    AtomicOrder, BitField, DeclId, F80, FBinOp, FPred, FuncId, GlobalId, GlobalInit, IBinOp, IPred,
    IdTable, LabelId, Linkage, LoopId, ObjId, OverflowOp, SwitchId, Type, Visibility,
};

/// A scalar value type that can flow through a checked expression
/// (N3220 6.2.5p21). `void`, arrays, and functions are unrepresentable here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarTy {
    Int(IntTy),
    Ptr,
    Float,
    Double,
    LongDouble,
    // IEC 60559 types distinct from the traditional spellings though
    // sharing their representation (`f32`/`f64`/`f80` below).
    Float32,
    Float64,
    Float32x,
    Float64x,
    Float128,
    Float16,
}

impl ScalarTy {
    pub fn int(self) -> Option<IntTy> {
        match self {
            Self::Int(i) => Some(i),
            Self::Ptr
            | Self::Float
            | Self::Double
            | Self::LongDouble
            | Self::Float32
            | Self::Float64
            | Self::Float32x
            | Self::Float64x
            | Self::Float128
            | Self::Float16 => None,
        }
    }

    pub fn is_float(self) -> bool {
        matches!(
            self,
            Self::Float
                | Self::Double
                | Self::LongDouble
                | Self::Float32
                | Self::Float64
                | Self::Float32x
                | Self::Float64x
                | Self::Float128
                | Self::Float16
        )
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
                64 => Type::I64,
                _ => Type::I128,
            },
            Self::Ptr => Type::Ptr,
            Self::Float | Self::Float32 => Type::F32,
            Self::Double | Self::Float64 | Self::Float32x => Type::F64,
            Self::LongDouble | Self::Float64x => Type::F80,
            Self::Float128 => Type::F128,
            Self::Float16 => Type::F16,
        }
    }

    /// Canonical 64-bit reduction for arithmetic computed at this scalar type.
    pub fn wrap(self) -> Conv {
        match self {
            Self::Int(i) => i.wrap(),
            Self::Ptr
            | Self::Float
            | Self::Double
            | Self::LongDouble
            | Self::Float32
            | Self::Float64
            | Self::Float32x
            | Self::Float64x
            | Self::Float128
            | Self::Float16 => Conv::Keep,
        }
    }

    /// Value conversion between two integer or pointer scalars (N3220
    /// 6.3.1.2, 6.3.1.3, 6.3.2.3). Conversions involving a floating type
    /// (6.3.1.4, 6.3.1.5) are not bit reductions; hir-gen lowers them.
    pub fn conversion(self, to: Self) -> Conv {
        if matches!(to, Self::Int(IntTy::Bool)) {
            return if self == to { Conv::Keep } else { Conv::Test };
        }
        let from_128 = matches!(self, Self::Int(i) if i.bits() == 128);
        let to_128 = matches!(to, Self::Int(i) if i.bits() == 128);
        match (from_128, to_128) {
            (true, true) => {
                return match (self, to) {
                    (Self::Int(f), Self::Int(t)) if t.holds(f) => Conv::Keep,
                    (_, Self::Int(t)) => t.wrap(),
                    _ => Conv::Keep,
                };
            }
            (false, true) => {
                // On x86-64 GCC, casting a 64-bit pointer to 128-bit integer sign-extends it.
                let signed = matches!(self, Self::Ptr) || self.is_signed();
                if let Self::Int(t @ IntTy::BitPrecise { width, signed: to_signed, .. }) = to
                    && !matches!(self, Self::Int(f) if t.holds(f))
                {
                    return Conv::Widen128Mask { src_signed: signed, width, signed: to_signed };
                }
                return Conv::Wrap(if signed {
                    crate::types::CastKind::Sext64To128
                } else {
                    crate::types::CastKind::Zext64To128
                });
            }
            (true, false) => {
                return match to {
                    Self::Ptr => Conv::Trunc64(None),
                    Self::Int(i) => match i.wrap() {
                        Conv::Wrap(k) => Conv::Trunc64(Some(k)),
                        Conv::BitMask { width, signed } => Conv::Trunc64Mask { width, signed },
                        _ => Conv::Trunc64(None),
                    },
                    _ => unreachable!("float conversions have no `Conv`"),
                };
            }
            (false, false) => {}
        }
        let from = match self {
            Self::Int(i) => i,
            Self::Ptr => IntTy::ULong,
            Self::Float
            | Self::Double
            | Self::LongDouble
            | Self::Float32
            | Self::Float64
            | Self::Float32x
            | Self::Float64x
            | Self::Float128
            | Self::Float16 => {
                unreachable!("float conversions have no `Conv`")
            }
        };
        match to {
            Self::Ptr => Conv::Keep,
            Self::Int(to) if to.holds(from) => Conv::Keep,
            Self::Int(IntTy::Bool) => Conv::Test,
            Self::Int(to) => to.wrap(),
            Self::Float
            | Self::Double
            | Self::LongDouble
            | Self::Float32
            | Self::Float64
            | Self::Float32x
            | Self::Float64x
            | Self::Float128
            | Self::Float16 => {
                unreachable!("float conversions have no `Conv`")
            }
        }
    }
}

/// A validated C scalar type (N3220 6.2.5p21) retaining pointer pointee types
/// for C compatibility and composite-type rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScalarCType {
    Int(IntTy),
    Ptr(Box<CType>),
    Float,
    Double,
    LongDouble,
    Float32,
    Float64,
    Float32x,
    Float64x,
    Float128,
    Float16,
}

impl ScalarCType {
    pub fn scalar_ty(&self) -> ScalarTy {
        match self {
            Self::Int(i) => ScalarTy::Int(*i),
            Self::Ptr(_) => ScalarTy::Ptr,
            Self::Float => ScalarTy::Float,
            Self::Double => ScalarTy::Double,
            Self::LongDouble => ScalarTy::LongDouble,
            Self::Float32 => ScalarTy::Float32,
            Self::Float64 => ScalarTy::Float64,
            Self::Float32x => ScalarTy::Float32x,
            Self::Float64x => ScalarTy::Float64x,
            Self::Float128 => ScalarTy::Float128,
            Self::Float16 => ScalarTy::Float16,
        }
    }

    pub fn is_void_ptr(&self) -> bool {
        matches!(self, Self::Ptr(inner) if **inner == CType::Void)
    }

    pub fn to_ctype(&self) -> CType {
        match self {
            Self::Int(i) => CType::Int(*i),
            Self::Ptr(inner) => CType::Ptr(inner.clone()),
            Self::Float => CType::Float,
            Self::Double => CType::Double,
            Self::LongDouble => CType::LongDouble,
            Self::Float32 => CType::Float32,
            Self::Float64 => CType::Float64,
            Self::Float32x => CType::Float32x,
            Self::Float64x => CType::Float64x,
            Self::Float128 => CType::Float128,
            Self::Float16 => CType::Float16,
        }
    }

    pub fn into_ctype(self) -> CType {
        match self {
            Self::Int(i) => CType::Int(i),
            Self::Ptr(inner) => CType::Ptr(inner),
            Self::Float => CType::Float,
            Self::Double => CType::Double,
            Self::LongDouble => CType::LongDouble,
            Self::Float32 => CType::Float32,
            Self::Float64 => CType::Float64,
            Self::Float32x => CType::Float32x,
            Self::Float64x => CType::Float64x,
            Self::Float128 => CType::Float128,
            Self::Float16 => CType::Float16,
        }
    }

    pub fn composite(&self, other: &Self) -> Option<Self> {
        match (self, other) {
            (Self::Int(a), Self::Int(b)) if a == b => Some(Self::Int(*a)),
            (Self::Ptr(a), Self::Ptr(b)) => Some(Self::Ptr(Box::new(a.composite(b)?))),
            (Self::Float, Self::Float) => Some(Self::Float),
            (Self::Double, Self::Double) => Some(Self::Double),
            (Self::LongDouble, Self::LongDouble) => Some(Self::LongDouble),
            (Self::Float32, Self::Float32) => Some(Self::Float32),
            (Self::Float64, Self::Float64) => Some(Self::Float64),
            (Self::Float32x, Self::Float32x) => Some(Self::Float32x),
            (Self::Float64x, Self::Float64x) => Some(Self::Float64x),
            (Self::Float128, Self::Float128) => Some(Self::Float128),
            (Self::Float16, Self::Float16) => Some(Self::Float16),
            _ => None,
        }
    }
}

/// A validated complete object type (N3220 6.2.5): either a supported scalar
/// or a known-bound array carrying its pre-validated layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectTy {
    Scalar(ScalarCType),
    Array { elem: Box<CType>, len: u64, layout: Layout },
    // a GNU vector object: `count` elements of `elem`, stored as its
    // bytes (like an array of them) with the vector's layout
    Vector { elem: Box<CType>, count: u64, layout: Layout },
    // a complete structure or union (N3220 6.7.3.2), or a complex object,
    // which is stored like an array of its two parts
    Record { ty: CType, layout: Layout },
    // an array whose size is known only at run time (a variable length
    // array, or an array of them): storage the declaration allocates
    RuntimeArray(CType),
}

impl ObjectTy {
    pub fn to_ctype(&self) -> CType {
        match self {
            Self::Scalar(s) => s.to_ctype(),
            Self::Array { elem, len, .. } => CType::Array(elem.clone(), Some(*len)),
            Self::Vector { elem, layout, .. } => CType::Vector(elem.clone(), layout.size),
            Self::Record { ty, .. } | Self::RuntimeArray(ty) => ty.clone(),
        }
    }
}

/// A type passed to or returned from a function: a real scalar, or a
/// structure, union (N3220 6.5.3.3p4) or complex value, which travel in
/// storage like aggregates and are classified by `Record`'s type at the
/// ABI. A function may be declared
/// with a record type that is still incomplete (6.7.6.3p12); it is
/// complete wherever the function is defined or called (6.9.1p7,
/// 6.5.2.2p1), and its layout is read there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueTy {
    Scalar(ScalarCType),
    Record(CType),
}

impl ValueTy {
    // The layout of a record value: `None` while the record is incomplete.
    pub fn record_layout(&self) -> Option<Layout> {
        match self {
            Self::Record(ty) => ty.layout(),
            Self::Scalar(_) => None,
        }
    }

    pub fn composite(&self, other: &Self) -> Option<Self> {
        match (self, other) {
            (Self::Scalar(a), Self::Scalar(b)) => Some(Self::Scalar(a.composite(b)?)),
            (Self::Record(a), Self::Record(b)) if a.compatible(b) => Some(self.clone()),
            _ => None,
        }
    }
}

/// A validated function signature with adjusted parameter types
/// (N3220 6.7.6.3p7) and optional return type (`None` for `void`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedFuncTy {
    ret: Option<ValueTy>,
    params: Vec<ValueTy>,
    varargs: bool,
}

impl CheckedFuncTy {
    pub(crate) fn new(ret: Option<ValueTy>, params: Vec<ValueTy>, varargs: bool) -> Self {
        Self { ret, params, varargs }
    }

    pub fn ret(&self) -> Option<&ValueTy> {
        self.ret.as_ref()
    }

    pub fn params(&self) -> &[ValueTy] {
        &self.params
    }

    pub fn varargs(&self) -> bool {
        self.varargs
    }

    pub fn composite(&self, other: &Self) -> Option<Self> {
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

// Accumulated over declarations carrying the inline specifier. GCC
// checks attribute agreement even when GNU semantics are the default.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InlineDecl {
    pub gnu_attr: bool,
    pub gnu_semantics: bool,
    pub without_extern: bool,
}

/// A function entity with linkage (N3220 6.2.2p5, 6.2.7p4), indexed by `FuncId`.
/// Compatible redeclarations across the translation unit denote one entity
/// whose `ty` is the composite of the declarations seen so far.
// A `format(archetype, fmt_param, first_vararg)` attribute (1-based
// parameter numbers; `first_vararg == 0` for a non-variadic format
// function whose conversions consume no `...` arguments).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FmtArchetype {
    Printf,
    Scanf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatAttr {
    pub kind: FmtArchetype,
    pub fmt_param: u32,
    pub first_vararg: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccessMode {
    ReadOnly,
    ReadWrite,
    WriteOnly,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AccessAttr {
    pub mode: AccessMode,
    pub pointer: usize,
    pub size: Option<usize>,
}

#[derive(Debug)]
pub struct FuncSig {
    decl: DeclId,
    pub(crate) nested_parent: Option<FuncId>,
    pub(crate) nested_addr_taken: bool,
    name: String,
    pub(crate) asm_label: Option<String>,
    ty: CheckedFuncTy,
    linkage: Linkage,
    defined: bool,
    // the definition carried `inline` (6.7.4p6)
    inline_definition: bool,
    pub(crate) inline_decl: Option<InlineDecl>,
    // some file-scope declaration lacked `inline` or carried `extern`
    // (6.7.4p7), so the definition is an external definition
    external_decl: bool,
    // any declaration carried GNU `weak`: the entity's symbol is STB_WEAK
    weak: bool,
    // ELF symbol visibility and whether it came from an explicit attribute or
    // `#pragma GCC visibility push(...)` (as opposed to `-fvisibility=...`)
    visibility: Visibility,
    pub(crate) emission: crate::types::EmissionAttrs,
    visibility_explicit: bool,
    pub(crate) returns_twice: bool,
    // GNU `always_inline` / `noinline` from any declaration (sticky, like
    // `weak`); the inliner reads them through HIR's FuncDecl
    pub(crate) always_inline: bool,
    pub(crate) no_inline: bool,
    // `alloc_align(pos)` from any declaration (sticky): the returned
    // pointer is aligned to param `pos`'s value. Recorded by sema;
    // no codegen consumes alignment facts today (the backend emits no
    // alignment-assuming accesses), so it is accepted and validated
    // but otherwise only promised.
    pub(crate) alloc_align: Option<u32>,
    // Zero-based parameters that supply the allocation size or its factors.
    pub(crate) alloc_size: Option<(usize, Option<usize>)>,
    // `deprecated` from any declaration: `Some(None)` with no message,
    // `Some(Some(msg))` with one; uses warn (sema).
    pub(crate) deprecated: Option<Option<String>>,
    // `error("msg")` / `warning("msg")` from any declaration (sticky):
    // a surviving call is an error/warning respectively (sema).
    pub(crate) error_attr: Option<String>,
    pub(crate) warning_attr: Option<String>,
    // `nonnull` from any declaration (sticky union): either every
    // parameter (`nonnull_all`) or the listed 1-based parameters.
    pub(crate) nonnull_all: bool,
    pub(crate) nonnull_params: crate::types::FxHashSet<u32>,
    // `format(kind, fmt, first)` / `format_arg(n)` from any declaration.
    pub(crate) format_attr: Option<FormatAttr>,
    pub(crate) sentinel: Option<u64>,
    pub(crate) access: Vec<AccessAttr>,
    pub(crate) deallocators: Vec<(String, usize)>,
    // `nodiscard` / `warn_unused_result` from any declaration: the
    // attribute name and optional `[[nodiscard("reason")]]` message,
    // for the discarded-call warning (sema).
    pub(crate) nodiscard: Option<(&'static str, Option<String>)>,
    pub(crate) format_arg_params: crate::types::FxHashSet<u32>,
    span: Span,
}

impl FuncSig {
    pub fn linkage(&self) -> Linkage {
        self.linkage
    }

    pub fn decl(&self) -> DeclId {
        self.decl
    }

    pub fn span(&self) -> &Span {
        &self.span
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn symbol(&self) -> &str {
        self.asm_label.as_deref().unwrap_or(&self.name)
    }

    pub fn ty(&self) -> &CheckedFuncTy {
        &self.ty
    }

    pub fn defined(&self) -> bool {
        self.defined
    }

    pub fn deprecated(&self) -> Option<&Option<String>> {
        self.deprecated.as_ref()
    }

    pub fn error_attr(&self) -> Option<&str> {
        self.error_attr.as_deref()
    }

    pub fn warning_attr(&self) -> Option<&str> {
        self.warning_attr.as_deref()
    }

    pub(crate) fn set_ty(&mut self, ty: CheckedFuncTy) {
        self.ty = ty;
    }

    pub(crate) fn mark_defined(&mut self, inline: bool) {
        self.defined = true;
        self.inline_definition = inline;
    }

    pub(crate) fn note_external_decl(&mut self) {
        self.external_decl = true;
    }

    pub(crate) fn mark_weak(&mut self) {
        self.weak = true;
    }

    pub fn weak(&self) -> bool {
        self.weak || (self.emission.weakref && self.emission.alias.is_some())
    }

    pub fn visibility(&self) -> Visibility {
        self.visibility
    }

    pub(crate) fn visibility_explicit(&self) -> bool {
        self.visibility_explicit
    }

    pub(crate) fn set_visibility(&mut self, visibility: Visibility, explicit: bool) {
        self.visibility = visibility;
        self.visibility_explicit = explicit;
    }

    // ISO requires all file-scope declarations to be inline without
    // extern (6.7.4p7). GNU requires extern on the inline declarations
    // and allows ordinary prototypes alongside them.
    pub fn inline_kind(&self) -> crate::types::InlineKind {
        use crate::types::InlineKind;
        let Some(decl) = self.inline_decl else {
            return InlineKind::None;
        };
        if !self.defined {
            return InlineKind::None;
        }
        if self.linkage == Linkage::Internal {
            return InlineKind::Static;
        }
        let external = if decl.gnu_semantics {
            decl.without_extern
        } else {
            self.external_decl
        };
        if self.inline_definition && !external {
            InlineKind::InlineOnly
        } else {
            InlineKind::ExternalDefinition
        }
    }
}

/// Category of an ordinary-namespace declaration (N3220 6.2.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclKind {
    Func(FuncId),
    Obj(ObjId),
    Static(GlobalId),
    ProtoParam { ty: ObjectTy },
}

/// One ordinary-namespace declaration (N3220 6.2.3), indexed by `DeclId`.
#[derive(Debug)]
pub struct DeclInfo {
    name: Option<String>,
    kind: DeclKind,
    span: Span,
}

impl DeclInfo {
    pub fn kind(&self) -> &DeclKind {
        &self.kind
    }
}

/// Storage category of a checked object (defined parameter or local variable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjKind {
    Param { func: FuncId, index: usize },
    Local { func: FuncId },
}

/// One storage-bearing object, indexed by `ObjId`.
#[derive(Debug)]
pub struct ObjInfo {
    decl: DeclId,
    name: Option<String>,
    kind: ObjKind,
    ty: ObjectTy,
    span: Span,
    pub(crate) captured: bool,
}

impl ObjInfo {
    pub(crate) fn owner(&self) -> FuncId {
        match self.kind {
            ObjKind::Param { func, .. } | ObjKind::Local { func } => func,
        }
    }

    pub fn decl(&self) -> DeclId {
        self.decl
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn kind(&self) -> ObjKind {
        self.kind
    }

    pub fn ty(&self) -> &ObjectTy {
        &self.ty
    }

    pub fn span(&self) -> &Span {
        &self.span
    }
}

/// A function-scoped `goto` label (N3220 6.2.1p3, 6.2.3), indexed by `LabelId`.
#[derive(Debug)]
pub struct LabelInfo {
    name: String,
    func: FuncId,
    span: Span,
    // the variable length array objects live at the label, outermost
    // first: a `goto` from where more are live leaves the rest's scopes
    vlas: Vec<ObjId>,
    // block-scope objects with `cleanup` live at the label, outermost first
    cleanups: Vec<ObjId>,
    addr_taken: bool,
}

impl LabelInfo {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn vlas(&self) -> &[ObjId] {
        &self.vlas
    }

    pub fn cleanups(&self) -> &[ObjId] {
        &self.cleanups
    }

    pub fn addr_taken(&self) -> bool {
        self.addr_taken
    }

    pub fn func(&self) -> FuncId {
        self.func
    }

    pub fn span(&self) -> &Span {
        &self.span
    }
}

/// One object of static storage duration (N3220 6.2.4p3), indexed by
/// `GlobalId`: a file-scope or block-scope `static`/`extern` object entity —
/// compatible redeclarations share one, as functions do (6.2.7p2) — or a
/// string literal's array (6.4.5p6). `init: None` is an object declared but
/// not defined in this translation unit, whose layout may be unknown
/// (`extern int a[];`); a defined object's `init` is its full byte image.
#[derive(Debug)]
pub struct StaticObj {
    name: Option<String>,
    symbol: String,
    linkage: Linkage,
    layout: Option<Layout>,
    // the object's top-level type is an array (its storage, unlike its
    // type layout, then gets the psABI 16-byte variable alignment)
    array: bool,
    pub(crate) explicit_align: bool,
    readonly: bool,
    string_literal: bool,
    thread_local: bool,
    // any declaration carried GNU `weak`: the entity's symbol is STB_WEAK
    weak: bool,
    visibility: Visibility,
    pub(crate) emission: crate::types::EmissionAttrs,
    visibility_explicit: bool,
    init: Option<GlobalInit>,
    span: Span,
}

impl StaticObj {
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn symbol(&self) -> &str {
        &self.symbol
    }

    pub fn linkage(&self) -> Linkage {
        self.linkage
    }

    pub fn layout(&self) -> Option<Layout> {
        self.layout
    }

    pub fn is_array(&self) -> bool {
        self.array
    }

    pub fn readonly(&self) -> bool {
        self.readonly
    }

    pub(crate) fn mark_string_literal(&mut self) {
        self.string_literal = true;
    }

    pub(crate) fn is_string_literal(&self) -> bool {
        self.string_literal
    }

    pub fn thread_local(&self) -> bool {
        self.thread_local
    }

    pub fn weak(&self) -> bool {
        self.weak || (self.emission.weakref && self.emission.alias.is_some())
    }

    pub fn visibility(&self) -> Visibility {
        self.visibility
    }

    pub(crate) fn visibility_explicit(&self) -> bool {
        self.visibility_explicit
    }

    pub(crate) fn set_visibility(&mut self, visibility: Visibility, explicit: bool) {
        self.visibility = visibility;
        self.visibility_explicit = explicit;
    }

    pub fn init(&self) -> Option<&GlobalInit> {
        self.init.as_ref()
    }

    pub(crate) fn take_init(&mut self) -> Option<GlobalInit> {
        self.init.take()
    }

    pub fn span(&self) -> &Span {
        &self.span
    }
}

/// Resolved symbol tables owned by a checked `Program`.
#[derive(Debug, Default)]
pub struct ProgramInfo {
    decls: IdTable<DeclId, DeclInfo>,
    objs: IdTable<ObjId, ObjInfo>,
    funcs: IdTable<FuncId, FuncSig>,
    labels: IdTable<LabelId, LabelInfo>,
    statics: IdTable<GlobalId, StaticObj>,
}

impl ProgramInfo {
    pub fn decls(&self) -> &IdTable<DeclId, DeclInfo> {
        &self.decls
    }

    pub fn objs(&self) -> &IdTable<ObjId, ObjInfo> {
        &self.objs
    }

    pub fn funcs(&self) -> &IdTable<FuncId, FuncSig> {
        &self.funcs
    }

    pub fn labels(&self) -> &IdTable<LabelId, LabelInfo> {
        &self.labels
    }

    pub fn statics(&self) -> &IdTable<GlobalId, StaticObj> {
        &self.statics
    }

    pub(crate) fn statics_mut(&mut self) -> &mut IdTable<GlobalId, StaticObj> {
        &mut self.statics
    }

    pub(crate) fn insert_func(
        &mut self,
        name: String,
        ty: CheckedFuncTy,
        linkage: Linkage,
        defined: bool,
        inline_definition: bool,
        external_decl: bool,
        weak: bool,
        span: Span,
    ) -> (DeclId, FuncId) {
        let func_id = self.funcs.next_id();
        let decl_id = self.decls.push(DeclInfo {
            name: Some(name.clone()),
            kind: DeclKind::Func(func_id),
            span: span.clone(),
        });
        let pushed = self.funcs.push(FuncSig {
            decl: decl_id,
            nested_parent: None,
            nested_addr_taken: false,
            name,
            asm_label: None,
            ty,
            linkage,
            defined,
            inline_definition,
            inline_decl: None,
            external_decl,
            weak,
            visibility: Visibility::Default,
            emission: Default::default(),
            visibility_explicit: false,
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            alloc_align: None,
            alloc_size: None,
            deprecated: None,
            error_attr: None,
            warning_attr: None,
            nonnull_all: false,
            nonnull_params: Default::default(),
            format_attr: None,
            sentinel: None,
            access: Vec::new(),
            deallocators: Vec::new(),
            nodiscard: None,
            format_arg_params: Default::default(),
            span,
        });
        debug_assert_eq!(pushed, func_id);
        (decl_id, func_id)
    }

    /// A new static-storage entity, not yet defined. String literals and
    /// block-scope statics are unnamed in the ordinary name space but still
    /// get a (TU-unique, never C-spellable) `symbol`.
    pub(crate) fn insert_static(
        &mut self,
        name: Option<String>,
        symbol: String,
        linkage: Linkage,
        readonly: bool,
        thread_local: bool,
        weak: bool,
        span: Span,
    ) -> GlobalId {
        let id = self.statics.next_id();
        self.decls.push(DeclInfo {
            name: name.clone(),
            kind: DeclKind::Static(id),
            span: span.clone(),
        });
        let pushed = self.statics.push(StaticObj {
            name,
            symbol,
            linkage,
            layout: None,
            array: false,
            explicit_align: false,
            readonly,
            string_literal: false,
            thread_local,
            weak,
            visibility: Visibility::Default,
            emission: Default::default(),
            visibility_explicit: false,
            init: None,
            span,
        });
        debug_assert_eq!(pushed, id);
        id
    }

    pub(crate) fn mark_static_weak(&mut self, id: GlobalId) {
        self.statics[id].weak = true;
    }

    pub(crate) fn static_mut(&mut self, id: GlobalId) -> &mut StaticObj {
        &mut self.statics[id]
    }

    pub(crate) fn rename_static(&mut self, id: GlobalId, symbol: String) {
        self.statics[id].symbol = symbol;
    }

    /// Record the entity's (composite) layout as far as it is known, and
    /// whether its top-level type is an array.
    pub(crate) fn set_static_layout(&mut self, id: GlobalId, layout: Option<Layout>, array: bool) {
        self.statics[id].layout = layout;
        self.statics[id].array = array;
    }

    /// Define the entity with its initializer image (N3220 6.9.2).
    pub(crate) fn define_static(&mut self, id: GlobalId, init: GlobalInit) {
        let obj = &mut self.statics[id];
        let size = obj
            .layout
            .expect("a defined static object has a complete type")
            .size;
        if let GlobalInit::Data { chunks, .. } = &init {
            let len: u64 = chunks.iter().map(|c| c.len() as u64).sum();
            assert_eq!(len, size, "static initializer image must fill the object");
        }
        obj.init = Some(init);
    }

    pub(crate) fn func_mut(&mut self, id: FuncId) -> &mut FuncSig {
        &mut self.funcs[id]
    }

    pub(crate) fn capture(&mut self, obj: ObjId) {
        self.objs[obj].captured = true;
    }

    pub(crate) fn insert_proto_param(
        &mut self,
        name: Option<String>,
        ty: ObjectTy,
        span: Span,
    ) -> DeclId {
        self.decls
            .push(DeclInfo { name, kind: DeclKind::ProtoParam { ty }, span })
    }

    /// Rewrite a prototype parameter's object type: a K&R definition
    /// that composes with an earlier prototype receives that
    /// prototype's parameter types as its arrivals, not the promoted
    /// forms its own header would suggest.
    pub(crate) fn set_proto_param_ty(&mut self, decl: DeclId, ty: ObjectTy) {
        let DeclKind::ProtoParam { ty: slot } = &mut self.decls[decl].kind else {
            panic!("set_proto_param_ty requires a prototype parameter declaration");
        };
        *slot = ty;
    }

    /// Promote a prototype parameter declaration into a storage-bearing
    /// function-definition parameter (N3220 6.2.1p4, 6.9.2p6).
    pub(crate) fn promote_param(&mut self, decl: DeclId, func: FuncId, index: usize) -> ObjId {
        let info = &mut self.decls[decl];
        let DeclKind::ProtoParam { ty } = &info.kind else {
            panic!("promote_param requires a prototype parameter declaration");
        };
        let obj = self.objs.push(ObjInfo {
            decl,
            name: info.name.clone(),
            kind: ObjKind::Param { func, index },
            ty: ty.clone(),
            span: info.span.clone(),
            captured: false,
        });
        info.kind = DeclKind::Obj(obj);
        obj
    }

    pub(crate) fn insert_local(
        &mut self,
        func: FuncId,
        name: String,
        ty: ObjectTy,
        span: Span,
    ) -> ObjId {
        let obj = self.objs.next_id();
        let decl = self.decls.push(DeclInfo {
            name: Some(name.clone()),
            kind: DeclKind::Obj(obj),
            span: span.clone(),
        });
        let pushed = self.objs.push(ObjInfo {
            decl,
            name: Some(name),
            kind: ObjKind::Local { func },
            ty,
            span,
            captured: false,
        });
        debug_assert_eq!(pushed, obj);
        obj
    }

    // Complete a local array whose bound its own initializer determined
    // after the name entered scope (6.2.1p7, 6.7.10p25).
    pub(crate) fn complete_local(&mut self, obj: ObjId, ty: ObjectTy) {
        self.objs[obj].ty = ty;
    }

    pub(crate) fn insert_label(&mut self, name: String, func: FuncId, span: Span) -> LabelId {
        self.labels.push(LabelInfo {
            name,
            func,
            span,
            vlas: Vec::new(),
            cleanups: Vec::new(),
            addr_taken: false,
        })
    }

    pub(crate) fn set_label_vlas(&mut self, label: LabelId, vlas: Vec<ObjId>) {
        self.labels[label].vlas = vlas;
    }

    pub(crate) fn set_label_cleanups(&mut self, label: LabelId, cleanups: Vec<ObjId>) {
        self.labels[label].cleanups = cleanups;
    }

    pub(crate) fn mark_label_addr_taken(&mut self, label: LabelId) {
        self.labels[label].addr_taken = true;
    }
}

/// Output of semantic analysis and sole input to HIR generation.
#[derive(Debug)]
pub struct Program {
    info: ProgramInfo,
    funcs: Vec<Function>,
    file_asm: Vec<crate::types::FileAsm>,
}

impl Program {
    pub(crate) fn new(
        info: ProgramInfo,
        funcs: Vec<Function>,
        file_asm: Vec<crate::types::FileAsm>,
    ) -> Self {
        Self { info, funcs, file_asm }
    }

    pub fn info(&self) -> &ProgramInfo {
        &self.info
    }

    pub(crate) fn info_mut(&mut self) -> &mut ProgramInfo {
        &mut self.info
    }

    pub fn funcs(&self) -> &[Function] {
        &self.funcs
    }

    pub fn file_asm(&self) -> &[crate::types::FileAsm] {
        &self.file_asm
    }
}

/// One defined function body with resolved parameter storage.
#[derive(Debug)]
pub struct Function {
    id: FuncId,
    params: Vec<Param>,
    body: Vec<Stmt>,
    pub(crate) body_span: Span,
}

impl Function {
    pub(crate) fn new(id: FuncId, params: Vec<Param>, body: Vec<Stmt>, body_span: Span) -> Self {
        Self { id, params, body, body_span }
    }

    pub fn id(&self) -> FuncId {
        self.id
    }

    pub fn params(&self) -> &[Param] {
        &self.params
    }

    pub fn body(&self) -> &[Stmt] {
        &self.body
    }
}

/// One defined function parameter after parameter adjustment (N3220 6.7.6.3p7).
#[derive(Debug)]
pub struct Param {
    obj: ObjId,
    pub(crate) ty: ParamTy,
    pub(crate) volatile: bool,
}

/// A defined parameter's storage: a scalar, or a structure or union.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamTy {
    Scalar(ScalarTy),
    Record(Layout),
}

impl Param {
    pub(crate) fn new(obj: ObjId, ty: ParamTy, volatile: bool) -> Self {
        Self { obj, ty, volatile }
    }

    pub fn obj(&self) -> ObjId {
        self.obj
    }
}

/// Storage shape of a checked local declaration (N3220 6.2.5): scalar with
/// optional converted initializer, or complete array with resolved layout and
/// optional flattened initializer.
#[derive(Debug, Clone)]
pub enum LocalKind {
    Scalar { ty: ScalarTy, init: Option<ValExpr> },
    Array { layout: Layout, init: Option<ArrayInit> },
    Record { layout: Layout, init: Option<ArrayInit> },
    // a variable length array object (6.7.6.2p4): `size` (a `size_t`) is
    // its byte size, computed from bounds already evaluated. An empty
    // initializer zeroes that storage (6.7.10p4).
    Vla { size: ValExpr, align: u64, zero_init: bool },
}

/// A brace initializer of an array or structure/union flattened to stores
/// (N3220 6.7.10): `(byte offset, value)` in initializer-list order, each
/// value evaluated exactly once; a later store over the same bytes overrides
/// an earlier one (6.7.10p20). `zero_fill` is set when some byte has no
/// store, all of which are then implicitly zero (6.7.10p22).
#[derive(Debug, Clone)]
pub struct ArrayInit {
    stores: Vec<(u64, InitValue)>,
    zero_fill: bool,
}

impl ArrayInit {
    /// Validate in-bounds stores over an object of `size` bytes.
    pub(crate) fn new(stores: Vec<(u64, InitValue)>, size: u64) -> Self {
        let total_bits = u128::from(size) * 8;
        let mut ranges: Vec<(u128, u128)> = stores
            .iter()
            .map(|(offset, value)| value.bit_range(*offset))
            .collect();
        assert!(
            ranges.iter().all(|&(_, end)| end <= total_bits),
            "initializer stores must lie within the object"
        );
        ranges.sort_unstable();
        let mut covered = 0u128;
        let mut reach = 0u128;
        for (start, end) in ranges {
            covered += end.saturating_sub(start.max(reach));
            reach = reach.max(end);
        }
        Self { stores, zero_fill: covered < total_bits }
    }

    pub fn stores(&self) -> &[(u64, InitValue)] {
        &self.stores
    }

    pub fn zero_fill(&self) -> bool {
        self.zero_fill
    }
}

/// One store of a flattened initializer: a converted scalar, a copy of a
/// structure or union value (6.7.10p13), or a bit-field's value (of its
/// declared type) into its access unit.
#[derive(Debug, Clone)]
pub enum InitValue {
    Scalar(ValExpr),
    Agg(AggExpr),
    Bits(ValExpr, BitField),
}

impl InitValue {
    /// The bits `[start, end)` of the object the store writes when made at
    /// byte `offset`.
    pub fn bit_range(&self, offset: u64) -> (u128, u128) {
        let start = u128::from(offset) * 8;
        let (start, len) = match self {
            Self::Scalar(v) => (start, u128::from(v.ty().machine_ty().size() as u64) * 8),
            Self::Agg(a) => (start, u128::from(a.layout().size) * 8),
            Self::Bits(_, bits) => (start + u128::from(bits.shift), u128::from(bits.width)),
        };
        (start, start + len)
    }
}

#[derive(Debug, Clone)]
pub struct Cleanup {
    pub func: FuncId,
    pub sig: CheckedFuncTy,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct LocalDecl {
    obj: ObjId,
    kind: LocalKind,
    align: Option<u64>,
    cleanup: Option<Cleanup>,
    pub(crate) volatile: bool,
    pub(crate) span: Span,
}

impl LocalDecl {
    pub(crate) fn scalar(obj: ObjId, ty: ScalarTy, init: Option<ValExpr>, span: Span) -> Self {
        if let Some(ref expr) = init {
            assert_eq!(expr.ty(), ty, "local initializer must match scalar type");
        }
        Self {
            obj,
            kind: LocalKind::Scalar { ty, init },
            align: None,
            cleanup: None,
            volatile: false,
            span,
        }
    }

    /// An array local; `init` holds element stores whose values all have the
    /// array's scalar element type, at in-bounds element-aligned offsets.
    pub(crate) fn array(
        obj: ObjId,
        layout: Layout,
        init: Option<Vec<(u64, InitValue)>>,
        span: Span,
    ) -> Self {
        let init = init.map(|stores| ArrayInit::new(stores, layout.size));
        Self {
            obj,
            kind: LocalKind::Array { layout, init },
            align: None,
            cleanup: None,
            volatile: false,
            span,
        }
    }

    // A structure or union, initialized by a brace list's stores, or by a
    // value of its own type as one whole-object store at offset 0.
    pub(crate) fn record(
        obj: ObjId,
        layout: Layout,
        init: Option<Vec<(u64, InitValue)>>,
        span: Span,
    ) -> Self {
        let init = init.map(|stores| ArrayInit::new(stores, layout.size));
        Self {
            obj,
            kind: LocalKind::Record { layout, init },
            align: None,
            cleanup: None,
            volatile: false,
            span,
        }
    }

    pub(crate) fn vla(obj: ObjId, size: ValExpr, align: u64, zero_init: bool, span: Span) -> Self {
        assert_eq!(size.ty(), ScalarTy::Int(IntTy::ULong), "VLA size type");
        Self {
            obj,
            kind: LocalKind::Vla { size, align, zero_init },
            align: None,
            cleanup: None,
            volatile: false,
            span,
        }
    }

    pub(crate) fn with_align(mut self, align: Option<u64>) -> Self {
        self.align = align;
        self
    }

    pub(crate) fn with_cleanup(mut self, cleanup: Option<Cleanup>) -> Self {
        self.cleanup = cleanup;
        self
    }

    pub(crate) fn with_volatile(mut self, volatile: bool) -> Self {
        self.volatile = volatile;
        self
    }

    pub fn obj(&self) -> ObjId {
        self.obj
    }

    pub fn kind(&self) -> &LocalKind {
        &self.kind
    }

    pub fn align(&self) -> Option<u64> {
        self.align
    }

    pub fn cleanup(&self) -> Option<&Cleanup> {
        self.cleanup.as_ref()
    }
}

/// Resolved enclosing target of a `break` statement (N3220 6.8.6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BreakTarget {
    Loop(LoopId),
    Switch(SwitchId),
}

/// The init clause of a `for` statement (N3220 6.8.5.3).
#[derive(Debug, Clone)]
pub enum ForInit {
    Decls(Vec<LocalDecl>),
    Expr(VoidExpr),
}

/// A resolved statement label: named `goto` target, folded `case` value
/// converted to the switch's promoted type (N3220 6.8.4.2p5), or `default`.
#[derive(Debug, Clone)]
pub enum LabelKind {
    Named(LabelId),
    Case(i128),
    CaseRange(i128, i128),
    Default,
}

#[derive(Debug, Clone)]
pub struct Stmt {
    kind: StmtKind,
    pub(crate) span: Span,
}

impl Stmt {
    pub(crate) fn compound(stmts: Vec<Stmt>, span: Span) -> Self {
        Self { kind: StmtKind::Compound(stmts), span }
    }

    pub(crate) fn fenv_access(enabled: bool, span: Span) -> Self {
        Self { kind: StmtKind::FenvAccess(enabled), span }
    }

    pub(crate) fn decls(decls: Vec<LocalDecl>, span: Span) -> Self {
        Self { kind: StmtKind::Decls(decls), span }
    }

    pub(crate) fn expr(expr: VoidExpr, span: Span) -> Self {
        Self { kind: StmtKind::Expr(expr), span }
    }

    pub(crate) fn ret(expr: Option<ValExpr>, span: Span) -> Self {
        Self { kind: StmtKind::Return(expr), span }
    }

    pub(crate) fn ret_void(expr: VoidExpr, span: Span) -> Self {
        Self { kind: StmtKind::ReturnVoid(expr), span }
    }

    pub(crate) fn ret_agg(expr: AggExpr, span: Span) -> Self {
        Self { kind: StmtKind::ReturnAgg(expr), span }
    }

    pub(crate) fn if_(cond: ValExpr, then: Stmt, els: Option<Stmt>, span: Span) -> Self {
        Self {
            kind: StmtKind::If { cond, then: Box::new(then), els: els.map(Box::new) },
            span,
        }
    }

    pub(crate) fn while_(id: LoopId, cond: ValExpr, body: Stmt, span: Span) -> Self {
        Self { kind: StmtKind::While { id, cond, body: Box::new(body) }, span }
    }

    pub(crate) fn do_while(id: LoopId, body: Stmt, cond: ValExpr, span: Span) -> Self {
        Self {
            kind: StmtKind::DoWhile { id, body: Box::new(body), cond },
            span,
        }
    }

    pub(crate) fn for_(
        id: LoopId,
        init: Option<ForInit>,
        cond: Option<ValExpr>,
        step: Option<VoidExpr>,
        body: Stmt,
        span: Span,
    ) -> Self {
        Self {
            kind: StmtKind::For { id, init, cond, step, body: Box::new(body) },
            span,
        }
    }

    pub(crate) fn switch(id: SwitchId, disc: ValExpr, body: Stmt, span: Span) -> Self {
        assert!(
            disc.ty().int().is_some(),
            "switch controlling expression must have integer type"
        );
        Self {
            kind: StmtKind::Switch { id, disc, body: Box::new(body) },
            span,
        }
    }

    pub(crate) fn break_(target: BreakTarget, span: Span) -> Self {
        Self { kind: StmtKind::Break(target), span }
    }

    pub(crate) fn continue_(target: LoopId, span: Span) -> Self {
        Self { kind: StmtKind::Continue(target), span }
    }

    pub(crate) fn goto(label: LabelId, span: Span) -> Self {
        Self { kind: StmtKind::Goto(label), span }
    }

    pub(crate) fn computed_goto(target: ValExpr, span: Span) -> Self {
        assert_eq!(
            target.ty(),
            ScalarTy::Ptr,
            "computed goto requires a pointer"
        );
        Self { kind: StmtKind::ComputedGoto(target), span }
    }

    pub(crate) fn label(kind: LabelKind, body: Option<Stmt>, span: Span) -> Self {
        Self { kind: StmtKind::Label { kind, body: body.map(Box::new) }, span }
    }

    pub(crate) fn asm(asm: CheckedAsm, span: Span) -> Self {
        Self { kind: StmtKind::Asm(Box::new(asm)), span }
    }

    pub(crate) fn empty(span: Span) -> Self {
        Self { kind: StmtKind::Empty, span }
    }

    pub fn kind(&self) -> &StmtKind {
        &self.kind
    }
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    Compound(Vec<Stmt>),
    FenvAccess(bool),
    Decls(Vec<LocalDecl>),
    Expr(VoidExpr),
    Return(Option<ValExpr>),
    ReturnVoid(VoidExpr),
    // `return` of a structure or union value
    ReturnAgg(AggExpr),
    If {
        cond: ValExpr,
        then: Box<Stmt>,
        els: Option<Box<Stmt>>,
    },
    While {
        id: LoopId,
        cond: ValExpr,
        body: Box<Stmt>,
    },
    DoWhile {
        id: LoopId,
        body: Box<Stmt>,
        cond: ValExpr,
    },
    For {
        id: LoopId,
        init: Option<ForInit>,
        cond: Option<ValExpr>,
        step: Option<VoidExpr>,
        body: Box<Stmt>,
    },
    Switch {
        id: SwitchId,
        disc: ValExpr,
        body: Box<Stmt>,
    },
    Break(BreakTarget),
    Continue(LoopId),
    Goto(LabelId),
    ComputedGoto(ValExpr),
    Label {
        kind: LabelKind,
        body: Option<Box<Stmt>>,
    },
    Asm(Box<CheckedAsm>),
    Empty,
}

#[derive(Debug, Clone)]
pub struct CheckedAsm {
    pub meta: crate::types::InlineAsmMeta,
    pub args: Vec<ValExpr>,
    pub goto_labels: Vec<LabelId>,
}

/// A checked lvalue designating storage (N3220 6.3.2.1): a storage-bearing
/// object or a pointer dereference. Never produces a value directly; reads,
/// array decay, and address-taking are explicit `ValExprKind` nodes.
/// `volatile` is the access's own qualification (its lvalue type's, 6.7.4p8),
/// which every load and store through the place carries.
#[derive(Debug, Clone)]
pub struct Place {
    kind: PlaceKind,
    volatile: bool,
    atomic: bool,
}

#[derive(Debug, Clone)]
pub enum PlaceKind {
    Local(ObjId),
    Static(GlobalId),
    Deref(Box<ValExpr>),
    // a member at a byte offset within a structure or union place (6.5.3.4)
    Member { base: Box<Place>, offset: u64, size: Option<u64> },
    // a bit-field member: its access unit at `offset` within the record
    // place; it has no address (6.5.4.2p1)
    BitField { base: Box<Place>, offset: u64, bits: BitField },
    // the storage holding a non-lvalue aggregate (a member of one is not an
    // lvalue either; sema never assigns through it)
    Agg(Box<AggExpr>),
}

impl Place {
    fn new(kind: PlaceKind) -> Self {
        Self { kind, volatile: false, atomic: false }
    }

    pub(crate) fn local(obj: ObjId) -> Self {
        Self::new(PlaceKind::Local(obj))
    }

    pub(crate) fn static_(id: GlobalId) -> Self {
        Self::new(PlaceKind::Static(id))
    }

    pub(crate) fn member(base: Place, offset: u64) -> Self {
        Self::sized_member(base, offset, None)
    }

    pub(crate) fn sized_member(base: Place, offset: u64, size: Option<u64>) -> Self {
        Self::new(PlaceKind::Member { base: Box::new(base), offset, size })
    }

    pub(crate) fn bit_field(base: Place, offset: u64, bits: BitField) -> Self {
        Self::new(PlaceKind::BitField { base: Box::new(base), offset, bits })
    }

    pub(crate) fn set_volatile(&mut self, volatile: bool) {
        self.volatile = volatile;
    }

    pub fn volatile(&self) -> bool {
        self.volatile
    }

    pub(crate) fn set_atomic(&mut self, atomic: bool) {
        self.atomic = atomic;
    }

    pub fn atomic(&self) -> bool {
        self.atomic
    }

    pub fn bits(&self) -> Option<BitField> {
        match self.kind {
            PlaceKind::BitField { bits, .. } => Some(bits),
            _ => None,
        }
    }

    pub(crate) fn agg(expr: AggExpr) -> Self {
        Self::new(PlaceKind::Agg(Box::new(expr)))
    }

    pub(crate) fn deref(ptr: ValExpr) -> Self {
        assert_eq!(
            ptr.ty(),
            ScalarTy::Ptr,
            "Place::deref requires a pointer operand"
        );
        Self::new(PlaceKind::Deref(Box::new(ptr)))
    }

    pub(crate) fn into_deref_ptr(self) -> ValExpr {
        match self.kind {
            PlaceKind::Deref(ptr) => *ptr,
            _ => panic!("into_deref_ptr requires PlaceKind::Deref"),
        }
    }

    pub fn kind(&self) -> &PlaceKind {
        &self.kind
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitOp {
    Bswap16,
    Bswap32,
    Bswap64,
    Bswap128,
    Clz32,
    Clz64,
    Ctz32,
    Ctz64,
    Ffs32,
    Ffs64,
    Popcount32,
    Popcount64,
    Parity32,
    Parity64,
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

/// Whether a read-modify-write update yields the pre-update value (postfix
/// `++`/`--`, N3220 6.5.2.4) or the stored value (prefix `++`/`--` and `op=`,
/// N3220 6.5.3.1, 6.5.16.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateYield {
    Old,
    New,
}

/// Resolved computation for a read-modify-write update (`lhs op= rhs`,
/// `++lhs`, `--lhs`, `lhs++`, `lhs--`; N3220 6.5.2.4, 6.5.3.1, 6.5.16.2).
#[derive(Debug, Clone)]
pub enum UpdateOp {
    Int { op: IBinOp, comp_ty: IntTy, rhs: Box<ValExpr> },
    PtrStep { dir: PtrStepDir, elem_size: i64, index: Box<ValExpr> },
    // `comp_ty` is the floating common type the update computes in
    Float { op: FBinOp, comp_ty: ScalarTy, rhs: Box<ValExpr> },
    // a real place with a complex `rhs`: computed in the complex type of
    // real type `comp`, whose real part converts back (6.5.16.2p3)
    Complex { op: FBinOp, comp: ScalarTy, rhs: Box<AggExpr> },
}

fn assert_int_op_signedness(op: IBinOp, ty: IntTy) {
    match op {
        IBinOp::SDiv | IBinOp::SRem | IBinOp::AShr => {
            assert!(
                ty.is_signed(),
                "signed integer op `{op}` requires signed type `{ty}`"
            );
        }
        IBinOp::UDiv | IBinOp::URem | IBinOp::LShr => {
            assert!(
                !ty.is_signed(),
                "unsigned integer op `{op}` requires unsigned type `{ty}`"
            );
        }
        _ => {}
    }
}

/// A checked value expression: always produces a scalar of type `ty`.
#[derive(Debug, Clone)]
pub struct ValExpr {
    kind: ValExprKind,
    ty: ScalarTy,
    span: Span,
}

impl ValExpr {
    pub(crate) fn int_lit(value: i128, ty: IntTy, span: Span) -> Self {
        Self { kind: ValExprKind::IntLit(value), ty: ScalarTy::Int(ty), span }
    }

    pub(crate) fn float_lit(value: f64, ty: ScalarTy, span: Span) -> Self {
        assert!(ty.is_float(), "FloatLit requires a floating type");
        Self { kind: ValExprKind::FloatLit(value), ty, span }
    }

    pub(crate) fn long_double_lit(value: F80, span: Span) -> Self {
        Self {
            kind: ValExprKind::LongDoubleLit(value),
            ty: ScalarTy::LongDouble,
            span,
        }
    }

    // An f80-valued literal whose C type is `_Float64x` (distinct from
    // `long double` though identically represented).
    pub(crate) fn f64x_lit(value: F80, span: Span) -> Self {
        Self {
            kind: ValExprKind::LongDoubleLit(value),
            ty: ScalarTy::Float64x,
            span,
        }
    }

    pub(crate) fn float16_lit(bits: u16, span: Span) -> Self {
        Self {
            kind: ValExprKind::Float16Lit(bits),
            ty: ScalarTy::Float16,
            span,
        }
    }

    pub(crate) fn float128_lit(bits: u128, span: Span) -> Self {
        Self {
            kind: ValExprKind::Float128Lit(bits),
            ty: ScalarTy::Float128,
            span,
        }
    }

    pub(crate) fn float_neg(expr: ValExpr, span: Span) -> Self {
        let ty = expr.ty();
        assert!(ty.is_float(), "FloatNeg requires a floating operand");
        Self { kind: ValExprKind::FloatNeg(Box::new(expr)), ty, span }
    }

    pub(crate) fn float_bin(op: FBinOp, lhs: ValExpr, rhs: ValExpr, span: Span) -> Self {
        let ty = lhs.ty();
        assert!(ty.is_float(), "FloatBin requires floating operands");
        assert_eq!(ty, rhs.ty(), "FloatBin operands must have equal types");
        Self {
            kind: ValExprKind::FloatBin { op, lhs: Box::new(lhs), rhs: Box::new(rhs) },
            ty,
            span,
        }
    }

    pub(crate) fn float_cmp(pred: FPred, lhs: ValExpr, rhs: ValExpr, span: Span) -> Self {
        assert!(lhs.ty().is_float(), "FloatCmp requires floating operands");
        assert_eq!(
            lhs.ty(),
            rhs.ty(),
            "FloatCmp operands must have equal types"
        );
        Self {
            kind: ValExprKind::FloatCmp { pred, lhs: Box::new(lhs), rhs: Box::new(rhs) },
            ty: ScalarTy::Int(IntTy::Int),
            span,
        }
    }

    pub(crate) fn float_update(
        lhs: Place,
        place_ty: ScalarTy,
        op: FBinOp,
        comp_ty: ScalarTy,
        rhs: ValExpr,
        yield_val: UpdateYield,
        span: Span,
    ) -> Self {
        assert!(
            comp_ty.is_float(),
            "float Update computes in a floating type"
        );
        assert_eq!(rhs.ty(), comp_ty, "float Update rhs must match comp_ty");
        Self {
            kind: ValExprKind::Update {
                lhs,
                op: UpdateOp::Float { op, comp_ty, rhs: Box::new(rhs) },
                yield_val,
            },
            ty: place_ty,
            span,
        }
    }

    pub(crate) fn complex_update(
        lhs: Place,
        place_ty: ScalarTy,
        op: FBinOp,
        comp: ScalarTy,
        rhs: AggExpr,
        yield_val: UpdateYield,
        span: Span,
    ) -> Self {
        assert_eq!(
            rhs.layout(),
            complex_layout(comp),
            "complex Update rhs type"
        );
        Self {
            kind: ValExprKind::Update {
                lhs,
                op: UpdateOp::Complex { op, comp, rhs: Box::new(rhs) },
                yield_val,
            },
            ty: place_ty,
            span,
        }
    }

    pub(crate) fn bit_op(op: BitOp, expr: ValExpr, ret_ty: IntTy, span: Span) -> Self {
        assert!(expr.ty.int().is_some(), "BitOp operand must be integer");
        Self {
            kind: ValExprKind::BitOp { op, expr: Box::new(expr) },
            ty: ScalarTy::Int(ret_ty),
            span,
        }
    }

    pub(crate) fn complex_test(expr: AggExpr, real: ScalarTy, span: Span) -> Self {
        assert_eq!(
            expr.layout(),
            complex_layout(real),
            "ComplexTest operand type"
        );
        Self {
            kind: ValExprKind::ComplexTest { expr: Box::new(expr), real },
            ty: ScalarTy::Int(IntTy::Int),
            span,
        }
    }

    pub(crate) fn complex_cmp(
        ne: bool,
        lhs: ComplexOperand,
        rhs: ComplexOperand,
        real: ScalarTy,
        span: Span,
    ) -> Self {
        assert!(lhs.is_complex() || rhs.is_complex(), "a complex operand");
        lhs.check(real);
        rhs.check(real);
        Self {
            kind: ValExprKind::ComplexCmp { ne, lhs: Box::new(lhs), rhs: Box::new(rhs), real },
            ty: ScalarTy::Int(IntTy::Int),
            span,
        }
    }

    pub(crate) fn load(place: Place, ty: ScalarTy, span: Span) -> Self {
        Self { kind: ValExprKind::Load(place), ty, span }
    }

    pub(crate) fn addr_of(place: Place, span: Span) -> Self {
        Self { kind: ValExprKind::AddrOf(place), ty: ScalarTy::Ptr, span }
    }

    pub(crate) fn array_decay(place: Place, span: Span) -> Self {
        Self { kind: ValExprKind::ArrayDecay(place), ty: ScalarTy::Ptr, span }
    }

    pub(crate) fn func_addr(func: FuncId, span: Span) -> Self {
        Self { kind: ValExprKind::FuncAddr(func), ty: ScalarTy::Ptr, span }
    }

    pub(crate) fn label_addr(func: FuncId, label: LabelId, span: Span) -> Self {
        Self {
            kind: ValExprKind::LabelAddr(func, label),
            ty: ScalarTy::Ptr,
            span,
        }
    }

    pub(crate) fn frame_addr(span: Span) -> Self {
        Self { kind: ValExprKind::FrameAddr, ty: ScalarTy::Ptr, span }
    }

    pub(crate) fn convert(expr: ValExpr, to: ScalarTy, span: Span) -> Self {
        Self { kind: ValExprKind::Convert(Box::new(expr)), ty: to, span }
    }

    pub(crate) fn int_un(op: IntUnOp, expr: ValExpr, span: Span) -> Self {
        let ty = expr.ty();
        assert!(ty.int().is_some(), "IntUn requires an integer operand");
        Self {
            kind: ValExprKind::IntUn { op, expr: Box::new(expr) },
            ty,
            span,
        }
    }

    pub(crate) fn log_not(expr: ValExpr, span: Span) -> Self {
        Self {
            kind: ValExprKind::LogNot(Box::new(expr)),
            ty: ScalarTy::Int(IntTy::Int),
            span,
        }
    }

    pub(crate) fn int_bin(op: IBinOp, lhs: ValExpr, rhs: ValExpr, span: Span) -> Self {
        let l_ty = lhs.ty().int().expect("IntBin lhs must have integer type");
        let r_ty = rhs.ty().int().expect("IntBin rhs must have integer type");
        if !matches!(op, IBinOp::Shl | IBinOp::AShr | IBinOp::LShr) {
            assert_eq!(
                l_ty, r_ty,
                "non-shift IntBin operands must have equal types"
            );
        }
        assert_int_op_signedness(op, l_ty);
        Self {
            kind: ValExprKind::IntBin { op, lhs: Box::new(lhs), rhs: Box::new(rhs) },
            ty: ScalarTy::Int(l_ty),
            span,
        }
    }

    pub(crate) fn cmp(pred: IPred, lhs: ValExpr, rhs: ValExpr, span: Span) -> Self {
        assert_eq!(lhs.ty(), rhs.ty(), "Cmp operands must have equal types");
        match pred {
            IPred::SLt | IPred::SLe | IPred::SGt | IPred::SGe => {
                assert!(
                    lhs.ty().is_signed(),
                    "signed Cmp predicate requires signed operands"
                );
            }
            IPred::ULt | IPred::ULe | IPred::UGt | IPred::UGe => {
                assert!(
                    !lhs.ty().is_signed(),
                    "unsigned Cmp predicate requires unsigned/ptr operands"
                );
            }
            IPred::Eq | IPred::Ne => {}
        }
        Self {
            kind: ValExprKind::Cmp { pred, lhs: Box::new(lhs), rhs: Box::new(rhs) },
            ty: ScalarTy::Int(IntTy::Int),
            span,
        }
    }

    pub(crate) fn logic(op: LogicOp, lhs: ValExpr, rhs: ValExpr, span: Span) -> Self {
        Self {
            kind: ValExprKind::Logic { op, lhs: Box::new(lhs), rhs: Box::new(rhs) },
            ty: ScalarTy::Int(IntTy::Int),
            span,
        }
    }

    pub(crate) fn ptr_step(
        ptr: ValExpr,
        index: ValExpr,
        dir: PtrStepDir,
        elem_size: i64,
        index_first: bool,
        span: Span,
    ) -> Self {
        assert_eq!(
            ptr.ty(),
            ScalarTy::Ptr,
            "PtrStep requires a pointer operand"
        );
        assert!(
            index.ty().int().is_some(),
            "PtrStep requires an integer index"
        );
        assert!(
            elem_size >= 0,
            "PtrStep requires a nonnegative element stride"
        );
        Self {
            kind: ValExprKind::PtrStep {
                ptr: Box::new(ptr),
                index: Box::new(index),
                dir,
                elem_size,
                index_first,
            },
            ty: ScalarTy::Ptr,
            span,
        }
    }

    pub(crate) fn ptr_diff(lhs: ValExpr, rhs: ValExpr, elem_size: i64, span: Span) -> Self {
        assert_eq!(lhs.ty(), ScalarTy::Ptr, "PtrDiff lhs must be a pointer");
        assert_eq!(rhs.ty(), ScalarTy::Ptr, "PtrDiff rhs must be a pointer");
        assert!(elem_size > 0, "PtrDiff requires a positive element stride");
        Self {
            kind: ValExprKind::PtrDiff { lhs: Box::new(lhs), rhs: Box::new(rhs), elem_size },
            ty: ScalarTy::Int(PTRDIFF),
            span,
        }
    }

    pub(crate) fn assign(lhs: Place, rhs: ValExpr, span: Span) -> Self {
        let ty = rhs.ty();
        Self {
            kind: ValExprKind::Assign { lhs, rhs: Box::new(rhs) },
            ty,
            span,
        }
    }

    pub(crate) fn int_update(
        lhs: Place,
        place_ty: IntTy,
        op: IBinOp,
        comp_ty: IntTy,
        rhs: ValExpr,
        yield_val: UpdateYield,
        span: Span,
    ) -> Self {
        let r_ty = rhs
            .ty()
            .int()
            .expect("integer Update rhs must have integer type");
        if !matches!(op, IBinOp::Shl | IBinOp::AShr | IBinOp::LShr) {
            assert_eq!(
                r_ty, comp_ty,
                "non-shift integer Update rhs must match comp_ty"
            );
        }
        assert_int_op_signedness(op, comp_ty);
        Self {
            kind: ValExprKind::Update {
                lhs,
                op: UpdateOp::Int { op, comp_ty, rhs: Box::new(rhs) },
                yield_val,
            },
            ty: ScalarTy::Int(place_ty),
            span,
        }
    }

    pub(crate) fn ptr_update(
        lhs: Place,
        dir: PtrStepDir,
        elem_size: i64,
        index: ValExpr,
        yield_val: UpdateYield,
        span: Span,
    ) -> Self {
        assert!(
            index.ty().int().is_some(),
            "pointer Update index must have integer type"
        );
        assert!(
            elem_size >= 0,
            "pointer Update requires a nonnegative element stride"
        );
        Self {
            kind: ValExprKind::Update {
                lhs,
                op: UpdateOp::PtrStep { dir, elem_size, index: Box::new(index) },
                yield_val,
            },
            ty: ScalarTy::Ptr,
            span,
        }
    }

    pub(crate) fn comma(lhs: VoidExpr, rhs: ValExpr, span: Span) -> Self {
        let ty = rhs.ty();
        Self {
            kind: ValExprKind::Comma { lhs: Box::new(lhs), rhs: Box::new(rhs) },
            ty,
            span,
        }
    }

    pub(crate) fn cond(cond: ValExpr, then: ValExpr, els: ValExpr, span: Span) -> Self {
        let ty = then.ty();
        assert_eq!(ty, els.ty(), "Cond arms must have equal types");
        Self {
            kind: ValExprKind::Cond {
                cond: Box::new(cond),
                then: Box::new(then),
                els: Box::new(els),
            },
            ty,
            span,
        }
    }

    pub(crate) fn call(callee: Callee, args: Vec<CallArg>, ret: ScalarTy, span: Span) -> Self {
        Self { kind: ValExprKind::Call { callee, args }, ty: ret, span }
    }

    pub(crate) fn stmt_expr(stmts: Vec<Stmt>, tail: ValExpr, span: Span) -> Self {
        let ty = tail.ty();
        Self {
            kind: ValExprKind::StmtExpr { stmts, tail: Box::new(tail) },
            ty,
            span,
        }
    }

    // `ap` points to the `va_list`'s tag; `ty` is the fetched argument's type
    pub(crate) fn va_arg(ap: ValExpr, ty: ScalarTy, span: Span) -> Self {
        assert_eq!(ap.ty(), ScalarTy::Ptr, "VaArg requires a pointer operand");
        Self { kind: ValExprKind::VaArg(Box::new(ap)), ty, span }
    }

    pub(crate) fn object_size(ptr: ValExpr, mode: u8, dynamic: bool, span: Span) -> Self {
        let op = crate::types::InlineOp::ObjectSize { mode, dynamic };
        Self {
            kind: ValExprKind::Inline(op, Some(Box::new(ptr))),
            ty: ScalarTy::Int(IntTy::ULong),
            span,
        }
    }

    pub(crate) fn va_arg_pack_len(span: Span) -> Self {
        Self {
            kind: ValExprKind::Inline(crate::types::InlineOp::VaArgPackLen(0), None),
            ty: ScalarTy::Int(IntTy::Int),
            span,
        }
    }

    pub(crate) fn constant_probe(arg: ValExpr, span: Span) -> Self {
        Self {
            kind: ValExprKind::Inline(crate::types::InlineOp::ConstantP, Some(Box::new(arg))),
            ty: ScalarTy::Int(IntTy::Int),
            span,
        }
    }

    pub(crate) fn speculation_safe(value: ValExpr, fallback: Option<ValExpr>, span: Span) -> Self {
        let ty = value.ty();
        Self {
            kind: ValExprKind::SpeculationSafe {
                value: Box::new(value),
                fallback: fallback.map(Box::new),
            },
            ty,
            span,
        }
    }

    pub(crate) fn alloca(size: ValExpr, align: u32, span: Span) -> Self {
        assert_eq!(
            size.ty(),
            ScalarTy::Int(IntTy::ULong),
            "Alloca requires a `size_t` size"
        );
        let kind = ValExprKind::Alloca { size: Box::new(size), align };
        Self { kind, ty: ScalarTy::Ptr, span }
    }

    pub(crate) fn overflow(
        op: OverflowOp,
        args: [ValExpr; 2],
        target: OverflowTarget,
        span: Span,
    ) -> Self {
        Self {
            kind: ValExprKind::Overflow(Box::new(OverflowExpr { op, args, target })),
            ty: ScalarTy::Int(IntTy::Bool),
            span,
        }
    }

    pub(crate) fn atomic_load(ptr: ValExpr, ty: ScalarTy, order: AtomicOrder, span: Span) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "AtomicLoad requires a pointer");
        Self {
            kind: ValExprKind::AtomicLoad { ptr: Box::new(ptr), order },
            ty,
            span,
        }
    }

    pub(crate) fn atomic_xchg(ptr: ValExpr, val: ValExpr, order: AtomicOrder, span: Span) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "AtomicXchg requires a pointer");
        let ty = val.ty();
        Self {
            kind: ValExprKind::AtomicXchg { ptr: Box::new(ptr), val: Box::new(val), order },
            ty,
            span,
        }
    }

    pub(crate) fn atomic_cmpxchg(
        ptr: ValExpr,
        expected: ValExpr,
        desired: AtomicDesired,
        success: AtomicOrder,
        failure: AtomicOrder,
        span: Span,
    ) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "AtomicCmpXchg requires a pointer");
        assert_eq!(
            expected.ty(),
            ScalarTy::Ptr,
            "AtomicCmpXchg expected must be a pointer"
        );
        Self {
            kind: ValExprKind::AtomicCmpXchg(Box::new(AtomicCmpXchgOp {
                ptr,
                expected,
                desired,
                success,
                failure,
            })),
            ty: ScalarTy::Int(IntTy::Bool),
            span,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn atomic_rmw(
        ptr: ValExpr,
        op: AtomicFetchOp,
        val: ValExpr,
        ty: ScalarTy,
        scale: i64,
        fetch_first: bool,
        order: AtomicOrder,
        span: Span,
    ) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "AtomicRmw requires a pointer");
        Self {
            kind: ValExprKind::AtomicRmw(Box::new(AtomicRmwChecked {
                ptr,
                op,
                val,
                scale,
                fetch_first,
                order,
            })),
            ty,
            span,
        }
    }

    pub(crate) fn sync_cmpxchg(
        ptr: ValExpr,
        expected: ValExpr,
        desired: ValExpr,
        return_bool: bool,
        span: Span,
    ) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "SyncCmpXchg requires a pointer");
        let ty = if return_bool {
            ScalarTy::Int(IntTy::Bool)
        } else {
            expected.ty()
        };
        Self {
            kind: ValExprKind::SyncCmpXchg(Box::new(SyncCmpXchgOp {
                ptr,
                expected,
                desired,
                return_bool,
            })),
            ty,
            span,
        }
    }

    pub(crate) fn with_span(mut self, span: Span) -> Self {
        self.span = span;
        self
    }

    pub fn kind(&self) -> &ValExprKind {
        &self.kind
    }

    pub fn ty(&self) -> ScalarTy {
        self.ty
    }

    pub fn span(&self) -> &Span {
        &self.span
    }
}

#[derive(Debug, Clone)]
pub enum ValExprKind {
    Inline(crate::types::InlineOp, Option<Box<ValExpr>>),
    Overflow(Box<OverflowExpr>),
    IntLit(i128),
    FloatLit(f64),
    LongDoubleLit(F80),
    Float128Lit(u128),
    Float16Lit(u16),
    FloatNeg(Box<ValExpr>),
    FloatBin {
        op: FBinOp,
        lhs: Box<ValExpr>,
        rhs: Box<ValExpr>,
    },
    FloatCmp {
        pred: FPred,
        lhs: Box<ValExpr>,
        rhs: Box<ValExpr>,
    },
    Load(Place),
    AddrOf(Place),
    ArrayDecay(Place),
    // a function designator converted to a pointer to the function (6.3.2.1p4)
    FuncAddr(FuncId),
    LabelAddr(FuncId, LabelId),
    FrameAddr,
    Convert(Box<ValExpr>),
    IntUn {
        op: IntUnOp,
        expr: Box<ValExpr>,
    },
    LogNot(Box<ValExpr>),
    IntBin {
        op: IBinOp,
        lhs: Box<ValExpr>,
        rhs: Box<ValExpr>,
    },
    Cmp {
        pred: IPred,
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
        yield_val: UpdateYield,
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
    Call {
        callee: Callee,
        args: Vec<CallArg>,
    },
    StmtExpr {
        stmts: Vec<Stmt>,
        tail: Box<ValExpr>,
    },
    // `__builtin_va_arg`: the next variadic argument through a `va_list`
    // (pointer to its tag), read as the node's type (7.16.2.2)
    VaArg(Box<ValExpr>),
    SpeculationSafe {
        value: Box<ValExpr>,
        fallback: Option<Box<ValExpr>>,
    },
    // `__builtin_alloca(size)`: fresh stack memory that lives until the
    // function returns
    Alloca {
        size: Box<ValExpr>,
        align: u32,
    },
    AtomicLoad {
        ptr: Box<ValExpr>,
        order: AtomicOrder,
    },
    AtomicXchg {
        ptr: Box<ValExpr>,
        val: Box<ValExpr>,
        order: AtomicOrder,
    },
    AtomicCmpXchg(Box<AtomicCmpXchgOp>),
    AtomicRmw(Box<AtomicRmwChecked>),
    SyncCmpXchg(Box<SyncCmpXchgOp>),
    // a complex value of real type `real` compared against zero: 1 unless
    // both parts are zero (6.3.1.2)
    BitOp {
        op: BitOp,
        expr: Box<ValExpr>,
    },
    ComplexTest {
        expr: Box<AggExpr>,
        real: ScalarTy,
    },
    // `lhs == rhs` (`!=` when `ne`) with a complex operand, at real type
    // `real` (6.5.9p4)
    ComplexCmp {
        ne: bool,
        lhs: Box<ComplexOperand>,
        rhs: Box<ComplexOperand>,
        real: ScalarTy,
    },
}

#[derive(Debug, Clone)]
pub struct OverflowExpr {
    pub op: OverflowOp,
    pub args: [ValExpr; 2],
    pub target: OverflowTarget,
}

#[derive(Debug, Clone)]
pub enum OverflowTarget {
    Store { place: Place, ty: IntTy },
    Test { bits: u32, signed: bool, effect: Option<ValExpr> },
}

#[derive(Debug, Clone)]
pub struct AtomicCmpXchgOp {
    pub ptr: ValExpr,
    pub expected: ValExpr,
    pub desired: AtomicDesired,
    pub success: AtomicOrder,
    pub failure: AtomicOrder,
}

#[derive(Debug, Clone)]
pub struct AtomicRmwChecked {
    pub ptr: ValExpr,
    pub op: AtomicFetchOp,
    pub val: ValExpr,
    pub scale: i64,
    pub fetch_first: bool,
    pub order: AtomicOrder,
}

#[derive(Debug, Clone)]
pub struct SyncCmpXchgOp {
    pub ptr: ValExpr,
    pub expected: ValExpr,
    pub desired: ValExpr,
    pub return_bool: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomicFetchOp {
    Add,
    Sub,
    And,
    Or,
    Xor,
    Nand,
}

#[derive(Debug, Clone)]
pub enum AtomicDesired {
    Val(Box<ValExpr>),
    Agg(Box<AggExpr>),
    Mem { ptr: Box<ValExpr>, size: u64 },
}

/// What a call invokes (N3220 6.5.2.2): a function entity by name, or a
/// pointer value whose pointed-to function type, erased like a function
/// entity's, governs the arguments and result. A direct call carries the
/// signature visible at its call site, which governs its arguments: a
/// call through an unprototyped (`()`) declaration passes promoted
/// arguments unchecked even if a later prototyped declaration or
/// definition gives the entity a different signature, so the entity's
/// composite type alone cannot describe the call.
#[derive(Debug, Clone)]
pub enum Callee {
    Direct(FuncId, CheckedFuncTy),
    Indirect { ptr: Box<ValExpr>, ty: CheckedFuncTy },
}

impl Callee {
    pub(crate) fn indirect(ptr: ValExpr, ty: CheckedFuncTy) -> Self {
        assert_eq!(
            ptr.ty(),
            ScalarTy::Ptr,
            "an indirect callee must be a pointer"
        );
        Self::Indirect { ptr: Box::new(ptr), ty }
    }
}

/// One converted call argument: a scalar value, or a structure or union
/// passed by value (with its type, which the ABI classifies by).
#[derive(Debug, Clone)]
pub enum CallArg {
    Val(ValExpr),
    Agg(AggExpr, CType),
    Pack,
}

/// A checked expression of structure, union (N3220 6.2.5p25) or complex
/// type. An aggregate — and a complex value, held like an array of its two
/// parts — never flows as a value: it evaluates to the address of storage
/// holding it — the object itself for an lvalue, otherwise the storage its
/// producer wrote — which a copy, member access, or discard consumes.
#[derive(Debug, Clone)]
pub struct AggExpr {
    kind: AggExprKind,
    layout: Layout,
    pub(crate) span: Span,
}

impl AggExpr {
    pub(crate) fn union(value: InitValue, layout: Layout, span: Span) -> Self {
        let init = ArrayInit::new(vec![(0, value)], layout.size);
        Self { kind: AggExprKind::Union(init), layout, span }
    }

    pub(crate) fn from_array_init(init: ArrayInit, layout: Layout, span: Span) -> Self {
        Self { kind: AggExprKind::Union(init), layout, span }
    }

    pub(crate) fn place(place: Place, layout: Layout, span: Span) -> Self {
        Self { kind: AggExprKind::Place(place), layout, span }
    }

    // structure assignment (6.5.16.1p2): copies `rhs` into `lhs`, yielding
    // the assigned value, which `lhs` now holds
    pub(crate) fn assign(lhs: Place, rhs: AggExpr, span: Span) -> Self {
        let layout = rhs.layout;
        Self {
            kind: AggExprKind::Assign { lhs, rhs: Box::new(rhs) },
            layout,
            span,
        }
    }

    pub(crate) fn comma(lhs: VoidExpr, rhs: AggExpr, span: Span) -> Self {
        let layout = rhs.layout;
        Self {
            kind: AggExprKind::Comma { lhs: Box::new(lhs), rhs: Box::new(rhs) },
            layout,
            span,
        }
    }

    pub(crate) fn cond(cond: ValExpr, then: AggExpr, els: AggExpr, span: Span) -> Self {
        assert_eq!(then.layout, els.layout, "Cond arms must have equal layouts");
        let layout = then.layout;
        Self {
            kind: AggExprKind::Cond {
                cond: Box::new(cond),
                then: Box::new(then),
                els: Box::new(els),
            },
            layout,
            span,
        }
    }

    // a call returning a structure or union: its value lands in storage
    // the call provides
    pub(crate) fn call(callee: Callee, args: Vec<CallArg>, layout: Layout, span: Span) -> Self {
        Self { kind: AggExprKind::Call { callee, args }, layout, span }
    }

    pub(crate) fn stmt_expr(stmts: Vec<Stmt>, tail: Box<AggExpr>, span: Span) -> Self {
        let layout = tail.layout;
        Self { kind: AggExprKind::StmtExpr { stmts, tail }, layout, span }
    }

    // `__builtin_va_arg` of structure or union type `ty`; `ap` points to the
    // `va_list`'s tag
    pub(crate) fn va_arg(ap: ValExpr, ty: CType, layout: Layout, span: Span) -> Self {
        assert_eq!(ap.ty(), ScalarTy::Ptr, "VaArg requires a pointer operand");
        Self {
            kind: AggExprKind::VaArg { ap: Box::new(ap), ty },
            layout,
            span,
        }
    }

    pub(crate) fn atomic_load(
        ptr: ValExpr,
        layout: Layout,
        order: AtomicOrder,
        span: Span,
    ) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "AtomicLoad requires a pointer");
        Self {
            kind: AggExprKind::AtomicLoad { ptr: Box::new(ptr), order },
            layout,
            span,
        }
    }

    pub(crate) fn atomic_xchg(ptr: ValExpr, val: AggExpr, order: AtomicOrder, span: Span) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "AtomicXchg requires a pointer");
        let layout = val.layout;
        Self {
            kind: AggExprKind::AtomicXchg { ptr: Box::new(ptr), val: Box::new(val), order },
            layout,
            span,
        }
    }

    /// A complex operation yielding a value of real type `real`.
    pub(crate) fn complex(kind: ComplexKind, real: ScalarTy, span: Span) -> Self {
        let layout = complex_layout(real);
        match &kind {
            ComplexKind::Make { re, im } => {
                assert!(re.ty() == real && im.ty() == real, "complex parts type");
            }
            ComplexKind::Convert { expr, from } => {
                assert_eq!(expr.layout, complex_layout(*from), "converted complex type");
            }
            ComplexKind::Neg(expr) | ComplexKind::Conj(expr) => {
                assert_eq!(expr.layout, layout, "complex operand type");
            }
            ComplexKind::Bin { lhs, rhs, .. } => {
                assert!(lhs.is_complex() || rhs.is_complex(), "a complex operand");
                lhs.check(real);
                rhs.check(real);
            }
            ComplexKind::Update { comp, rhs, .. } => rhs.check(*comp),
        }
        Self {
            kind: AggExprKind::Complex(Box::new(ComplexExpr { kind, real })),
            layout,
            span,
        }
    }

    pub(crate) fn with_span(mut self, span: Span) -> Self {
        self.span = span;
        self
    }

    pub fn kind(&self) -> &AggExprKind {
        &self.kind
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }
}

/// The layout of a complex value whose parts have the real type `real`:
/// an array of two of them (N3220 6.2.5p13).
pub fn complex_layout(real: ScalarTy) -> Layout {
    assert!(
        real != ScalarTy::Ptr && real != ScalarTy::Int(IntTy::Bool),
        "a complex type has an arithmetic real type"
    );
    let size = real.machine_ty().size() as u64;
    Layout { size: 2 * size, align: size }
}

/// One operand of a complex operation (N3220 6.3.1.8p1): a complex value,
/// or a real one, which is not converted to complex first; either has the
/// operation's corresponding real type.
#[derive(Debug, Clone)]
pub enum ComplexOperand {
    Real(ValExpr),
    Complex(AggExpr),
}

impl ComplexOperand {
    fn check(&self, real: ScalarTy) {
        match self {
            Self::Real(v) => assert_eq!(v.ty(), real, "real complex operand type"),
            Self::Complex(a) => {
                assert_eq!(a.layout(), complex_layout(real), "complex operand type");
            }
        }
    }

    pub fn is_complex(&self) -> bool {
        matches!(self, Self::Complex(_))
    }
}

/// A complex-valued operation whose result has the corresponding real type
/// `real` (N3220 6.2.5p11).
#[derive(Debug, Clone)]
pub struct ComplexExpr {
    kind: ComplexKind,
    real: ScalarTy,
}

impl ComplexExpr {
    pub fn kind(&self) -> &ComplexKind {
        &self.kind
    }

    pub fn real(&self) -> ScalarTy {
        self.real
    }
}

#[derive(Debug, Clone)]
pub enum ComplexKind {
    // `re + im·i` (a real value converted to complex, 6.3.1.7p1, with `im`
    // a zero; `__builtin_complex`; an imaginary constant)
    Make {
        re: ValExpr,
        im: ValExpr,
    },
    // a complex value of real type `from`, converted part by part (6.3.1.6)
    Convert {
        expr: AggExpr,
        from: ScalarTy,
    },
    Neg(AggExpr),
    // GNU `~z`: the complex conjugate
    Conj(AggExpr),
    // `+ - * /` with at least one complex operand (6.5.6, 6.5.5)
    Bin {
        op: FBinOp,
        lhs: ComplexOperand,
        rhs: ComplexOperand,
    },
    // `lhs op= rhs`, `++lhs`, `lhs--`, ... of a complex place, which is
    // read as its own type, computed in the complex type of real type
    // `comp`, and stored back converted (6.5.16.2p3)
    Update {
        lhs: Place,
        op: FBinOp,
        comp: ScalarTy,
        rhs: ComplexOperand,
        yield_val: UpdateYield,
    },
}

#[derive(Debug, Clone)]
pub enum AggExprKind {
    Union(ArrayInit),
    Place(Place),
    Assign { lhs: Place, rhs: Box<AggExpr> },
    Comma { lhs: Box<VoidExpr>, rhs: Box<AggExpr> },
    Cond { cond: Box<ValExpr>, then: Box<AggExpr>, els: Box<AggExpr> },
    Call { callee: Callee, args: Vec<CallArg> },
    StmtExpr { stmts: Vec<Stmt>, tail: Box<AggExpr> },
    VaArg { ap: Box<ValExpr>, ty: CType },
    AtomicLoad { ptr: Box<ValExpr>, order: AtomicOrder },
    AtomicXchg { ptr: Box<ValExpr>, val: Box<AggExpr>, order: AtomicOrder },
    Complex(Box<ComplexExpr>),
}

/// A checked expression evaluated strictly for side effects, yielding no value
/// (N3220 6.3.2.2).
#[derive(Debug, Clone)]
pub struct VoidExpr {
    kind: VoidExprKind,
    pub(crate) span: Span,
}

impl VoidExpr {
    pub(crate) fn discard(val: ValExpr, span: Span) -> Self {
        Self { kind: VoidExprKind::Discard(val), span }
    }

    pub(crate) fn discard_agg(agg: AggExpr, span: Span) -> Self {
        Self { kind: VoidExprKind::DiscardAgg(agg), span }
    }

    pub(crate) fn cast(inner: VoidExpr, span: Span) -> Self {
        Self { kind: VoidExprKind::Cast(Box::new(inner)), span }
    }

    pub(crate) fn call(callee: Callee, args: Vec<CallArg>, span: Span) -> Self {
        Self { kind: VoidExprKind::Call { callee, args }, span }
    }

    pub(crate) fn va_start(ap: ValExpr, span: Span) -> Self {
        assert_eq!(ap.ty(), ScalarTy::Ptr, "VaStart requires a pointer operand");
        Self { kind: VoidExprKind::VaStart(ap), span }
    }

    // `__builtin_unreachable` / `__builtin_trap`: never returns (ud2)
    pub(crate) fn trap(span: Span) -> Self {
        Self { kind: VoidExprKind::Trap, span }
    }

    pub(crate) fn va_copy(dst: ValExpr, src: ValExpr, span: Span) -> Self {
        assert!(
            dst.ty() == ScalarTy::Ptr && src.ty() == ScalarTy::Ptr,
            "VaCopy requires pointer operands"
        );
        Self { kind: VoidExprKind::VaCopy { dst, src }, span }
    }

    pub(crate) fn comma(lhs: VoidExpr, rhs: VoidExpr, span: Span) -> Self {
        Self {
            kind: VoidExprKind::Comma { lhs: Box::new(lhs), rhs: Box::new(rhs) },
            span,
        }
    }

    pub(crate) fn cond(cond: ValExpr, then: VoidExpr, els: VoidExpr, span: Span) -> Self {
        Self {
            kind: VoidExprKind::Cond { cond, then: Box::new(then), els: Box::new(els) },
            span,
        }
    }

    pub(crate) fn stmt_expr(stmts: Vec<Stmt>, span: Span) -> Self {
        Self { kind: VoidExprKind::StmtExpr(stmts), span }
    }

    pub(crate) fn atomic_store_val(
        ptr: ValExpr,
        val: ValExpr,
        order: AtomicOrder,
        span: Span,
    ) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "AtomicStoreVal requires a pointer");
        Self {
            kind: VoidExprKind::Atomic(Box::new(AtomicVoid::StoreVal { ptr, val, order })),
            span,
        }
    }

    pub(crate) fn atomic_store_agg(
        ptr: ValExpr,
        val: AggExpr,
        order: AtomicOrder,
        span: Span,
    ) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "AtomicStoreAgg requires a pointer");
        Self {
            kind: VoidExprKind::Atomic(Box::new(AtomicVoid::StoreAgg { ptr, val, order })),
            span,
        }
    }

    pub(crate) fn atomic_load_mem(
        ptr: ValExpr,
        ret: ValExpr,
        size: u64,
        order: AtomicOrder,
        span: Span,
    ) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "AtomicLoadMem requires a pointer");
        assert_eq!(
            ret.ty(),
            ScalarTy::Ptr,
            "AtomicLoadMem ret must be a pointer"
        );
        Self {
            kind: VoidExprKind::Atomic(Box::new(AtomicVoid::LoadMem { ptr, ret, size, order })),
            span,
        }
    }

    pub(crate) fn atomic_store_mem(
        ptr: ValExpr,
        val: ValExpr,
        size: u64,
        order: AtomicOrder,
        span: Span,
    ) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "AtomicStoreMem requires a pointer");
        assert_eq!(
            val.ty(),
            ScalarTy::Ptr,
            "AtomicStoreMem val must be a pointer"
        );
        Self {
            kind: VoidExprKind::Atomic(Box::new(AtomicVoid::StoreMem { ptr, val, size, order })),
            span,
        }
    }

    pub(crate) fn atomic_xchg_mem(
        ptr: ValExpr,
        val: ValExpr,
        ret: ValExpr,
        size: u64,
        order: AtomicOrder,
        span: Span,
    ) -> Self {
        assert_eq!(ptr.ty(), ScalarTy::Ptr, "AtomicXchgMem requires a pointer");
        assert_eq!(
            val.ty(),
            ScalarTy::Ptr,
            "AtomicXchgMem val must be a pointer"
        );
        assert_eq!(
            ret.ty(),
            ScalarTy::Ptr,
            "AtomicXchgMem ret must be a pointer"
        );
        Self {
            kind: VoidExprKind::Atomic(Box::new(AtomicVoid::XchgMem {
                ptr,
                val,
                ret,
                size,
                order,
            })),
            span,
        }
    }

    pub(crate) fn atomic_fence(order: AtomicOrder, signal: bool, span: Span) -> Self {
        Self {
            kind: VoidExprKind::Atomic(Box::new(AtomicVoid::Fence { order, signal })),
            span,
        }
    }

    pub fn kind(&self) -> &VoidExprKind {
        &self.kind
    }
}

#[derive(Debug, Clone)]
pub enum VoidExprKind {
    Discard(ValExpr),
    DiscardAgg(AggExpr),
    Cast(Box<VoidExpr>),
    Call { callee: Callee, args: Vec<CallArg> },
    // `__builtin_va_start` / `__builtin_va_copy` on `va_list` tag pointers
    // (7.16.1.4, 7.16.1.2); `va_end` is a `Discard` of its operand
    VaStart(ValExpr),
    Trap,
    VaCopy { dst: ValExpr, src: ValExpr },
    Comma { lhs: Box<VoidExpr>, rhs: Box<VoidExpr> },
    Cond { cond: ValExpr, then: Box<VoidExpr>, els: Box<VoidExpr> },
    StmtExpr(Vec<Stmt>),
    Atomic(Box<AtomicVoid>),
}

#[derive(Debug, Clone)]
pub enum AtomicVoid {
    StoreVal {
        ptr: ValExpr,
        val: ValExpr,
        order: AtomicOrder,
    },
    StoreAgg {
        ptr: ValExpr,
        val: AggExpr,
        order: AtomicOrder,
    },
    LoadMem {
        ptr: ValExpr,
        ret: ValExpr,
        size: u64,
        order: AtomicOrder,
    },
    StoreMem {
        ptr: ValExpr,
        val: ValExpr,
        size: u64,
        order: AtomicOrder,
    },
    XchgMem {
        ptr: ValExpr,
        val: ValExpr,
        ret: ValExpr,
        size: u64,
        order: AtomicOrder,
    },
    Fence {
        order: AtomicOrder,
        signal: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{CastKind, Id};
    use IntTy::*;

    fn dummy_span() -> Span {
        Span { start: 0, end: 0, src: 0 }
    }

    #[test]
    fn scalar_ty_maps_to_machine_ty_and_total_conversions() {
        assert_eq!(ScalarTy::Int(Bool).machine_ty(), Type::I8);
        assert_eq!(ScalarTy::Int(Short).machine_ty(), Type::I16);
        assert_eq!(ScalarTy::Int(UInt).machine_ty(), Type::I32);
        assert_eq!(ScalarTy::Int(LongLong).machine_ty(), Type::I64);
        assert_eq!(ScalarTy::Ptr.machine_ty(), Type::Ptr);

        let conv = |a: IntTy, b: IntTy| ScalarTy::Int(a).conversion(ScalarTy::Int(b));
        assert_eq!(conv(UInt, Long), Conv::Keep);
        assert_eq!(conv(SChar, Int), Conv::Keep);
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

    #[test]
    #[should_panic(expected = "Place::deref requires a pointer operand")]
    fn deref_rejects_integer_operand() {
        let _ = Place::deref(ValExpr::int_lit(0, Int, dummy_span()));
    }

    #[test]
    #[should_panic(expected = "non-shift IntBin operands must have equal types")]
    fn int_bin_rejects_mismatched_non_shift_operands() {
        let a = ValExpr::int_lit(1, Int, dummy_span());
        let b = ValExpr::int_lit(2, Long, dummy_span());
        let _ = ValExpr::int_bin(IBinOp::Add, a, b, dummy_span());
    }

    #[test]
    #[should_panic(expected = "signed integer op")]
    fn int_bin_rejects_signed_op_on_unsigned_type() {
        let a = ValExpr::int_lit(1, UInt, dummy_span());
        let b = ValExpr::int_lit(2, UInt, dummy_span());
        let _ = ValExpr::int_bin(IBinOp::SDiv, a, b, dummy_span());
    }

    #[test]
    fn int_bin_allows_shift_with_distinct_rhs_integer_type() {
        let a = ValExpr::int_lit(1, Long, dummy_span());
        let b = ValExpr::int_lit(2, Int, dummy_span());
        let shift = ValExpr::int_bin(IBinOp::Shl, a, b, dummy_span());
        assert_eq!(shift.ty(), ScalarTy::Int(Long));
    }

    #[test]
    #[should_panic(expected = "signed Cmp predicate requires signed operands")]
    fn cmp_rejects_signed_predicate_on_pointers() {
        let p = ValExpr::convert(
            ValExpr::int_lit(0, Int, dummy_span()),
            ScalarTy::Ptr,
            dummy_span(),
        );
        let q = ValExpr::convert(
            ValExpr::int_lit(0, Int, dummy_span()),
            ScalarTy::Ptr,
            dummy_span(),
        );
        let _ = ValExpr::cmp(IPred::SLt, p, q, dummy_span());
    }

    #[test]
    #[should_panic(expected = "Cond arms must have equal types")]
    fn cond_rejects_mismatched_arm_types() {
        let c = ValExpr::int_lit(1, Int, dummy_span());
        let t = ValExpr::int_lit(2, Int, dummy_span());
        let e = ValExpr::int_lit(3, Long, dummy_span());
        let _ = ValExpr::cond(c, t, e, dummy_span());
    }

    #[test]
    #[should_panic(expected = "switch controlling expression must have integer type")]
    fn switch_rejects_pointer_discriminant() {
        let p = ValExpr::convert(
            ValExpr::int_lit(0, Int, dummy_span()),
            ScalarTy::Ptr,
            dummy_span(),
        );
        let body = Stmt::empty(dummy_span());
        let _ = Stmt::switch(SwitchId::from_index(0), p, body, dummy_span());
    }

    #[test]
    #[should_panic(expected = "local initializer must match scalar type")]
    fn local_decl_rejects_mismatched_initializer() {
        let init = ValExpr::int_lit(1, Long, dummy_span());
        let _ = LocalDecl::scalar(
            ObjId::from_index(0),
            ScalarTy::Int(Int),
            Some(init),
            dummy_span(),
        );
    }

    #[test]
    fn array_init_bit_ranges_do_not_overflow_past_2_to_61_bytes() {
        // Object sizes up to `PTRDIFF_MAX` (`i64::MAX`) exceed `u64::MAX / 8`
        // bytes, so bit offsets and bit lengths must be computed in `u128`.
        let bug_b_size = 290_402_579_584_647_168u64 * 12;
        let stores = vec![
            (0, InitValue::Scalar(ValExpr::int_lit(1, Int, dummy_span()))),
            (4, InitValue::Scalar(ValExpr::int_lit(2, Int, dummy_span()))),
            (8, InitValue::Scalar(ValExpr::int_lit(3, Int, dummy_span()))),
        ];
        let init = ArrayInit::new(stores, bug_b_size);
        assert!(init.zero_fill());

        // Designated scalar and bit-field stores at byte offsets >= 2^61 up
        // to `i64::MAX` bytes.
        let max_size = i64::MAX as u64;
        let scalar_off = max_size - 4;
        let scalar = InitValue::Scalar(ValExpr::int_lit(7, Int, dummy_span()));
        assert_eq!(
            scalar.bit_range(scalar_off),
            (u128::from(scalar_off) * 8, u128::from(max_size) * 8)
        );
        let bf_off = 1u64 << 61;
        let bits = BitField { size: 4, shift: 3, width: 5, signed: false };
        let bf = InitValue::Bits(ValExpr::int_lit(1, Int, dummy_span()), bits);
        assert_eq!(
            bf.bit_range(bf_off),
            (u128::from(bf_off) * 8 + 3, u128::from(bf_off) * 8 + 8)
        );
        let init = ArrayInit::new(vec![(scalar_off, scalar), (bf_off, bf)], max_size);
        assert!(init.zero_fill());
    }
}
