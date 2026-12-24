use std::cell::{OnceCell, RefCell};
use std::fmt;
use std::rc::Rc;

use crate::diagnostic::Span;
use crate::lexer::{IntLen, IntSuf};
use crate::types::{BitField, CastKind, F80, FxHashMap, ObjId, StrEnc};

/// Type qualifiers (N3220 6.7.4) as a bitset: a type carries one `Quals` at
/// each derivation level instead of a bool per qualifier, so adding
/// qualifiers (`6.5.16.1`) and combining them (`6.5.15`) are set operations
/// that cannot forget a member.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Quals(u8);

impl Quals {
    pub const NONE: Quals = Quals(0);
    pub const CONST: Quals = Quals(0b001);
    pub const VOLATILE: Quals = Quals(0b010);
    pub const RESTRICT: Quals = Quals(0b100);

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn contains(self, other: Quals) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn is_subset_of(self, other: Quals) -> bool {
        self.0 & !other.0 == 0
    }

    /// The qualifiers in `self` that `other` lacks.
    pub fn difference(self, other: Quals) -> Quals {
        Quals(self.0 & !other.0)
    }
}

impl std::ops::BitOr for Quals {
    type Output = Quals;

    fn bitor(self, rhs: Quals) -> Quals {
        Quals(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for Quals {
    fn bitor_assign(&mut self, rhs: Quals) {
        self.0 |= rhs.0;
    }
}

/// The sema-level C type model. Kept *language-level* and closed/small for
/// v1. Qualifiers (6.7.4) ride as a `Qual` wrapper at the derivation level
/// they qualify — `const int *` is `Ptr(Qual(const, int))` and `int *const`
/// is `Qual(const, Ptr(int))` — so every level's qualifiers are part of its
/// type and compatibility at that level is equality of `Quals`. This is
/// deliberately *not* the IR type — the extensible machine-type lattice
/// lives in `ir::types` (FE-1 design update). The target's part — integer
/// widths, layout — is answered by `IntTy::bits` and `CType::layout`, not
/// by the variants.
///
/// The full base-type set is defined up front; floats are wired later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CType {
    Void,
    // `nullptr_t`, the type of `nullptr` (N3220 7.21.3): pointer-sized
    // storage (erased to `void *`), a distinct type for conversions.
    Nullptr,
    Int(IntTy),
    Float,
    Double,
    LongDouble,
    // IEC 60559 types distinct from the traditional spellings though
    // sharing their representation and ABI (stage 1: no _Float16/128 yet).
    Float32,
    Float64,
    Float32x,
    Float64x,
    Float128,
    Float16,
    // a complex type (6.2.5p11) of its unqualified corresponding real type
    // `Float`, `Double` or `LongDouble`: laid out as an array of two of
    // them, the real part first (6.2.5p13)
    Complex(Box<CType>),
    // A GNU vector type (`__attribute__((vector_size(N)))`): `count`
    // elements of the (scalar) element type packed into `bytes` bytes,
    // laid out like an array of them at that size/alignment.
    Vector(Box<CType>, u64),
    Ptr(Box<CType>),
    Array(Box<CType>, Option<u64>),
    // A variable length array (6.7.6.2p4): the element count is the value
    // of the hidden `unsigned long` object, which the declaration that
    // formed the type set when it was reached; `None` is the unspecified
    // `[*]` of a prototype. It has no constant layout.
    Vla(Box<CType>, Option<ObjId>),
    Func(Box<FuncTy>),
    Qual(Quals, Box<CType>),
    // Alignment override from a typedef's `aligned` attribute: changes the
    // type's alignment (including `_Alignof` and member placement) without
    // changing `sizeof` or type compatibility.
    Aligned(u64, Box<CType>),
    // Atomic type (C17 6.7.2.4 / 6.7.3): incompatible with its non-atomic
    // underlying type; sits inside any top-level `Qual` wrapper.
    Atomic(Box<CType>),
    Record(RecordRef),
    // A resolved enumeration type (6.7.2.2): distinct from every integer
    // type, behaving as its underlying (fixed or compatible) integer type
    // for layout and conversions. Like records, identity is the shared
    // `Enum` itself, so completing the type completes every mention.
    Enum(EnumRef),
    // the SysV `__va_list_tag` record behind `__builtin_va_list` (its
    // one-element array): an opaque 24-byte object reached only by address
    VaListTag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKind {
    Struct,
    Union,
}

impl RecordKind {
    pub fn name(self) -> &'static str {
        match self {
            RecordKind::Struct => "struct",
            RecordKind::Union => "union",
        }
    }
}

/// A structure or union type (N3220 6.7.3.2). Each declaration that
/// introduces a record creates one, and the type's identity is that
/// declaration: two `RecordRef`s are the same type iff they share the
/// `Record` (6.7.3.4p5). The members arrive once, when the definition's `}`
/// completes the type (6.7.3.2p8); until then it is incomplete.
pub struct Record {
    pub kind: RecordKind,
    pub tag: Option<String>,
    // declared under C23, whose tag compatibility rule (6.2.7p1) can make
    // it compatible with a same-tag record of another scope
    pub c23: bool,
    def: OnceCell<RecordDef>,
}

/// A completed record: its members at their byte offsets and its layout
/// (x86-64 psABI §3.1.2). `flexible` marks a trailing flexible array member.
#[derive(Debug)]
pub struct RecordDef {
    pub members: Vec<Member>,
    // Unnamed zero-width bit-fields affect compatibility, but carry no storage.
    pub zero_width_fields: Vec<(usize, CType)>,
    pub layout: Layout,
    // The alignment this record demands as a member of another
    // aggregate: gcc places a >16-byte vector member (or an aggregate
    // or array of one) at its full size even though the standalone
    // alignment stays capped at 16, and that full alignment also
    // governs the enclosing record's padded size. Equals `layout.align`
    // for records without such members.
    pub member_align: u64,
    pub flexible: bool,
    pub transparent: bool,
    // `__attribute__((may_alias))` on the definition: accesses through
    // pointers to this type may alias accesses through any other type.
    // Recorded for completeness; chellsey's alias analysis is type-blind
    // (see ir/load_elim.rs), so no pass needs to consult it today.
    pub may_alias: bool,
}

impl RecordDef {
    // GCC requires the first member and the union to have the same
    // machine mode. In particular a scalar floating mode never matches
    // the integer mode of a union of the same size.
    pub fn can_be_transparent(&self) -> bool {
        let mut first = &self.members[0].ty;
        while let Some(r) = first.record()
            && r.0.kind == RecordKind::Struct
            && let Some(def) = r.0.def()
            && let [field] = def.members.as_slice()
        {
            first = &field.ty;
        }
        first.layout().is_some_and(|l| l.size == self.layout.size)
            && !matches!(
                first.unatomic(),
                CType::Float
                    | CType::Double
                    | CType::LongDouble
                    | CType::Float32
                    | CType::Float64
                    | CType::Float32x
                    | CType::Float64x
                    | CType::Float128
                    | CType::Float16
                    | CType::Complex(_)
            )
    }
}

/// One member; an anonymous structure or union member has no name and its
/// members are found through it (6.7.3.2p15). A bit-field's `offset` is its
/// access unit's, and `bits` places it there; an unnamed one is kept only
/// for the ABI's classification and tag compatibility — it is no member
/// an initializer or a name reaches (6.7.3.2p13, 6.7.10p9).
#[derive(Debug)]
pub struct Member {
    pub name: Option<String>,
    pub ty: CType,
    pub offset: u64,
    pub bits: Option<BitField>,
    pub align: Option<u64>,
    pub align_spec: Option<u64>,
}

impl Member {
    fn same_layout(&self, other: &Self) -> bool {
        self.name == other.name
            && self.offset == other.offset
            && self.bits == other.bits
            && self.align == other.align
            && self.align_spec == other.align_spec
    }

    // an unnamed bit-field: padding as far as the program can tell
    pub fn is_unnamed_bit_field(&self) -> bool {
        self.name.is_none() && self.bits.is_some()
    }
}

/// A member found by name, with its byte offset from the start of the
/// record searched (through any anonymous members).
#[derive(Debug, Clone, Copy)]
pub struct FoundMember<'a> {
    pub ty: &'a CType,
    pub offset: u64,
    pub bits: Option<BitField>,
    pub align: Option<u64>,
}

impl Record {
    pub fn new(kind: RecordKind, tag: Option<String>, c23: bool) -> Self {
        Self { kind, tag, c23, def: OnceCell::new() }
    }

    pub fn def(&self) -> Option<&RecordDef> {
        self.def.get()
    }

    /// Complete the type; a record is completed at most once.
    pub fn complete(&self, def: RecordDef) {
        if self.def.set(def).is_err() {
            panic!("record completed twice");
        }
    }

    /// The member called `name`, searching anonymous members too, with its
    /// byte offset from the start of this record.
    pub fn member(&self, name: &str) -> Option<FoundMember<'_>> {
        for m in &self.def()?.members {
            match &m.name {
                Some(n) if n == name => {
                    return Some(FoundMember {
                        ty: &m.ty,
                        offset: m.offset,
                        bits: m.bits,
                        align: m.align,
                    });
                }
                Some(_) => {}
                None if m.bits.is_some() => {}
                None => {
                    let CType::Record(inner) = m.ty.unqual_top() else {
                        continue;
                    };
                    if let Some(found) = inner.0.member(name) {
                        return Some(FoundMember { offset: m.offset + found.offset, ..found });
                    }
                }
            }
        }
        None
    }

    /// Does any member, at any depth, have a `const`-qualified type? Such a
    /// record is not a modifiable lvalue (N3220 6.3.2.1p1).
    pub fn has_const_member(&self) -> bool {
        self.def().is_some_and(|d| {
            d.members.iter().any(|m| {
                let mut ty = &m.ty;
                while let CType::Array(elem, _) | CType::Vla(elem, _) = ty.unqual_top() {
                    ty = elem;
                }
                ty.quals().contains(Quals::CONST)
                    || matches!(ty.unatomic(), CType::Record(r) if r.0.has_const_member())
            })
        })
    }
}

/// A shared handle on a `Record`, compared by identity. A self-referential
/// record (`struct node { struct node *next; }`) forms an `Rc` cycle; types
/// live as long as the compilation, so the cycle is never collected.
#[derive(Clone)]
pub struct RecordRef(pub Rc<Record>, bool);

impl RecordRef {
    pub fn new(record: Record) -> Self {
        Self(Rc::new(record), false)
    }

    pub fn same_definition(&self, other: &Self) -> bool {
        let (Some(a), Some(b)) = (self.0.def(), other.0.def()) else {
            return false;
        };
        self.0.kind == other.0.kind
            && a.layout == b.layout
            && a.zero_width_fields == b.zero_width_fields
            && a.members.len() == b.members.len()
            && a.members.iter().zip(&b.members).all(|(x, y)| {
                x.same_layout(y)
                    && (x.ty == y.ty
                        || (x.name.is_none()
                            && x.bits.is_none()
                            && matches!((x.ty.record(), y.ty.record()), (Some(a), Some(b))
                                if a.0.tag.is_none() && b.0.tag.is_none() && a.same_definition(b))))
            })
    }

    pub fn make_transparent(&mut self) -> bool {
        if self.0.kind != RecordKind::Union
            || !self.0.def().is_some_and(RecordDef::can_be_transparent)
        {
            return false;
        }
        self.1 = true;
        true
    }

    // A typedef can opt in without changing the tag's other users.
    // Neither spelling changes the identity of the underlying union.
    pub fn transparent_union(&self) -> Option<&RecordDef> {
        self.0.def().filter(|d| d.transparent || self.1)
    }
}

impl PartialEq for RecordRef {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for RecordRef {}

// Comparing recursive members can revisit the same pair through a pointer.
// A composite record is completed only after the whole comparison succeeds.
struct CompositeRecords {
    active: Vec<(RecordRef, RecordRef, RecordRef)>,
    pending: Vec<(RecordRef, RecordDef)>,
    build: bool,
}

impl CompositeRecords {
    fn new(build: bool) -> Self {
        Self { active: Vec::new(), pending: Vec::new(), build }
    }

    fn finish(self) {
        for (record, def) in self.pending {
            record.0.complete(def);
        }
    }

    fn compose(&mut self, a: &RecordRef, b: &RecordRef, anonymous: bool) -> Option<RecordRef> {
        if a == b {
            return Some(a.clone());
        }
        if !a.0.c23
            || !b.0.c23
            || a.0.kind != b.0.kind
            || a.0.tag != b.0.tag
            || (a.0.tag.is_none() && !anonymous)
        {
            return None;
        }
        if let Some((_, _, result)) = self
            .active
            .iter()
            .find(|(x, y, _)| (x == a && y == b) || (x == b && y == a))
        {
            return Some(result.clone());
        }
        let (x, y) = (a.0.def()?, b.0.def()?);
        // N3220 6.2.7p1 requires lockstep members for records in this
        // translation unit. Their layouts also have to agree for the ABI.
        if x.layout != y.layout
            || x.member_align != y.member_align
            || x.flexible != y.flexible
            || x.members.len() != y.members.len()
            || x.zero_width_fields.len() != y.zero_width_fields.len()
        {
            return None;
        }
        let zero_width_fields = x
            .zero_width_fields
            .iter()
            .zip(&y.zero_width_fields)
            .map(|((i, a), (j, b))| {
                if i != j {
                    return None;
                }
                Some((*i, a.composite_with(b, self)?))
            })
            .collect::<Option<Vec<_>>>()?;
        let result = if self.build {
            let mut r = RecordRef::new(Record::new(a.0.kind, a.0.tag.clone(), true));
            r.1 = a.1 || b.1;
            r
        } else {
            a.clone()
        };
        self.active.push((a.clone(), b.clone(), result.clone()));
        let members = x
            .members
            .iter()
            .zip(&y.members)
            .map(|(x, y)| self.compose_member(x, y))
            .collect::<Option<Vec<_>>>();
        self.active.pop();
        let members = members?;
        if self.build {
            self.pending.push((
                result.clone(),
                RecordDef {
                    members,
                    zero_width_fields,
                    layout: x.layout,
                    member_align: x.member_align,
                    flexible: x.flexible,
                    transparent: x.transparent || y.transparent,
                    may_alias: x.may_alias || y.may_alias,
                },
            ));
        }
        Some(result)
    }

    fn compose_member(&mut self, a: &Member, b: &Member) -> Option<Member> {
        if !a.same_layout(b) {
            return None;
        }
        let ty = match (a.ty.unqual_top(), b.ty.unqual_top()) {
            (CType::Record(a_record), CType::Record(b_record))
                if a.name.is_none() && a.bits.is_none() =>
            {
                if a.ty.quals() != b.ty.quals() {
                    return None;
                }
                CType::qualified(
                    a.ty.quals(),
                    CType::Record(self.compose(a_record, b_record, true)?),
                )
            }
            _ => a.ty.composite_with(&b.ty, self)?,
        };
        Some(Member {
            name: a.name.clone(),
            ty,
            offset: a.offset,
            bits: a.bits,
            align: a.align,
            align_spec: a.align_spec,
        })
    }
}

impl fmt::Display for RecordRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0.tag {
            Some(tag) => write!(f, "{} {tag}", self.0.kind.name()),
            None => write!(f, "{} <anonymous>", self.0.kind.name()),
        }
    }
}

// Members are omitted: a self-referential record would recurse forever.
impl fmt::Debug for RecordRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

/// An enumeration type (N3220 6.7.2.2), identified by the declaration that
/// introduced its tag: two `EnumRef`s are the same type iff they share the
/// `Enum`. The definition (underlying type and enumerator values) arrives
/// once, when the enumerator list's `}` completes the type; until then it
/// is incomplete, unless a fixed underlying type already gives its size.
pub struct Enum {
    pub tag: Option<String>,
    pub fixed: Option<IntTy>,
    // whether any mention spelled a fixed underlying type: a later mention
    // or definition must agree with that spelling (6.7.2.2)
    pub fixed_declared: bool,
    pub c23: bool,
    def: OnceCell<EnumDef>,
}

/// A completed enumeration: its underlying integer type and enumerator
/// values keyed by name. Each value carries a flag for unsigned 128-bit
/// values above `i128::MAX`, whose bits otherwise look like a negative value.
#[derive(Debug)]
pub struct EnumDef {
    pub underlying: IntTy,
    pub enumerators: FxHashMap<String, (i128, bool)>,
}

impl Enum {
    pub fn new(tag: Option<String>, fixed: Option<IntTy>, c23: bool) -> Self {
        Self {
            tag,
            fixed,
            fixed_declared: fixed.is_some(),
            c23,
            def: OnceCell::new(),
        }
    }

    pub fn def(&self) -> Option<&EnumDef> {
        self.def.get()
    }

    /// Complete the type; an enumeration is completed at most once.
    pub fn complete(&self, def: EnumDef) {
        if self.def.set(def).is_err() {
            panic!("enum completed twice");
        }
    }

    /// The underlying integer type so far: the completed type's, else the
    /// fixed type every mention agreed on, else not yet known.
    pub fn underlying(&self) -> Option<IntTy> {
        self.def.get().map(|d| d.underlying).or(self.fixed)
    }
}

/// A shared handle on an `Enum`, compared by identity (see `RecordRef`).
#[derive(Clone)]
pub struct EnumRef(pub Rc<Enum>);

impl PartialEq for EnumRef {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for EnumRef {}

impl EnumRef {
    fn compatible(&self, other: &Self) -> bool {
        self == other
            || (self.0.c23
                && other.0.c23
                && self.0.tag.is_some()
                && self.0.tag == other.0.tag
                && self.0.fixed == other.0.fixed
                && match (self.0.def(), other.0.def()) {
                    (Some(a), Some(b)) => {
                        a.underlying == b.underlying && a.enumerators == b.enumerators
                    }
                    (None, None) => self.0.fixed.is_some(),
                    _ => false,
                })
    }
}

impl fmt::Display for EnumRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0.tag {
            Some(tag) => write!(f, "enum {tag}"),
            None => f.write_str("enum <anonymous>"),
        }
    }
}

impl fmt::Debug for EnumRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

// Parameter types are stored adjusted, which is what function compatibility
// compares (6.7.6.3p14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncTy {
    pub ret: CType,
    pub params: Vec<CType>,
    pub varargs: bool,
    // false for `()` before C23 (and for a K&R-defined function's designator
    // type, whose `params` are then the declared types): calls through the
    // type pass default-promoted arguments unchecked
    pub prototyped: bool,
}

// Whether the default argument promotions (6.3.1.1p2) leave `ty` unchanged:
// integers only at or above `int` rank, `float` widens (to `double`), and an
// enumeration promotes through its underlying type.
fn promotion_unchanged(ty: &CType) -> bool {
    match ty.unqual_top() {
        CType::Int(i) => i.promote() == *i,
        CType::Float => false,
        CType::Enum(e) => e.0.underlying().is_some_and(|u| u.promote() == u),
        _ => true,
    }
}

impl FuncTy {
    #[cfg(test)]
    fn composite(&self, other: &Self) -> Option<Self> {
        let mut records = CompositeRecords::new(true);
        let result = self.composite_with(other, &mut records)?;
        records.finish();
        Some(result)
    }

    fn composite_with(&self, other: &Self, records: &mut CompositeRecords) -> Option<Self> {
        let ret = self.ret.composite_with(&other.ret, records)?;
        match (self.prototyped, other.prototyped) {
            (true, true) => {
                if self.varargs != other.varargs || self.params.len() != other.params.len() {
                    return None;
                }
                let params = self
                    .params
                    .iter()
                    .zip(&other.params)
                    .map(|(a, b)| a.composite_with(b, records))
                    .collect::<Option<_>>()?;
                Some(Self { ret, params, varargs: self.varargs, prototyped: true })
            }
            (false, false) => {
                // Two `()` types, or designators of K&R definitions whose
                // declared parameter lists compose elementwise.
                if self.params.is_empty() || other.params.is_empty() {
                    let params = if self.params.is_empty() && other.params.is_empty() {
                        Vec::new()
                    } else if self.params.is_empty() {
                        other.params.clone()
                    } else {
                        self.params.clone()
                    };
                    return Some(Self { ret, params, varargs: false, prototyped: false });
                }
                if self.params.len() != other.params.len() {
                    return None;
                }
                let params = self
                    .params
                    .iter()
                    .zip(&other.params)
                    .map(|(a, b)| a.composite_with(b, records))
                    .collect::<Option<_>>()?;
                Some(Self { ret, params, varargs: false, prototyped: false })
            }
            _ => {
                // 6.7.6.3p15: the composite of a prototyped type with `()` is
                // the prototyped type, when it has no ellipsis and default
                // promotion leaves its parameter types unchanged. Against a
                // K&R designator the declared types must promote to the
                // prototype's parameters.
                let (proto, unproto) = if self.prototyped {
                    (self, other)
                } else {
                    (other, self)
                };
                if proto.varargs {
                    return None;
                }
                let ok = if unproto.params.is_empty() {
                    proto.params.iter().all(promotion_unchanged)
                } else {
                    proto.params.len() == unproto.params.len()
                        && proto.params.iter().zip(&unproto.params).all(|(p, d)| {
                            promoted_param_ty(d).composite_with(p, records).is_some()
                                || d.composite_with(p, records).is_some()
                        })
                };
                ok.then(|| Self {
                    ret,
                    params: proto.params.clone(),
                    varargs: false,
                    prototyped: true,
                })
            }
        }
    }
}

// The type a value of `ty` has after the default argument promotions
// (6.3.1.1p2, 6.5.2.2p7), as `promotion_unchanged` tests for.
fn promoted_param_ty(ty: &CType) -> CType {
    match ty.unqual_top() {
        CType::Int(i) => CType::Int(i.promote()),
        CType::Float => CType::Double,
        _ => ty.clone(),
    }
}

/// The standard integer types (6.2.5p4–p8), `bool` included. Each is its own
/// type even where two share a representation: `long` and `long long`, or
/// `char` and `signed char`, are distinct (and their pointers incompatible).
/// Rank (6.3.1.1p1) belongs to the type; width to the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntTy {
    Bool,
    Char,
    SChar,
    UChar,
    Short,
    UShort,
    Int,
    UInt,
    Long,
    ULong,
    LongLong,
    ULongLong,
    Int128,
    UInt128,
    // An N-bit integer type: `_BitInt(N)` / `unsigned _BitInt(N)` when
    // `bitint` (N3220 6.2.5p6, N <= 128 so far), else gcc's type of a
    // non-standard-width bit-field (what C23 `auto` infers from one, width
    // 1..=127), which unlike `_BitInt` undergoes the integer promotions
    BitPrecise { width: u16, signed: bool, bitint: bool },
}

/// `BITINT_MAXWIDTH` (N3220 5.2.4.2.1): the widest `_BitInt(N)` supported.
pub const BITINT_MAXWIDTH: u16 = 128;

// The target's data model, x86-64 System V (LP64): every target-dependent
// fact about the C types derives from these, `IntTy::bits`, and
// `CType::layout`.
const PLAIN_CHAR_SIGNED: bool = true;
/// `ptrdiff_t`, the type of a pointer difference (7.21).
pub const PTRDIFF: IntTy = IntTy::Long;
/// `size_t`, the result type of `sizeof` and `alignof` (7.21, 6.5.4.5p6).
pub const SIZE_T: IntTy = IntTy::ULong;
/// gcc's predeclared typedef name for `va_list` (7.16), an array of one
/// `CType::VaListTag`; `<stdarg.h>` builds on it and the `__builtin_va_*`s.
pub const VA_LIST: &str = "__builtin_va_list";
// The predeclared `nullptr_t` spelling <stddef.h> aliases in C23 (the type
// itself has no declarator syntax, like `__builtin_va_list`'s pointee)
pub const NULLPTR_T: &str = "__builtin_nullptr_t";
pub const INT128_T: &str = "__int128_t";
pub const UINT128_T: &str = "__uint128_t";
/// The largest object size: `ptrdiff_t` must span any object (6.5.7p10).
pub const MAX_OBJECT_SIZE: u64 = i64::MAX as u64;

impl IntTy {
    /// The integer conversion rank (6.3.1.1p1), as an ordering key: wider
    /// precision ranks higher, and a standard type outranks a bit-precise
    /// one of the same width (`long long` outranks `long`, `__int128` any
    /// `_BitInt(128)`, as in gcc).
    pub fn rank(self) -> u32 {
        let sub = match self {
            IntTy::BitPrecise { .. } => 1,
            IntTy::LongLong | IntTy::ULongLong => 3,
            _ => 2,
        };
        4 * self.precision() + sub
    }

    /// Whether this is `_BitInt(N)` or `unsigned _BitInt(N)`.
    pub fn is_bitint(self) -> bool {
        matches!(self, IntTy::BitPrecise { bitint: true, .. })
    }

    /// `_BitInt(width)` (`signed`) or `unsigned _BitInt(width)`.
    pub fn bitint(width: u16, signed: bool) -> IntTy {
        IntTy::BitPrecise { width, signed, bitint: true }
    }

    pub fn is_signed(self) -> bool {
        match self {
            IntTy::Char => PLAIN_CHAR_SIGNED,
            IntTy::SChar
            | IntTy::Short
            | IntTy::Int
            | IntTy::Long
            | IntTy::LongLong
            | IntTy::Int128 => true,
            IntTy::BitPrecise { signed, .. } => signed,
            _ => false,
        }
    }

    /// Value precision in bits (`bool` has 1; `BitPrecise` has `width`).
    pub fn precision(self) -> u32 {
        match self {
            IntTy::Bool => 1,
            IntTy::BitPrecise { width, .. } => u32::from(width),
            other => other.bits(),
        }
    }

    /// The width of the type's representation in bits (`bool` stores its one
    /// value bit in a byte; `BitPrecise` uses the smallest power-of-two byte
    /// container holding `width` bits, matching GCC's bit-field types).
    pub fn bits(self) -> u32 {
        match self {
            IntTy::BitPrecise { width, .. } => match width {
                1..=8 => 8,
                9..=16 => 16,
                17..=32 => 32,
                33..=64 => 64,
                _ => 128,
            },
            IntTy::Bool | IntTy::Char | IntTy::SChar | IntTy::UChar => 8,
            IntTy::Short | IntTy::UShort => 16,
            IntTy::Int | IntTy::UInt => 32,
            IntTy::Long | IntTy::ULong | IntTy::LongLong | IntTy::ULongLong => 64,
            IntTy::Int128 | IntTy::UInt128 => 128,
        }
    }

    /// The unsigned type of the same rank.
    pub fn to_unsigned(self) -> IntTy {
        match self {
            IntTy::Char | IntTy::SChar => IntTy::UChar,
            IntTy::Short => IntTy::UShort,
            IntTy::Int => IntTy::UInt,
            IntTy::Long => IntTy::ULong,
            IntTy::LongLong => IntTy::ULongLong,
            IntTy::Int128 => IntTy::UInt128,
            IntTy::BitPrecise { width, bitint, .. } => {
                IntTy::BitPrecise { width, signed: false, bitint }
            }
            unsigned => unsigned,
        }
    }

    /// The smallest and largest values of a `<= 64`-bit integer type.
    pub fn range(self) -> (i128, i128) {
        let p = self.precision();
        debug_assert!(p <= 64, "range() overflows i128 for {self}");
        match (self, self.is_signed()) {
            (IntTy::Bool, _) => (0, 1),
            (_, true) => (-(1i128 << (p - 1)), (1i128 << (p - 1)) - 1),
            (_, false) => (0, (1i128 << p) - 1),
        }
    }

    /// Whether the signed mathematical value `v` fits in this type.
    pub fn fits_signed(self, v: i128) -> bool {
        let p = self.precision();
        match self {
            IntTy::Bool => v == 0 || v == 1,
            IntTy::Int128 => true,
            IntTy::UInt128 => v >= 0,
            _ if p > 64 => {
                if self.is_signed() {
                    let lo = -(1i128 << (p - 1));
                    let hi = (1i128 << (p - 1)) - 1;
                    lo <= v && v <= hi
                } else {
                    v >= 0 && (v as u128) <= (u128::MAX >> (128 - p))
                }
            }
            _ => {
                let (lo, hi) = self.range();
                lo <= v && v <= hi
            }
        }
    }

    /// Whether the unsigned mathematical value `v` fits in this type.
    pub fn fits_unsigned(self, v: u128) -> bool {
        let p = self.precision();
        match self {
            IntTy::Bool => v <= 1,
            IntTy::UInt128 => true,
            IntTy::Int128 => v <= i128::MAX as u128,
            _ if p > 64 => {
                let hi = if self.is_signed() {
                    (1u128 << (p - 1)) - 1
                } else {
                    u128::MAX >> (128 - p)
                };
                v <= hi
            }
            _ => v <= self.range().1 as u128,
        }
    }

    /// Whether `(-1)^neg · mag` (with `mag == 0 => !neg`) fits in this type,
    /// returning its canonical 128-bit representation if so.
    pub fn from_signed_mag(self, neg: bool, mag: u128) -> Option<i128> {
        if !neg {
            self.fits_unsigned(mag).then_some(mag as i128)
        } else {
            if !self.is_signed() {
                return None;
            }
            let min_mag = 1u128 << (self.precision() - 1);
            (mag <= min_mag).then_some(mag.wrapping_neg() as i128)
        }
    }

    /// Can this type represent every value of `other`?
    pub fn holds(self, other: IntTy) -> bool {
        if other == IntTy::Bool {
            return !self.is_signed() || self.precision() > 1;
        }
        if self == IntTy::Bool {
            return false;
        }
        match (self.is_signed(), other.is_signed()) {
            (true, true) | (false, false) => self.precision() >= other.precision(),
            (true, false) => self.precision() > other.precision(),
            (false, true) => false,
        }
    }

    /// Reduce a 128-bit two's-complement value to this type's canonical
    /// 128-bit form (sign-extended for signed types, zero-extended for
    /// unsigned types).
    pub fn wrap_const(self, v: i128) -> i128 {
        if let IntTy::BitPrecise { width, signed, .. } = self {
            let shift = 128 - u32::from(width);
            return if signed {
                (v << shift) >> shift
            } else {
                (((v as u128) << shift) >> shift) as i128
            };
        }
        match (self.bits(), self.is_signed()) {
            (8, true) => i128::from(v as i8),
            (8, false) => i128::from(v as u8),
            (16, true) => i128::from(v as i16),
            (16, false) => i128::from(v as u16),
            (32, true) => i128::from(v as i32),
            (32, false) => i128::from(v as u32),
            (64, true) => i128::from(v as i64),
            (64, false) => i128::from(v as u64),
            _ => v,
        }
    }

    /// The integer promotions (6.3.1.1p2): a type of rank below `int`
    /// becomes `int` if that holds all its values, else `unsigned int`.
    /// `_BitInt` types are exempt.
    pub fn promote(self) -> IntTy {
        match self {
            IntTy::BitPrecise { bitint: true, .. } => self,
            IntTy::BitPrecise { width, .. } if width < 32 => IntTy::Int,
            IntTy::BitPrecise { .. } => self,
            _ if self.rank() >= IntTy::Int.rank() => self,
            _ if IntTy::Int.holds(self) => IntTy::Int,
            _ => IntTy::UInt,
        }
    }

    /// The usual arithmetic conversions (6.3.1.8p1) for two integer
    /// operands: promote both; then the higher rank wins between equal
    /// signedness, and otherwise the unsigned type unless it has the lower
    /// rank and the signed type holds all its values — falling back to the
    /// signed type's unsigned counterpart (`long long` with `unsigned long`
    /// is `unsigned long long`).
    pub fn usual_arith(a: IntTy, b: IntTy) -> IntTy {
        let (a, b) = (a.promote(), b.promote());
        if a.is_signed() == b.is_signed() {
            return if a.rank() >= b.rank() { a } else { b };
        }
        let (s, u) = if a.is_signed() { (a, b) } else { (b, a) };
        if u.rank() >= s.rank() {
            u
        } else if s.holds(u) {
            s
        } else {
            s.to_unsigned()
        }
    }

    /// The reduction of any 64-bit form to this type's width: what an
    /// arithmetic result computed wider, or a register whose upper bits are
    /// unspecified, needs to become a value of this type. (A `bool`'s low
    /// byte must already be 0 or 1 — an ABI guarantee — as nothing computes
    /// in `bool`.)
    pub fn wrap(self) -> Conv {
        if let IntTy::BitPrecise { width, signed, .. } = self
            && u32::from(width) != self.bits()
        {
            return Conv::BitMask { width, signed };
        }
        match (self.bits(), self.is_signed()) {
            (8, true) => Conv::Wrap(CastKind::Sext8),
            (8, false) => Conv::Wrap(CastKind::Zext8),
            (16, true) => Conv::Wrap(CastKind::Sext16),
            (16, false) => Conv::Wrap(CastKind::Zext16),
            (32, true) => Conv::Wrap(CastKind::Sext32),
            (32, false) => Conv::Wrap(CastKind::Zext32),
            _ => Conv::Keep,
        }
    }
}

/// What converting a scalar value to another type does to its 64-bit
/// two's-complement form — the way constants are held, and integers live in
/// registers (6.3.1.2, 6.3.1.3, 6.3.2.3). `CType::conversion` decides it
/// once; runtime lowering and constant evaluation both consume it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conv {
    // the converted value has the same form
    Keep,
    // to `bool`: 1 if the value is nonzero, else 0
    Test,
    // keep the low bits, extended per the target's signedness: modular for an
    // unsigned target and, as GCC defines it, for a signed one; also used for
    // 64 -> 128 widening (`Sext64To128` / `Zext64To128`)
    Wrap(CastKind),
    // reduce to `width` bits (sign- or zero-extended at the value's machine width)
    BitMask { width: u16, signed: bool },
    // 128 -> <=64 narrowing: take the low 64 bits, then optional sub-64 re-extension
    Trunc64(Option<CastKind>),
    // 128 -> <=64 narrowing followed by bit-precise reduction to `width` bits
    Trunc64Mask { width: u16, signed: bool },
    // <=64 -> 128 widening followed by bit-precise reduction to `width` bits (65..=127)
    Widen128Mask { src_signed: bool, width: u16, signed: bool },
}

impl Conv {
    pub fn apply(self, v: i64) -> i64 {
        match self {
            Conv::Keep => v,
            Conv::Test => (v != 0) as i64,
            Conv::Wrap(kind) => kind.apply(v),
            Conv::BitMask { width, signed } | Conv::Trunc64Mask { width, signed } => {
                let shift = 64 - u32::from(width);
                if signed {
                    (v << shift) >> shift
                } else {
                    (((v as u64) << shift) >> shift) as i64
                }
            }
            Conv::Trunc64(Some(kind)) => kind.apply(v),
            Conv::Trunc64(None) => v,
            Conv::Widen128Mask { .. } => unreachable!("128-bit widen cannot fold to i64"),
        }
    }
}

/// An object's size and alignment in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub size: u64,
    pub align: u64,
}

impl CType {
    pub const INT: CType = CType::Int(IntTy::Int);
    pub const BOOL: CType = CType::Int(IntTy::Bool);

    /// The object layout, or `None` for a type that has none: `void` is
    /// incomplete, unknown-bound arrays are incomplete, and functions are
    /// not objects (N3220 6.2.5). Array sizes were bounded by
    /// `MAX_OBJECT_SIZE` when the array type was formed, so this can't
    /// overflow.
    pub fn layout(&self) -> Option<Layout> {
        let scalar = |size| Some(Layout { size, align: size });
        let mut layout = match self.unqual_top() {
            CType::Void | CType::Func(_) | CType::Array(_, None) | CType::Vla(..) => return None,
            CType::Nullptr => scalar(8)?,
            // psABI: a `_BitInt(N)` past 64 bits is an array of 8-byte limbs
            CType::Int(i) if i.is_bitint() && i.bits() > 64 => Layout { size: 16, align: 8 },
            CType::Int(i) => scalar(u64::from(i.bits() / 8))?,
            CType::Float | CType::Float32 => scalar(4)?,
            CType::Double | CType::Float64 | CType::Float32x | CType::Ptr(_) => scalar(8)?,
            // x87 extended: 10 value bytes padded to 16 (psABI §3.1.2)
            CType::LongDouble | CType::Float64x | CType::Float128 => scalar(16)?,
            CType::Float16 => scalar(2)?,
            CType::Complex(real) => {
                let part = real.layout()?;
                Layout { size: 2 * part.size, align: part.align }
            }
            CType::Vector(_, bytes) => Layout { size: *bytes, align: (*bytes).min(16) },
            // psABI §3.5.7: `{ unsigned gp_offset, fp_offset; void
            // *overflow_arg_area, *reg_save_area; }`
            CType::VaListTag => Layout { size: 24, align: 8 },
            CType::Array(elem, Some(n)) => {
                let elem = elem.layout()?;
                Layout { size: elem.size * n, align: elem.align }
            }
            CType::Record(r) => r.0.def()?.layout,
            CType::Enum(e) => {
                let u = e.0.underlying()?;
                scalar(u64::from(u.bits() / 8))?
            }
            CType::Atomic(inner) => {
                let mut layout = inner.layout()?;
                // GCC x86-64: `_Atomic` raises alignment to `size` for power-of-two
                // sizes up to 16 bytes, leaving non-power-of-two and >16 sizes as-is.
                if matches!(layout.size, 1 | 2 | 4 | 8 | 16) {
                    layout.align = layout.align.max(layout.size);
                }
                layout
            }
            CType::Qual(..) | CType::Aligned(..) => {
                unreachable!("unqual_top peels the wrapper")
            }
        };
        if let Some(align) = self.explicit_align() {
            layout.align = align;
        }
        Some(layout)
    }

    /// Wrap `ty` with an explicit type alignment (kept inside any top-level
    /// `Qual` wrapper so qualifiers and alignment never duplicate layers).
    pub fn aligned(align: u64, ty: CType) -> CType {
        match ty {
            CType::Qual(q, inner) => CType::Qual(q, Box::new(CType::aligned(align, *inner))),
            CType::Aligned(_, inner) => CType::Aligned(align, inner),
            other => CType::Aligned(align, Box::new(other)),
        }
    }

    /// Explicit alignment override on this type, if any.
    pub fn explicit_align(&self) -> Option<u64> {
        match self {
            CType::Qual(_, inner) => inner.explicit_align(),
            CType::Aligned(a, _) => Some(*a),
            _ => None,
        }
    }

    /// Wrap `ty` as `_Atomic`, keeping outer qualifiers and `Aligned` outside
    /// and avoiding double `Atomic` layers (`_Atomic _Atomic int`).
    pub fn atomic(ty: CType) -> CType {
        match ty {
            CType::Qual(q, inner) => CType::Qual(q, Box::new(CType::atomic(*inner))),
            CType::Aligned(a, inner) => CType::Aligned(a, Box::new(CType::atomic(*inner))),
            CType::Atomic(_) => ty,
            other => CType::Atomic(Box::new(other)),
        }
    }

    pub fn is_atomic(&self) -> bool {
        matches!(self.unqual_top(), CType::Atomic(_))
    }

    /// This type without outermost qualifiers, alignment overrides, or `_Atomic`.
    pub fn unatomic(&self) -> &CType {
        let mut cur = self;
        loop {
            match cur {
                CType::Qual(_, inner) | CType::Aligned(_, inner) | CType::Atomic(inner) => {
                    cur = inner;
                }
                other => return other,
            }
        }
    }

    /// Wrap `ty` in its top-level qualifiers, or return it bare if none.
    /// A type that already carries top-level qualifiers (a typedef expansion
    /// gaining more, `const CI` for `typedef const int CI`) merges into the
    /// one wrapper, so no type carries two `Qual` layers in a row.
    pub fn qualified(quals: Quals, ty: CType) -> CType {
        if quals.is_empty() {
            ty
        } else if let CType::Qual(prev, inner) = ty {
            CType::Qual(prev | quals, inner)
        } else {
            CType::Qual(quals, Box::new(ty))
        }
    }

    /// This type's own (outermost) qualifiers.
    pub fn quals(&self) -> Quals {
        match self {
            CType::Qual(q, _) => *q,
            _ => Quals::NONE,
        }
    }

    /// This type without its outermost qualifiers or alignment override.
    pub fn unqual_top(&self) -> &CType {
        let mut cur = self;
        loop {
            match cur {
                CType::Qual(_, inner) | CType::Aligned(_, inner) => cur = inner,
                other => return other,
            }
        }
    }

    /// This type without its outermost qualifiers, owned.
    pub fn without_top_quals(&self) -> CType {
        self.unqual_top().clone()
    }

    /// An object type (6.2.5p21), as opposed to `void` or a function.
    pub fn is_object(&self) -> bool {
        matches!(
            self.unatomic(),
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
                | CType::Complex(_)
                | CType::Ptr(_)
                | CType::Array(..)
                | CType::Vla(..)
                | CType::Record(_)
                | CType::Enum(_)
                | CType::Vector(..)
        )
    }

    /// The corresponding real type of a complex type (6.2.5p11), if this
    /// is one, `_Atomic` or not (as `record` sees through it).
    pub fn complex_real(&self) -> Option<&CType> {
        match self.unatomic() {
            CType::Complex(real) => Some(real),
            _ => None,
        }
    }

    pub fn is_complex(&self) -> bool {
        self.complex_real().is_some()
    }

    /// A structure, union, complex or vector type: a value that is held
    /// in storage and passed, returned and copied like an aggregate.
    pub fn is_agg_value(&self) -> bool {
        self.record().is_some() || self.is_complex() || self.is_vector()
    }

    /// A GNU vector type, if this is one: its element type and byte size.
    pub fn vector(&self) -> Option<(&CType, u64)> {
        match self.unqual_top() {
            CType::Vector(elem, bytes) => Some((elem, *bytes)),
            _ => None,
        }
    }

    pub fn is_vector(&self) -> bool {
        self.vector().is_some()
    }

    /// A vector's element count (its byte size over the element size).
    pub fn vector_count(&self) -> Option<u64> {
        let (elem, bytes) = self.vector()?;
        let elem_size = elem.layout()?.size;
        (elem_size > 0).then_some(bytes / elem_size)
    }

    /// A real or complex floating type, or an integer one: an arithmetic
    /// type (6.2.5p18).
    pub fn is_arithmetic(&self) -> bool {
        matches!(
            self.unqual_top(),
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
        )
    }

    /// Whether this is a variably modified type (6.7.6p3): a variable
    /// length array somewhere along its pointer, array or return-type
    /// derivations.
    pub fn is_vm(&self) -> bool {
        match self.unqual_top() {
            CType::Vla(..) => true,
            CType::Ptr(inner) | CType::Array(inner, _) => inner.is_vm(),
            CType::Func(sig) => sig.ret.is_vm(),
            _ => false,
        }
    }

    /// Whether this is an array whose size is only known at run time: a
    /// variable length array, or a fixed-length array of them.
    pub fn is_runtime_array(&self) -> bool {
        match self.unqual_top() {
            CType::Vla(..) => true,
            CType::Array(elem, Some(_)) => elem.is_runtime_array(),
            _ => false,
        }
    }

    /// This type with `quals` added at its own level; an array's qualifiers
    /// are its element's (N3220 6.7.4.1p10). Used to qualify a member by
    /// the qualifiers of the record it is accessed through (6.5.3.4p3).
    pub fn add_quals(&self, quals: Quals) -> CType {
        let ty = match self.unqual_top() {
            CType::Array(elem, n) => CType::Array(Box::new(elem.add_quals(quals)), *n),
            CType::Vla(elem, n) => CType::Vla(Box::new(elem.add_quals(quals)), *n),
            inner => CType::qualified(self.quals() | quals, inner.clone()),
        };
        match self.explicit_align() {
            Some(a) => CType::aligned(a, ty),
            None => ty,
        }
    }

    /// The record type, if this is a structure or union.
    pub fn record(&self) -> Option<&RecordRef> {
        match self.unatomic() {
            CType::Record(r) => Some(r),
            _ => None,
        }
    }

    /// This type with every derivation level's qualifiers removed.
    pub fn erase_quals(&self) -> CType {
        match self.unqual_top() {
            CType::Atomic(inner) => CType::Atomic(Box::new(inner.erase_quals())),
            CType::Ptr(inner) => CType::Ptr(Box::new(inner.erase_quals())),
            CType::Array(elem, n) => CType::Array(Box::new(elem.erase_quals()), *n),
            CType::Vector(elem, bytes) => CType::Vector(Box::new(elem.erase_quals()), *bytes),
            CType::Vla(elem, n) => CType::Vla(Box::new(elem.erase_quals()), *n),
            CType::Func(sig) => CType::Func(Box::new(FuncTy {
                ret: sig.ret.erase_quals(),
                params: sig.params.iter().map(CType::erase_quals).collect(),
                varargs: sig.varargs,
                prototyped: sig.prototyped,
            })),
            other => other.clone(),
        }
    }

    // N3220 6.2.7: compatible arrays may differ in completeness; the
    // composite retains a known bound. Compatibility requires equal
    // qualifiers at every derivation level.
    pub fn compatible(&self, other: &Self) -> bool {
        self.composite_with(other, &mut CompositeRecords::new(false))
            .is_some()
    }

    pub fn composite(&self, other: &Self) -> Option<Self> {
        let mut records = CompositeRecords::new(true);
        let result = self.composite_with(other, &mut records)?;
        records.finish();
        Some(result)
    }

    fn composite_with(&self, other: &Self, records: &mut CompositeRecords) -> Option<Self> {
        match (self, other) {
            (Self::Aligned(x, a), Self::Aligned(y, b)) => {
                Some(Self::aligned((*x).max(*y), a.composite_with(b, records)?))
            }
            (Self::Aligned(x, a), b) => {
                let inner = a.composite_with(b, records)?;
                Some(
                    if inner
                        .layout()
                        .or_else(|| b.layout())
                        .is_some_and(|l| *x <= l.align)
                    {
                        inner
                    } else {
                        Self::aligned(*x, inner)
                    },
                )
            }
            (a, Self::Aligned(y, b)) => {
                let inner = a.composite_with(b, records)?;
                Some(
                    if inner
                        .layout()
                        .or_else(|| a.layout())
                        .is_some_and(|l| *y <= l.align)
                    {
                        inner
                    } else {
                        Self::aligned(*y, inner)
                    },
                )
            }
            (Self::Qual(q, a), Self::Qual(r, b)) if q == r => {
                Some(Self::qualified(*q, a.composite_with(b, records)?))
            }
            (Self::Qual(..), _) | (_, Self::Qual(..)) => None,
            (Self::Atomic(a), Self::Atomic(b)) => {
                Some(Self::Atomic(Box::new(a.composite_with(b, records)?)))
            }
            (Self::Atomic(_), _) | (_, Self::Atomic(_)) => None,
            (Self::Ptr(a), Self::Ptr(b)) => {
                Some(Self::Ptr(Box::new(a.composite_with(b, records)?)))
            }
            (Self::Array(a, n), Self::Array(b, m)) if n.is_none() || m.is_none() || n == m => Some(
                Self::Array(Box::new(a.composite_with(b, records)?), n.or(*m)),
            ),
            // a variable length array is compatible with any array of a
            // compatible element type; a constant size wins the composite,
            // then a specified variable one (6.2.7p3)
            (Self::Vla(a, n), Self::Vla(b, m)) => {
                Some(Self::Vla(Box::new(a.composite_with(b, records)?), n.or(*m)))
            }
            (Self::Vla(a, _), Self::Array(b, Some(m)))
            | (Self::Array(b, Some(m)), Self::Vla(a, _)) => Some(Self::Array(
                Box::new(a.composite_with(b, records)?),
                Some(*m),
            )),
            (Self::Vla(a, n), Self::Array(b, None)) | (Self::Array(b, None), Self::Vla(a, n)) => {
                Some(Self::Vla(Box::new(a.composite_with(b, records)?), *n))
            }
            (Self::Func(a), Self::Func(b)) => {
                Some(Self::Func(Box::new(a.composite_with(b, records)?)))
            }
            (Self::Record(a), Self::Record(b)) => Some(Self::Record(records.compose(a, b, false)?)),
            (Self::Enum(a), Self::Enum(b)) if a.compatible(b) => Some(self.clone()),
            // C17 6.7.2.2p4 / C23 6.7.2.3p12: each enumerated type is
            // compatible with its chosen (or fixed) underlying integer type,
            // independently of the C23 rule for enumerations sharing a tag.
            (Self::Enum(e), Self::Int(i)) | (Self::Int(i), Self::Enum(e))
                if e.0.underlying() == Some(*i) =>
            {
                Some(Self::Int(*i))
            }
            _ if self == other => Some(self.clone()),
            _ => None,
        }
    }

    /// The common type of two compatible types under qualification union
    /// (N3220 6.5.15p7): this level's qualifiers combined, everything
    /// beneath it compatible as written. Unlike `composite` (6.2.7), this
    /// is where `int *` and `const int *` meet — but `int **` and
    /// `const int **` still do not. An array's qualifiers are its
    /// element's (6.7.4.1p10), so the union reaches through array levels.
    pub fn common(&self, other: &Self) -> Option<Self> {
        let quals = self.quals() | other.quals();
        let inner = match (self.unqual_top(), other.unqual_top()) {
            (Self::Array(a, n), Self::Array(b, m)) if n.is_none() || m.is_none() || n == m => {
                Self::Array(Box::new(a.common(b)?), n.or(*m))
            }
            (Self::Vla(a, n), Self::Vla(b, m)) => Self::Vla(Box::new(a.common(b)?), n.or(*m)),
            (Self::Vla(a, _), Self::Array(b, Some(m)))
            | (Self::Array(b, Some(m)), Self::Vla(a, _)) => {
                Self::Array(Box::new(a.common(b)?), Some(*m))
            }
            (Self::Vla(a, n), Self::Array(b, None)) | (Self::Array(b, None), Self::Vla(a, n)) => {
                Self::Vla(Box::new(a.common(b)?), *n)
            }
            (a, b) => a.composite(b)?,
        };
        Some(Self::qualified(quals, inner))
    }

    /// Compatible once qualifiers are ignored at every level: the test for
    /// comparing or subtracting pointers, whose operands need only point to
    /// compatible types (6.5.8, 6.5.9), qualified or not.
    pub fn compatible_ignoring_quals(&self, other: &Self) -> bool {
        self.erase_quals().compatible(&other.erase_quals())
    }

    /// The integer type, if this is one.
    /// The enumeration type, if this is one.
    pub fn enumeration(&self) -> Option<&EnumRef> {
        match self.unqual_top() {
            CType::Enum(e) => Some(e),
            _ => None,
        }
    }

    pub fn int(&self) -> Option<IntTy> {
        match self.unqual_top() {
            CType::Int(i) => Some(*i),
            CType::Enum(e) => e.0.underlying(),
            _ => None,
        }
    }

    pub fn is_integer(&self) -> bool {
        matches!(self.unqual_top(), CType::Int(_) | CType::Enum(_))
    }

    pub fn is_pointer(&self) -> bool {
        matches!(self.unqual_top(), CType::Ptr(_))
    }

    /// The referenced element type of a pointer or array, if any.
    pub fn pointee(&self) -> Option<&CType> {
        match self.unqual_top() {
            CType::Ptr(inner) | CType::Array(inner, _) | CType::Vla(inner, _) => Some(inner),
            _ => None,
        }
    }
}

impl fmt::Display for IntTy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IntTy::Bool => "bool",
            IntTy::Char => "char",
            IntTy::SChar => "signed char",
            IntTy::UChar => "unsigned char",
            IntTy::Short => "short",
            IntTy::UShort => "unsigned short",
            IntTy::Int => "int",
            IntTy::UInt => "unsigned int",
            IntTy::Long => "long",
            IntTy::ULong => "unsigned long",
            IntTy::LongLong => "long long",
            IntTy::ULongLong => "unsigned long long",
            IntTy::Int128 => "__int128",
            IntTy::UInt128 => "unsigned __int128",
            IntTy::BitPrecise { width, signed: true, bitint: true } => {
                return write!(f, "_BitInt({width})");
            }
            IntTy::BitPrecise { width, signed: false, bitint: true } => {
                return write!(f, "unsigned _BitInt({width})");
            }
            IntTy::BitPrecise { width, signed, bitint: false } => {
                return write!(f, "{}:{width}", if *signed { "signed" } else { "unsigned" });
            }
        })
    }
}

/// C's inside-out declarator spelling: derived types wrap the declarator
/// around the base type's name, so `int[2][3]`, `int **`, and `int (*)[3]`
/// (a pointer to an array needs the parentheses) all print as C writes them.
impl fmt::Display for Quals {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for (q, name) in [
            (Quals::CONST, "const"),
            (Quals::VOLATILE, "volatile"),
            (Quals::RESTRICT, "restrict"),
        ] {
            if self.contains(q) {
                if !first {
                    f.write_str(" ")?;
                }
                f.write_str(name)?;
                first = false;
            }
        }
        Ok(())
    }
}

impl fmt::Display for CType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut decl = String::new();
        let mut ty = self;
        // Qualifiers seen at the current level, applied to the `*` or base
        // type that level turns out to be next.
        let mut quals = Quals::NONE;
        let mut atomic = false;
        loop {
            match ty {
                CType::Qual(q, inner) => {
                    quals |= *q;
                    ty = inner;
                }
                CType::Aligned(_, inner) => {
                    ty = inner;
                }
                CType::Atomic(inner) => {
                    atomic = true;
                    ty = inner;
                }
                CType::Ptr(inner) => {
                    let mut star = "*".to_string();
                    if atomic {
                        star.push_str("_Atomic ");
                    }
                    if !quals.is_empty() {
                        star.push_str(&format!("{quals} "));
                    }
                    quals = Quals::NONE;
                    atomic = false;
                    decl.insert_str(0, &star);
                    if matches!(
                        inner.unqual_top(),
                        CType::Array(..) | CType::Vla(..) | CType::Func(_)
                    ) {
                        decl = format!("({decl})");
                    }
                    ty = inner;
                }
                CType::Array(inner, n) => {
                    decl.push_str(&match n {
                        Some(n) => format!("[{n}]"),
                        None => "[]".into(),
                    });
                    ty = inner;
                }
                // gcc's spelling of a variable bound
                CType::Vla(inner, _) => {
                    decl.push_str("[*]");
                    ty = inner;
                }
                CType::Func(sig) => {
                    let mut params: Vec<String> =
                        sig.params.iter().map(|p| p.to_string()).collect();
                    if params.is_empty() && !sig.varargs && sig.prototyped {
                        params.push("void".into());
                    } else if sig.varargs {
                        params.push("...".into());
                    }
                    decl.push_str(&format!("({})", params.join(", ")));
                    ty = &sig.ret;
                }
                _ => break,
            }
        }
        if !quals.is_empty() {
            write!(f, "{quals} ")?;
        }
        if atomic {
            f.write_str("_Atomic ")?;
        }
        match ty {
            CType::Void => f.write_str("void")?,
            CType::Nullptr => f.write_str("nullptr_t")?,
            CType::Int(i) => write!(f, "{i}")?,
            CType::Float => f.write_str("float")?,
            CType::Double => f.write_str("double")?,
            CType::LongDouble => f.write_str("long double")?,
            CType::Float32 => f.write_str("_Float32")?,
            CType::Float64 => f.write_str("_Float64")?,
            CType::Float32x => f.write_str("_Float32x")?,
            CType::Float64x => f.write_str("_Float64x")?,
            CType::Float128 => f.write_str("_Float128")?,
            CType::Float16 => f.write_str("_Float16")?,
            CType::Complex(real) => write!(f, "{real} _Complex")?,
            CType::Vector(elem, bytes) => {
                let count = elem
                    .layout()
                    .map_or(0, |l| if l.size == 0 { 0 } else { *bytes / l.size });
                write!(f, "__vector({count}) {elem}")?
            }
            CType::Record(r) => write!(f, "{r}")?,
            CType::Enum(e) => write!(f, "{e}")?,
            CType::VaListTag => f.write_str("__va_list_tag")?,
            CType::Ptr(_)
            | CType::Array(..)
            | CType::Vla(..)
            | CType::Func(_)
            | CType::Qual(..)
            | CType::Aligned(..)
            | CType::Atomic(_) => {
                unreachable!("peeled above")
            }
        }
        match decl.chars().next() {
            None => Ok(()),
            Some('[') => f.write_str(&decl),
            Some(_) => write!(f, " {}", decl.trim_end()),
        }
    }
}

pub struct TranslationUnit {
    pub decls: Vec<ExtDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttrStyle {
    C23,
    Gnu,
}

#[derive(Debug)]
pub enum AttrExpr {
    Pending(Expr),
    Resolved(u64),
}

#[derive(Debug, Clone)]
pub enum AttrArgs {
    None,
    Empty,
    StringLit(String),
    // One identifier argument (`mode(QI)`), kept for the attributes that
    // take a name (today only `mode`).
    Ident(String),
    // One expression argument (`aligned(N)`), shared so cloned specifier-run
    // attributes evaluate once and cache the resolved value.
    Expr(Rc<RefCell<AttrExpr>>),
    // A comma-separated list of bare ident/integer/string arguments
    // (`nonnull(1, 2)`, `format(printf, 1, 2)`); anything richer is `Other`.
    List(Vec<AttrArg>),
    Other,
}

#[derive(Debug, Clone)]
pub enum AttrArg {
    Ident(String),
    Int(i64),
    Str(String),
}

#[derive(Clone)]
pub struct Attr {
    pub style: AttrStyle,
    pub prefix: Option<String>,
    pub name: String,
    pub args: AttrArgs,
    pub span: Span,
}

impl Attr {
    // The unscoped C23 standard-attribute name, if this is one: `gnu::x` and
    // `__attribute__((x))` spellings are not the standard attribute.
    pub fn standard_name(&self) -> Option<&str> {
        if self.style == AttrStyle::C23 && self.prefix.is_none() && is_standard_attr(&self.name) {
            Some(&self.name)
        } else {
            None
        }
    }

    pub fn is_fallthrough(&self) -> bool {
        self.name == "fallthrough"
            && (self.style == AttrStyle::Gnu || self.standard_name().is_some())
    }
}

pub fn is_standard_attr(name: &str) -> bool {
    matches!(
        name,
        "deprecated"
            | "fallthrough"
            | "maybe_unused"
            | "nodiscard"
            | "noreturn"
            | "_Noreturn"
            | "unsequenced"
            | "reproducible"
    )
}

pub struct ExtDecl {
    pub kind: ExtDeclKind,
    pub span: Span,
}

/// A parsed C type: base specifiers paired with outermost-first declarator
/// derivations (N3220 6.7.6–6.7.7). Sema resolves this into a `CType`.
#[derive(Debug, Clone)]
pub struct ParsedType {
    pub base: ParsedBase,
    pub derived: Vec<Derived>,
    pub attrs: Vec<Attr>,
}

/// The base half of a `ParsedType` (6.7.2p2): either the type the specifier
/// run spelled out, already carrying the run's qualifiers, or a typedef name
/// the run named, carrying the run's qualifiers for sema to apply to the
/// type the name denotes — `const P` qualifies the pointer `P` names, not
/// whatever `P`'s own specifiers said. The parser tracks *that* a name is a
/// typedef (the lexer hack); what type it names is sema's, by scope. A
/// struct/union specifier likewise is sema's to resolve (its tag is scoped).
#[derive(Debug, Clone)]
pub enum ParsedBase {
    Type(CType),
    Typedef(String, Quals),
    Record { quals: Quals, spec: Rc<RecordSpec> },
    Enum { quals: Quals, spec: Rc<EnumSpec> },
    Typeof { quals: Quals, spec: Rc<TypeofSpec> },
    BitInt { quals: Quals, spec: Rc<BitIntSpec> },
    AtomicSpec { quals: Quals, spec: Rc<AtomicSpec> },
    AtomicQual { quals: Quals, base: Box<ParsedBase> },
    Auto(Quals),
    GnuAuto { quals: Quals, atomic: bool },
}

#[derive(Debug)]
pub struct TypeofSpec {
    pub operand: TypeofOperand,
    pub unqual: bool,
    pub span: Span,
}

#[derive(Debug)]
pub enum TypeofOperand {
    Type(ParsedType),
    Expr(Expr),
}

/// `_BitInt ( width )` (6.7.3.1), `signed` unless `unsigned` joined it;
/// sema evaluates and checks the width.
#[derive(Debug)]
pub struct BitIntSpec {
    pub width: Expr,
    pub signed: bool,
    pub span: Span,
}

#[derive(Debug)]
pub struct AtomicSpec {
    pub id: u32,
    pub ty: RefCell<Option<ParsedType>>,
    pub span: Span,
}

/// A `struct`/`union` specifier (N3220 6.7.3.2): `members` is `None` without
/// a `{ ... }` body. The declarators of one declaration share the specifier,
/// so `id` lets sema resolve (and define) it once per declaration — taking
/// the member declarations out as it does.
#[derive(Debug)]
pub struct RecordSpec {
    pub id: u32,
    pub kind: RecordKind,
    pub tag: Option<String>,
    pub members: Option<RefCell<Vec<MemberDecl>>>,
    // attributes between the keyword and the tag (6.7.3.2p1)
    pub attrs: Vec<Attr>,
    // the `#pragma pack` alignment in force at the body's `}`
    pub pack: Option<u64>,
    pub span: Span,
}

/// An enumeration specifier (N3220 6.7.2.2): `enum tag? (: fixed-type)?
/// ({ enumerator-list })?`. Like `RecordSpec`, the declarators of one
/// declaration share the specifier, so `id` lets sema resolve it once;
/// the enumerator expressions are taken out at that first resolution.
#[derive(Debug)]
pub struct EnumSpec {
    pub id: u32,
    pub tag: Option<String>,
    pub fixed: Option<IntTy>,
    pub enumerators: Option<RefCell<Vec<Enumerator>>>,
    // attributes between the keyword and the tag (6.7.13)
    pub attrs: Vec<Attr>,
    pub span: Span,
}

#[derive(Debug)]
pub struct Enumerator {
    pub name: String,
    pub value: Option<Expr>,
    // attributes after the enumerator name
    pub attrs: Vec<Attr>,
    pub span: Span,
}

#[derive(Debug)]
pub enum MemberDecl {
    // a member declarator; `name` is `None` for an anonymous record member
    // or a specifier-only declaration, `bits` is a bit-field width, `attrs`
    // follow the declarator
    Field {
        ty: ParsedType,
        name: Option<String>,
        bits: Option<Expr>,
        attrs: Vec<Attr>,
        // the specifier run's `alignas`es, carried by the first declarator
        // of the declaration and shared (by `align_group`) with the rest
        aligns: Vec<AlignSpec>,
        align_group: Option<u32>,
        span: Span,
    },
    StaticAssert {
        expr: Expr,
        message: Option<String>,
        span: Span,
    },
}

/// One step of `__builtin_offsetof`'s member designator (GCC; N3220 7.21p3).
#[derive(Debug, Clone)]
pub enum OffsetofStep {
    Member(String),
    Index(Expr),
}

/// A mutually-exclusive storage-class specifier (N3220 6.7.2). `_Thread_local`
/// may combine with `static` or `extern`, and `constexpr` may combine with
/// `auto`, `register`, or `static` (6.7.1p2); both travel beside this inside
/// `StorageSpecs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageClass {
    Auto,
    Register,
    Static,
    Extern,
    Typedef,
}

impl StorageClass {
    pub fn name(self) -> &'static str {
        match self {
            StorageClass::Auto => "auto",
            StorageClass::Register => "register",
            StorageClass::Static => "static",
            StorageClass::Extern => "extern",
            StorageClass::Typedef => "typedef",
        }
    }
}

// Storage-class specifiers in a declaration-specifier run: at most one
// primary class plus optional `_Thread_local` (`thread_local` / `__thread`)
// and `constexpr`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StorageSpecs {
    pub class: Option<StorageClass>,
    pub thread_local: bool,
    pub constexpr: bool,
}

// Function specifiers (6.7.4) in a declaration-specifier run: `inline`
// and `_Noreturn`, carried to sema, which decides what each context allows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FuncSpecs {
    pub inline: bool,
    pub noreturn: bool,
}

/// One formal parameter of a function declarator. The name is optional in both
/// prototypes and definitions (N3220 6.9.1p6).
#[derive(Clone)]
pub struct Param {
    pub ty: ParsedType,
    pub name: Option<String>,
    pub storage: StorageSpecs,
    pub attrs: Vec<Attr>,
    pub func_specs: FuncSpecs,
    pub span: Span,
}

/// One derivation a declarator applies to its base type (6.7.6), listed
/// outermost first — the order the type reads aloud: `int *a[3]` is
/// `[Array(3), Ptr]` ("array of 3 pointers to int"), `int (*p)[3]` is
/// `[Ptr, Array(3)]` ("pointer to array of 3 int").
#[derive(Clone)]
pub enum Derived {
    Ptr(Quals, bool, Vec<Attr>),
    Array(ArrayDim),
    // a function declarator's parameter list `(params)`; `empty_parens` marks
    // `()`, which sema reads per language mode (no prototype before C23).
    // `kr_names` is nonempty for an old-style identifier list `(a, b)`:
    // names with spans, types arriving in a definition's declaration list
    Func {
        params: Vec<Param>,
        varargs: bool,
        empty_parens: bool,
        kr_names: Vec<(String, Span)>,
        attrs: Vec<Attr>,
        span: Span,
    },
}

impl Derived {
    /// The `__attribute__`s written inside this derivation (after a
    /// `*`, in brackets, after a parameter list): entity attributes
    /// like `cleanup` can appear here (`char *__attribute__((cleanup(f))) x`).
    pub fn attrs(&self) -> &[Attr] {
        match self {
            Derived::Ptr(_, _, attrs) => attrs,
            Derived::Array(dim) => &dim.attrs,
            Derived::Func { attrs, .. } => attrs,
        }
    }
}

/// One array suffix `[size]` of a declarator (6.7.6.2). The size is an
/// expression until sema folds it: whether it is an integer constant
/// expression, and its value, need sema's types. `None` is an unknown bound,
/// producing an incomplete array type (6.7.6.2).
#[derive(Clone)]
pub struct ArrayDim {
    pub size: Option<Expr>,
    // `[*]`: a variable length array of unspecified size (prototypes only)
    pub star: bool,
    // `static` and type qualifiers written inside the brackets
    // (6.7.6.2p1): legal only on a function's outermost array parameter,
    // where sema applies the qualifiers to the adjusted pointer
    pub quals: Quals,
    pub atomic: bool,
    pub is_static: bool,
    pub attrs: Vec<Attr>,
    pub span: Span,
}

/// Shared signature syntax for function declarations and definitions (6.9.1).
#[derive(Debug, Clone)]
pub struct FuncHeader {
    pub ret: ParsedType,
    pub name: String,
    pub params: Vec<Param>,
    pub varargs: bool,
    pub empty_parens: bool,
    // Old-style (K&R) definitions only: the identifier list's names and the
    // parameter declarations that followed it, in declaration order; sema
    // merges the two (and rejects the form outside definitions / in C23)
    pub kr_names: Vec<(String, Span)>,
    pub kr_decls: Vec<Param>,
    pub storage: StorageSpecs,
    pub attrs: Vec<Attr>,
    pub func_attrs: Vec<Attr>,
    pub func_specs: FuncSpecs,
    // GNU asm label (`name __asm__("alias")`): the symbol the entity is
    // emitted and linked under, where the declared name stays `name`
    pub asm_label: Option<String>,
    // Active `#pragma GCC visibility push(...)` at the declaration, if any
    pub pragma_visibility: Option<crate::types::Visibility>,
}

#[derive(Debug)]
pub enum ExtDeclKind {
    // `_Static_assert ( constant-expression , string-literal? ) ;` (N3220 6.7.12)
    StaticAssert { expr: Expr, message: Option<String> },
    // `[[...]] ;` (N3220 6.7.1)
    AttrDecl(Vec<Attr>),
    // `ret ident(params) { body }` (N3220 6.9.2)
    FuncDef { header: FuncHeader, body: Stmt, fenv_access: bool },
    // `specifiers init-declarator-list ;` (N3220 6.7.1, 6.9)
    Decl(Vec<InitDeclarator>, Vec<AlignSpec>),
    // `struct-or-union-specifier ;`: declares or defines only the tag
    // (6.7.3.4), with the specifier run's attributes
    TagDecl(Rc<RecordSpec>, Vec<Attr>),
    // `enum-specifier ;`: declares or defines only the tag (6.7.2.2)
    EnumDecl(Rc<EnumSpec>, Vec<Attr>),
    // file-scope basic `asm ( string-literal ) ;`
    FileAsm { template: String },
}

#[derive(Clone)]
pub struct AlignSpec {
    pub kind: AlignSpecKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum AlignSpecKind {
    Type(ParsedType),
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub struct InitDeclarator {
    pub span: Span,
    pub name: String,
    pub ty: ParsedType,
    pub init: Option<Initializer>,
    pub storage: StorageSpecs,
    pub attrs: Vec<Attr>,
    pub func_specs: FuncSpecs,
    // GNU asm label after the declarator, when present (see `FuncHeader`)
    pub asm_label: Option<String>,
    // Active `#pragma GCC visibility push(...)` at the declaration, if any
    pub pragma_visibility: Option<crate::types::Visibility>,
}

/// An initializer (N3220 6.7.10): an assignment expression, or a braced list
/// (empty in C23's `= {}`) whose items may carry designations.
#[derive(Debug, Clone)]
pub enum Initializer {
    Expr(Expr),
    List { items: Vec<InitItem>, span: Span },
}

impl Initializer {
    pub fn span(&self) -> &Span {
        match self {
            Initializer::Expr(e) => &e.span,
            Initializer::List { span, .. } => span,
        }
    }
}

// one `designation? initializer` of a braced list; `designators` is empty
// when the item continues positionally (6.7.10p18)
#[derive(Debug, Clone)]
pub struct InitItem {
    pub designators: Vec<Designator>,
    pub init: Initializer,
}

// `[constant-expression]`, `[lo ... hi]` (GNU range), or `.identifier`
// (6.7.10p1)
#[derive(Debug, Clone)]
pub enum Designator {
    Index(Expr),
    Range(Expr, Expr),
    Member { name: String, span: Span },
}

// Case values are integer constant expressions (6.8.4.2p3). Statements
// following a block label are siblings reached by fallthrough (6.8.2).
#[derive(Debug, Clone)]
pub enum LabelKind {
    // `id` is a parser-assigned occurrence id, unique per label node:
    // every token of one macro expansion shares a span, so spans cannot
    // tell label occurrences apart the way sema must.
    Named { name: String, id: u32 },
    Case(Expr),
    CaseRange(Expr, Expr),
    Default,
}

#[derive(Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub attrs: Vec<Attr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    Compound(Vec<Stmt>),
    FenvAccess(bool),
    Return(Option<Expr>),
    If {
        cond: Expr,
        then: Box<Stmt>,
        els: Option<Box<Stmt>>,
    },
    // structured on purpose (FE-18 / HIR-CF-1): loops are not pre-lowered
    While {
        cond: Expr,
        body: Box<Stmt>,
    },
    // `do body while (cond);` — the body runs once before the first test;
    // `continue` targets the condition (6.8.6.2).
    DoWhile {
        body: Box<Stmt>,
        cond: Expr,
    },
    // `for (init; cond; step) body` — absent clauses are None; `init` is a
    // declaration or an expression statement; an absent cond is always true.
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Box<Stmt>,
    },
    // `switch (disc) body` — kept structured (HIR-CF-3); the case/default
    // labels live inside `body` and are matched against `disc` at lowering.
    Switch {
        disc: Expr,
        body: Box<Stmt>,
    },
    // loop/switch jumps; sema checks `break` sits inside a loop or switch and
    // `continue` inside a loop.
    Break,
    Continue,
    // `goto label;` — an unconditional jump to a function-scoped label (6.8.6.1).
    Goto {
        label: String,
        // parser-assigned occurrence id (see `LabelKind::Named`)
        id: u32,
    },
    // A GNU local-label declaration (`__label__ a, b;`) at a block's head:
    // each name scopes a label to this block in sema.
    LocalLabels(Vec<(String, Span)>),
    NestedFunc {
        header: Box<FuncHeader>,
        body: Box<Stmt>,
        extension: bool,
    },
    ComputedGoto(Expr),
    // N3220 6.8.1–6.8.2: block labels stand alone; a labeled statement
    // outside a block owns its following statement. Named labels have
    // function scope (6.2.1p3).
    Label {
        kind: LabelKind,
        body: Option<Box<Stmt>>,
    },
    Decl(Vec<InitDeclarator>, Vec<AlignSpec>),
    TagDecl(Rc<RecordSpec>),
    EnumDecl(Rc<EnumSpec>),
    // a block-scope `_Static_assert` declaration (6.7.12); checked in sema, emits no code
    StaticAssert {
        expr: Expr,
        message: Option<String>,
    },
    // an expression evaluated for its side effects (`x = 5;`)
    Expr(Expr),
    // an attribute declaration (`[[fallthrough]];`, `__attribute__((fallthrough));`)
    AttrDecl,
    // GNU inline assembly statement (`asm [qualifiers] ( ... ) ;`)
    Asm(AsmStmt),
    Empty,
}

#[derive(Debug, Clone)]
pub struct AsmOperand {
    pub name: Option<String>,
    pub constraint: String,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct AsmStmt {
    pub template: String,
    pub extended: bool,
    pub volatile: bool,
    pub inline: bool,
    pub goto: bool,
    pub outputs: Vec<AsmOperand>,
    pub inputs: Vec<AsmOperand>,
    pub clobbers: Vec<(String, Span)>,
    pub goto_labels: Vec<(String, u32, Span)>,
}

#[derive(Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    LocationBuiltin(crate::lexer::LocationBuiltin),
    ClassifyType(ParsedType),
    // the `nullptr` constant (N3220 6.4.4.6), of type `nullptr_t`
    Nullptr,
    // GNU `&&label`; `id` is a parser-assigned occurrence id (see
    // `LabelKind::Named`)
    LabelAddr { name: String, id: u32 },
    IntLit { value: u128, ty: IntTy },
    // a floating constant: `ty` is `Float` or `Double`, `value` exact in it
    FloatLit { value: f64, ty: CType },
    // a plain string literal's decoded bytes, adjacent literals already
    // concatenated (6.4.5p5) and without the terminating null character
    StrLit { value: Vec<u8>, enc: StrEnc },
    // an `L`-suffixed floating constant, of type `long double`
    // (or `_Float64x` for an `f64x` suffix, same representation)
    LongDoubleLit { value: F80, ty: CType },
    // a `q`/`Q`/`f128`-suffixed floating constant: its binary128 bits
    Float128Lit { bits: u128 },
    // an `f16`-suffixed floating constant: its binary16 bits
    Float16Lit { bits: u16 },
    // a GNU imaginary constant (`2.0i`): `real` (a `FloatLit` or
    // `LongDoubleLit`) times `i`, of the corresponding complex type;
    // `extension` if written inside GNU `__extension__`
    Imaginary { real: Box<Expr>, extension: bool },
    // GNU `__real__ expr` / `__imag__ expr`
    Part { imag: bool, expr: Box<Expr> },
    Ident { name: String },
    Unary { op: UnOp, expr: Box<Expr> },
    Binary { op: BinOp, lhs: Box<Expr>, rhs: Box<Expr> },
    Assign { lhs: Box<Expr>, rhs: Box<Expr> },
    // `lhs op= rhs` (6.5.16.2)
    CompoundAssign { op: BinOp, lhs: Box<Expr>, rhs: Box<Expr> },
    // `++expr` / `expr++` (6.5.3.1 / 6.5.2.4): `pre` is prefix vs postfix,
    // `inc` is `++` vs `--`.
    IncDec { pre: bool, inc: bool, expr: Box<Expr> },
    // `lhs , rhs` (6.5.17)
    Comma { lhs: Box<Expr>, rhs: Box<Expr> },
    // `cond ? then : els` (6.5.15)
    Cond { cond: Box<Expr>, then: Option<Box<Expr>>, els: Box<Expr> },
    // `callee(args)` (6.5.2.2): a function designator or a pointer to one
    Call { callee: Box<Expr>, args: Vec<Expr> },
    // `(ty) expr` (6.5.4)
    Cast { ty: ParsedType, expr: Box<Expr> },
    // `(ty){ init-list }` (6.5.2.5); a storage-class specifier is C23's
    CompoundLit(ParsedType, StorageSpecs, Box<Initializer>),
    // `&expr` (6.5.3.2)
    AddrOf { expr: Box<Expr> },
    // `*expr` (6.5.3.2)
    Deref { expr: Box<Expr> },
    // `sizeof unary-expression` (6.5.4.5)
    SizeofExpr { expr: Box<Expr> },
    // `sizeof ( type-name )` (6.5.4.5)
    SizeofType { ty: ParsedType },
    // `alignof ( type-name )` / `_Alignof ( type-name )` (6.5.4.5)
    Alignof { ty: ParsedType },
    // `__alignof__ ( unary-expression )` and friends (GCC): the
    // expression form gcc and clang accept for every spelling
    AlignofExpr { expr: Box<Expr> },
    // `expr.name` / `expr->name` (6.5.3.4)
    Member { expr: Box<Expr>, name: String, arrow: bool },
    // `__builtin_offsetof ( type-name , member-designator )` (GCC)
    Offsetof { ty: ParsedType, path: Vec<OffsetofStep> },
    // `_Generic ( controlling-operand , generic-assoc-list )` (6.5.1.1)
    Generic { ctrl: GenericCtrl, ctrl_span: Span, assocs: Vec<GenericAssoc> },
    // GNU statement expression `({ stmts... })`
    StmtExpr { stmts: Vec<Stmt> },
    // `__builtin_va_arg ( ap , type-name )`, behind `va_arg` (7.16.2.2)
    VaArg { ap: Box<Expr>, ty: ParsedType },
    // `__builtin_types_compatible_p ( type-name , type-name )` (GCC)
    TypesCompatible { lhs: ParsedType, rhs: ParsedType },
    // `__builtin_convertvector ( expr , type-name )` (GCC)
    ConvertVector { expr: Box<Expr>, ty: ParsedType },
}

#[derive(Debug, Clone)]
pub enum GenericCtrl {
    Expr(Box<Expr>),
    Type(ParsedType),
}

#[derive(Clone)]
pub struct GenericAssoc {
    pub ty: Option<ParsedType>,
    pub expr: Expr,
    pub span: Span,
}

/// Binary operators (FE-19). The full set is defined; only `+ - * / %` are
/// wired through sema/lowering in v1, the rest are clean TBD diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
    Ne,
    BitAnd,
    BitOr,
    BitXor,
    LogAnd,
    LogOr,
}

impl fmt::Display for BinOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::Lt => "<",
            BinOp::Gt => ">",
            BinOp::Le => "<=",
            BinOp::Ge => ">=",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::LogAnd => "&&",
            BinOp::LogOr => "||",
        })
    }
}

/// Prefix operators that fold into a `Unary` node (FE-19). `*`/`&`/`++`/`--`
/// are distinct node kinds (`Deref`/`AddrOf`/`IncDec`), not `UnOp`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Plus,
    Neg,
    Not,
    BitNot,
}

// Debug for the span-carrying nodes is manual for one reason: the dumps skip
// the `span` field (as `Token`'s Debug does) — offsets are noise next to the
// tree structure.
impl fmt::Debug for Attr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Attr")
            .field("style", &self.style)
            .field("prefix", &self.prefix)
            .field("name", &self.name)
            .field("args", &self.args)
            .finish()
    }
}

impl fmt::Debug for TranslationUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TranslationUnit")
            .field("decls", &self.decls)
            .finish()
    }
}

impl fmt::Debug for ExtDecl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtDecl").field("kind", &self.kind).finish()
    }
}

impl fmt::Debug for Param {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Param")
            .field("ty", &self.ty)
            .field("name", &self.name)
            .finish()
    }
}

impl fmt::Debug for Derived {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Derived::Ptr(q, atomic, _) => {
                if *atomic {
                    write!(f, "Ptr(_Atomic {q})")
                } else {
                    write!(f, "Ptr({q})")
                }
            }
            Derived::Array(dim) => f.debug_tuple("Array").field(dim).finish(),
            Derived::Func { params, varargs, empty_parens, .. } => f
                .debug_struct("Func")
                .field("params", params)
                .field("varargs", varargs)
                .field("empty_parens", empty_parens)
                .finish(),
        }
    }
}

impl fmt::Debug for ArrayDim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArrayDim")
            .field("size", &self.size)
            .finish()
    }
}

impl fmt::Debug for Stmt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stmt").field("kind", &self.kind).finish()
    }
}

impl fmt::Debug for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Expr").field("kind", &self.kind).finish()
    }
}

impl fmt::Debug for AlignSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AlignSpec")
            .field("kind", &self.kind)
            .finish()
    }
}

impl fmt::Debug for GenericAssoc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GenericAssoc")
            .field("ty", &self.ty)
            .field("expr", &self.expr)
            .finish()
    }
}

/// Pick the type of an integer literal from its value, suffix, and base
/// (6.4.4.1p6): the constant takes the first type in a candidate list that
/// can represent it. The list starts at the suffixed rank; an unsuffixed
/// decimal constant tries only signed types, while octal/hex/binary
/// constants try each rank's unsigned type after its signed one, and a `u`
/// suffix only unsigned types. The lists run through the `__int128` pair:
/// gcc types a signed decimal constant past `long long` as `__int128`
/// (its extension), which is also where a signed-suffixed decimal ends up.
/// Choose the type of an integer constant (6.4.4.1p5). Returns `(expr, true)`
/// when a signed decimal constant past `long long` took the `__int128`
/// type with the "so large that it is unsigned" diagnostic.
pub fn int_lit(value: u64, suf: IntSuf, decimal: bool) -> (ExprKind, bool) {
    let ranks: &[(IntTy, IntTy)] = match suf.len {
        IntLen::Int => &[
            (IntTy::Int, IntTy::UInt),
            (IntTy::Long, IntTy::ULong),
            (IntTy::LongLong, IntTy::ULongLong),
            (IntTy::Int128, IntTy::UInt128),
        ],
        IntLen::Long => &[
            (IntTy::Long, IntTy::ULong),
            (IntTy::LongLong, IntTy::ULongLong),
            (IntTy::Int128, IntTy::UInt128),
        ],
        IntLen::LongLong => &[
            (IntTy::LongLong, IntTy::ULongLong),
            (IntTy::Int128, IntTy::UInt128),
        ],
    };
    let mut cands = ranks
        .iter()
        .flat_map(|&(s, u)| match (suf.unsigned, decimal) {
            (true, _) => vec![u],
            (false, true) => vec![s],
            (false, false) => vec![s, u],
        });
    // `value` is a `u64`, so every 128-bit candidate can represent it
    // (and `range()` does not cover those types).
    let ty = cands.find(|t| t.bits() > 64 || value as i128 <= t.range().1);
    let warned = ty.is_none_or(|ty| decimal && !suf.unsigned && ty == IntTy::Int128);
    let ty = ty.unwrap_or(IntTy::ULongLong);
    (ExprKind::IntLit { value: u128::from(value), ty }, warned)
}

/// The type of a `wb`/`uwb` constant (6.4.4.1p6): the narrowest
/// `_BitInt(N)` (`N >= 2`) or `unsigned _BitInt(N)` (`N >= 1`) holding
/// `value`, `None` past `BITINT_MAXWIDTH`.
pub fn bitint_lit_ty(value: u128, unsigned: bool) -> Option<IntTy> {
    let bits = 128 - value.leading_zeros() as u16;
    let width = if unsigned {
        bits.max(1)
    } else {
        (bits + 1).max(2)
    };
    (width <= BITINT_MAXWIDTH).then(|| IntTy::bitint(width, !unsigned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use IntTy::*;

    #[test]
    fn array_composites_preserve_bounds_and_element_identity() {
        let array = |n| CType::Array(Box::new(CType::INT), n);
        assert!(array(None).layout().is_none());
        assert_eq!(array(None).composite(&array(Some(3))), Some(array(Some(3))));
        assert_eq!(array(Some(3)).composite(&array(None)), Some(array(Some(3))));
        assert!(!array(Some(3)).compatible(&array(Some(4))));
        let chars = CType::Array(Box::new(CType::Int(Char)), None);
        let signed_chars = CType::Array(Box::new(CType::Int(SChar)), None);
        assert!(!chars.compatible(&signed_chars));
        let ptr = |n| CType::Ptr(Box::new(array(n)));
        assert_eq!(ptr(None).composite(&ptr(Some(3))), Some(ptr(Some(3))));
    }

    #[test]
    fn function_composites_merge_returns_and_parameters() {
        let ptr = |n| CType::Ptr(Box::new(CType::Array(Box::new(CType::INT), n)));
        let a = FuncTy {
            ret: ptr(None),
            params: vec![ptr(Some(3))],
            varargs: false,
            prototyped: true,
        };
        let b = FuncTy {
            ret: ptr(Some(4)),
            params: vec![ptr(None)],
            varargs: false,
            prototyped: true,
        };
        let c = a.composite(&b).unwrap();
        assert_eq!(c.ret, ptr(Some(4)));
        assert_eq!(c.params, vec![ptr(Some(3))]);
        assert_eq!(a.composite(&b), b.composite(&a));
        assert!(c.composite(&FuncTy { ret: ptr(Some(5)), ..b }).is_none());
    }

    #[test]
    fn unprototyped_function_types_composite_with_the_prototype() {
        let unproto = FuncTy {
            ret: CType::INT,
            params: Vec::new(),
            varargs: false,
            prototyped: false,
        };
        let proto = |params: Vec<CType>, varargs: bool| FuncTy {
            ret: CType::INT,
            params,
            varargs,
            prototyped: true,
        };
        let int_ty = CType::Int(IntTy::Int);
        // promotion-unchanged parameters: the prototype is the composite,
        // in either order
        let p = proto(
            vec![int_ty.clone(), CType::Ptr(Box::new(CType::INT))],
            false,
        );
        assert_eq!(unproto.composite(&p), Some(p.clone()));
        assert_eq!(p.composite(&unproto), Some(p));
        // `char`/`float` parameters change under promotion: incompatible
        assert_eq!(
            unproto.composite(&proto(vec![CType::Int(IntTy::Char)], false)),
            None
        );
        assert_eq!(unproto.composite(&proto(vec![CType::Float], false)), None);
        // an ellipsis on the prototype: incompatible
        assert_eq!(unproto.composite(&proto(vec![int_ty.clone()], true)), None);
        // two unprototyped types composite to an unprototyped type
        assert_eq!(unproto.composite(&unproto), Some(unproto.clone()));
        // a K&R designator (declared parameters, no prototype flag)
        // composites with the prototype its declared types promote to
        let kr = FuncTy {
            ret: CType::INT,
            params: vec![CType::Int(IntTy::Char), CType::Float],
            varargs: false,
            prototyped: false,
        };
        let p2 = proto(vec![CType::Int(IntTy::Int), CType::Double], false);
        assert_eq!(kr.composite(&p2), Some(p2));
        // display distinguishes `()` from `(void)`
        assert_eq!(CType::Func(Box::new(unproto)).to_string(), "int ()");
        assert_eq!(
            CType::Func(Box::new(proto(vec![], false))).to_string(),
            "int (void)"
        );
    }

    #[test]
    fn qualifiers_attach_per_level_and_combine_by_union() {
        let q = CType::qualified;
        let c_int = q(Quals::CONST, CType::INT);
        let volatile_ptr = q(Quals::VOLATILE, CType::Ptr(Box::new(c_int.clone())));
        let const_ptr = q(Quals::CONST, CType::Ptr(Box::new(CType::INT)));
        assert_eq!(volatile_ptr.to_string(), "const int *volatile");
        assert_eq!(const_ptr.to_string(), "int *const");
        // compatibility is exact at every level; the common type unions them
        assert!(!c_int.compatible(&CType::INT));
        assert!(c_int.compatible(&c_int.clone()));
        let plain = CType::Ptr(Box::new(CType::INT));
        let to_const = CType::Ptr(Box::new(c_int.clone()));
        assert_eq!(CType::INT.common(&c_int), Some(c_int.clone()));
        // only one level: `int **` and `const int **` have no common pointee
        assert_eq!(plain.common(&to_const), None);
        assert_eq!(c_int.without_top_quals(), CType::INT);
        assert_eq!(c_int.erase_quals(), CType::INT);
        assert_eq!(c_int.layout(), CType::INT.layout());
    }

    #[test]
    fn usual_arith_follows_rank_then_representability() {
        assert_eq!(IntTy::usual_arith(Char, UChar), Int);
        assert_eq!(IntTy::usual_arith(Int, UInt), UInt);
        assert_eq!(IntTy::usual_arith(Long, UInt), Long);
        assert_eq!(IntTy::usual_arith(Long, ULong), ULong);
        assert_eq!(IntTy::usual_arith(Long, LongLong), LongLong);
        // `long long` can't hold every `unsigned long`, though ranked higher
        assert_eq!(IntTy::usual_arith(LongLong, ULong), ULongLong);
        assert_eq!(IntTy::usual_arith(ULongLong, Long), ULongLong);
    }

    #[test]
    fn literals_take_the_first_fitting_candidate() {
        let ty = |value, unsigned, len, decimal| {
            let (lit, warned) = int_lit(value, IntSuf { unsigned, len }, decimal);
            match lit {
                ExprKind::IntLit { ty, .. } => (ty, warned),
                _ => unreachable!(),
            }
        };
        assert_eq!(ty(1, false, IntLen::Int, true), (Int, false));
        assert_eq!(ty(0xFFFF_FFFF, false, IntLen::Int, false), (UInt, false));
        assert_eq!(ty(0xFFFF_FFFF, false, IntLen::Int, true), (Long, false));
        assert_eq!(ty(1, false, IntLen::LongLong, true), (LongLong, false));
        assert_eq!(ty(1, true, IntLen::Long, true), (ULong, false));
        assert_eq!(ty(1, true, IntLen::LongLong, true), (ULongLong, false));
        assert_eq!(ty(u64::MAX, false, IntLen::Int, false), (ULong, false));
        let max = u64::MAX;
        assert_eq!(ty(max, false, IntLen::LongLong, false), (ULongLong, false));
        assert_eq!(ty(u64::MAX, false, IntLen::Int, true), (Int128, true));
        assert_eq!(
            ty(i64::MAX as u64 + 1, false, IntLen::Long, true),
            (Int128, true)
        );
        assert_eq!(ty(u64::MAX, false, IntLen::LongLong, true), (Int128, true));
        assert_eq!(ty(u64::MAX, true, IntLen::Int, true), (ULong, false));
        assert_eq!(ty(1, false, IntLen::Int, true), (Int, false));
    }
}
