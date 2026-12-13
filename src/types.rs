//! Cross-stage shared types: namespace-typed ids and tables, the machine-type
//! lattice, and the operator vocabulary. Sema, HIR, the BB-form IR, and
//! (later) the value graph share these definitions so no second stage
//! re-declares them; everything *stage-shaped* stays in its stage's module.

use std::fmt;
use std::hash::Hash;
use std::marker::PhantomData;
use std::ops::{Index, IndexMut};

/// A dense index into an `IdTable` or `IdMap`. Each name space defines its own
/// newtype so an id from one name space cannot index another's table.
pub trait Id: Copy + Eq + Hash {
    fn from_index(index: usize) -> Self;
    fn index(self) -> usize;
}

/// An ordinary-namespace declaration identity (N3220 6.2.3): functions,
/// parameters, and local objects (and later globals, typedefs, enum constants).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeclId(u32);

/// A file-scope function entity identity: compatible redeclarations denote one
/// entity (N3220 6.2.7p4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FuncId(u32);

/// A `goto` label, `L{n}` — the label name space (N3220 6.2.3, 6.2.1p3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LabelId(pub u32);

impl Id for DeclId {
    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("declaration table exceeded u32::MAX"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

impl Id for FuncId {
    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("function table exceeded u32::MAX"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

impl Id for LabelId {
    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("label table exceeded u32::MAX"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

/// A dense entity table indexed by a namespace-typed `Id`. Indexing with an id
/// from any other name space fails to compile.
#[derive(PartialEq, Eq)]
pub struct IdTable<K, V> {
    entries: Vec<V>,
    _key: PhantomData<fn(K) -> K>,
}

impl<K: Id, V> IdTable<K, V> {
    pub fn new() -> Self {
        Self { entries: Vec::new(), _key: PhantomData }
    }

    pub fn next_id(&self) -> K {
        K::from_index(self.entries.len())
    }

    pub fn push(&mut self, value: V) -> K {
        let id = self.next_id();
        self.entries.push(value);
        id
    }

    pub fn get(&self, id: K) -> Option<&V> {
        self.entries.get(id.index())
    }

    pub fn get_mut(&mut self, id: K) -> Option<&mut V> {
        self.entries.get_mut(id.index())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (K, &V)> {
        self.entries
            .iter()
            .enumerate()
            .map(|(i, v)| (K::from_index(i), v))
    }

    pub fn values(&self) -> std::slice::Iter<'_, V> {
        self.entries.iter()
    }
}

impl<K: Id, V> Default for IdTable<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Id, V> Index<K> for IdTable<K, V> {
    type Output = V;

    fn index(&self, id: K) -> &Self::Output {
        &self.entries[id.index()]
    }
}

impl<K: Id, V> IndexMut<K> for IdTable<K, V> {
    fn index_mut(&mut self, id: K) -> &mut Self::Output {
        &mut self.entries[id.index()]
    }
}

impl<K, V: fmt::Debug> fmt::Debug for IdTable<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.entries.fmt(f)
    }
}

/// A dense side-table mapping ids from an `IdTable` to stage-local data.
/// Indexing with an id from any other name space fails to compile.
#[derive(PartialEq, Eq)]
pub struct IdMap<K, V> {
    slots: Vec<Option<V>>,
    _key: PhantomData<fn(K) -> K>,
}

impl<K: Id, V> IdMap<K, V> {
    pub fn new() -> Self {
        Self { slots: Vec::new(), _key: PhantomData }
    }

    pub fn insert(&mut self, id: K, value: V) -> Option<V> {
        let idx = id.index();
        if idx >= self.slots.len() {
            self.slots.resize_with(idx + 1, || None);
        }
        self.slots[idx].replace(value)
    }

    pub fn get(&self, id: K) -> Option<&V> {
        self.slots.get(id.index()).and_then(Option::as_ref)
    }

    pub fn contains(&self, id: K) -> bool {
        self.get(id).is_some()
    }
}

impl<K: Id, V> Default for IdMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Id, V> Index<K> for IdMap<K, V> {
    type Output = V;

    fn index(&self, id: K) -> &Self::Output {
        self.get(id).expect("id has no entry in this side-table")
    }
}

impl<K, V: fmt::Debug> fmt::Debug for IdMap<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.slots.fmt(f)
    }
}

/// The machine-type lattice. Unlike the sema `CType`, this is meant to be an
/// *open* set (ME-1 design update, MIR-TY-1): additions like `f80`, `_BitInt`
/// widths, or aggregate blobs belong here and to their introducing lowering,
/// and no pass elsewhere should assume it is closed.
///
/// `Agg` is an opaque blob (hir_design.org §4): aggregates exist only as
/// storage, reached through their address — they never flow as values and are
/// never the width of a load or store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Type {
    Void,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Ptr,
    Agg { size: usize, align: usize },
}

#[allow(dead_code)]
impl Type {
    pub fn size(&self) -> usize {
        match self {
            Type::Void => 0,
            Type::I8 => 1,
            Type::I16 => 2,
            Type::I32 | Type::F32 => 4,
            Type::I64 | Type::F64 | Type::Ptr => 8,
            Type::Agg { size, .. } => *size,
        }
    }

    /// Alignment in bytes: a scalar aligns to its size; a blob carries its own.
    pub fn align(&self) -> usize {
        match self {
            Type::Agg { align, .. } => *align,
            other => other.size().max(1),
        }
    }

    pub fn is_agg(&self) -> bool {
        matches!(self, Type::Agg { .. })
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Type::F32 | Type::F64)
    }
}

/// Integer binary operators (ME-5). The full set is defined; the unsigned
/// variants are produced once unsigned types land.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum IBinOp {
    Add,
    Sub,
    Mul,
    SDiv,
    UDiv,
    SRem,
    URem,
    And,
    Or,
    Xor,
    Shl,
    AShr,
    LShr,
}

/// Integer comparison predicates (ME-5). The signed and equality predicates are
/// produced by lowering in v1; the unsigned orderings arrive with unsigned
/// types. Result of an `icmp` is a 0/1 `int`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum IPred {
    Eq,
    Ne,
    SLt,
    SLe,
    SGt,
    SGe,
    ULt,
    ULe,
    UGt,
    UGe,
}

/// Undefined-behaviour assumptions carried by an integer op (ME-5 design
/// update, HIR-UB-1). Reserved from day one so `-fwrapv` etc. can suppress a
/// flag *at generation time*; unused (all `false`) in v1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct UbFlags {
    pub no_signed_wrap: bool,
    pub no_unsigned_wrap: bool,
    pub exact: bool,
}

/// Value-conversion kinds for `convert` (ME-4). Under the canonical-64-bit
/// invariant (§2.3: every integer value lives sign- or zero-extended to the
/// full register per its C type), an integer conversion is either free
/// (widening — the canonical form already *is* the converted value) or a
/// re-extension of the low `N` bits per the *target*'s signedness — these.
/// Signedness lives here, in the operation; the machine types stay signless.
/// The float kinds (`IToF`/`FToI`/`RoundF32`) arrive with ME-6.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CastKind {
    Sext8,
    Sext16,
    Sext32,
    Zext8,
    Zext16,
    Zext32,
}

impl CastKind {
    /// Reduce a 64-bit two's-complement value to this cast's width and
    /// signedness — the exact semantics shared by runtime lowering and
    /// constant evaluation (N3220 6.3.1.3).
    pub fn apply(self, v: i64) -> i64 {
        match self {
            CastKind::Sext8 => v as i8 as i64,
            CastKind::Sext16 => v as i16 as i64,
            CastKind::Sext32 => v as i32 as i64,
            CastKind::Zext8 => v as u8 as i64,
            CastKind::Zext16 => v as u16 as i64,
            CastKind::Zext32 => v as u32 as i64,
        }
    }
}

impl fmt::Display for DeclId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "d{}", self.0)
    }
}

impl fmt::Display for FuncId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "f{}", self.0)
    }
}

impl fmt::Display for LabelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "L{}", self.0)
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Type::Void => "void",
            Type::I8 => "i8",
            Type::I16 => "i16",
            Type::I32 => "i32",
            Type::I64 => "i64",
            Type::F32 => "f32",
            Type::F64 => "f64",
            Type::Ptr => "ptr",
            Type::Agg { size, align } => return write!(f, "agg({size}, align {align})"),
        })
    }
}

impl fmt::Display for CastKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CastKind::Sext8 => "sext8",
            CastKind::Sext16 => "sext16",
            CastKind::Sext32 => "sext32",
            CastKind::Zext8 => "zext8",
            CastKind::Zext16 => "zext16",
            CastKind::Zext32 => "zext32",
        })
    }
}

impl fmt::Display for IBinOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IBinOp::Add => "add",
            IBinOp::Sub => "sub",
            IBinOp::Mul => "mul",
            IBinOp::SDiv => "sdiv",
            IBinOp::UDiv => "udiv",
            IBinOp::SRem => "srem",
            IBinOp::URem => "urem",
            IBinOp::And => "and",
            IBinOp::Or => "or",
            IBinOp::Xor => "xor",
            IBinOp::Shl => "shl",
            IBinOp::AShr => "ashr",
            IBinOp::LShr => "lshr",
        })
    }
}

impl fmt::Display for IPred {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IPred::Eq => "eq",
            IPred::Ne => "ne",
            IPred::SLt => "slt",
            IPred::SLe => "sle",
            IPred::SGt => "sgt",
            IPred::SGe => "sge",
            IPred::ULt => "ult",
            IPred::ULe => "ule",
            IPred::UGt => "ugt",
            IPred::UGe => "uge",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_table_assigns_dense_ids_and_iterates_in_order() {
        let mut decls: IdTable<DeclId, &str> = IdTable::new();
        assert!(decls.is_empty());
        assert_eq!(decls.len(), 0);

        let predicted0 = decls.next_id();
        let d0 = decls.push("alpha");
        let d1 = decls.push("beta");
        assert_eq!(d0, predicted0);
        assert_ne!(d0, d1);
        assert_eq!(decls.len(), 2);
        assert!(!decls.is_empty());
        assert_eq!(decls[d0], "alpha");
        assert_eq!(decls.get(d1), Some(&"beta"));

        decls[d0] = "updated";
        assert_eq!(decls[d0], "updated");
        assert_eq!(
            decls.iter().collect::<Vec<_>>(),
            vec![(d0, &"updated"), (d1, &"beta")]
        );
        assert_eq!(d0.to_string(), "d0");

        let mut funcs: IdTable<FuncId, &str> = IdTable::new();
        let f0 = funcs.push("main");
        assert_eq!(f0.to_string(), "f0");

        let mut labels: IdTable<LabelId, &str> = IdTable::new();
        let l0 = labels.push("done");
        assert_eq!(l0.to_string(), "L0");
    }

    #[test]
    fn id_map_tracks_sparse_insertions_and_replacements() {
        let mut decls: IdTable<DeclId, ()> = IdTable::new();
        let d0 = decls.push(());
        let d1 = decls.push(());
        let d2 = decls.push(());

        let mut map: IdMap<DeclId, u32> = IdMap::new();
        assert!(!map.contains(d0));
        assert_eq!(map.get(d2), None);

        assert_eq!(map.insert(d2, 20), None);
        assert!(map.contains(d2));
        assert!(!map.contains(d0));
        assert!(!map.contains(d1));
        assert_eq!(map[d2], 20);

        assert_eq!(map.insert(d2, 25), Some(20));
        assert_eq!(map[d2], 25);
        assert_eq!(map.insert(d0, 10), None);
        assert_eq!(map[d0], 10);
    }

    #[test]
    #[should_panic(expected = "id has no entry in this side-table")]
    fn id_map_panics_on_missing_index() {
        let mut decls: IdTable<DeclId, ()> = IdTable::new();
        let d0 = decls.push(());
        let map: IdMap<DeclId, u32> = IdMap::new();
        let _ = map[d0];
    }
}
